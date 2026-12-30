//! Video decoded on the GPU into textures its renderers draw as they are.

use aurea_foundation::opaque_debug;
use std::mem;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aurea_foundation::{AureaError, AureaResult};
use aurea_raster::geometry::size::Size;
use aurea_video::{Frame, YuvColors, YuvMatrix, YuvTransfer};
use zengpu::hal::{
    FilterMode, Format, GpuDevice, GpuError, SamplerDesc, SamplerHandle, TexDim, TextureDesc,
    TextureHandle, TextureRead, TextureRegion, TextureUsage, VideoCodec, VideoDecoderHandle,
    VideoInfo, VideoMatrix, VideoPlanes, VideoTransfer,
};

use super::context::{ZenGpuContext, locked};
use super::gpu_err;
use crate::yuv::YuvImage;

/// The most rows of video that is BT.601 when it does not tell.
const SD_ROWS: u32 = 576;
/// How long a picture may take to come back from the GPU.
const READ_TIME: Duration = Duration::from_secs(5);

/// Decodes H.264, VP9 or AV1 on the GPU of a [`ZenGpuContext`]. Renderers on that context draw the
/// pictures where they are, and others read them back first.
///
/// 4:2:0 video, on a GPU that decodes it: progressive 8-bit H.264, and VP9 and AV1 of 8 or 10 bits.
/// Anything else is [`AureaError::CodecUnsupported`], and so is everything without the feature
/// `video`, which is on with `ui-video` in `aurea`.
///
/// ```no_run
/// use std::sync::Arc;
/// use aurea_render::{YuvImage, ZenGpuContext, ZenGpuVideoDecoder};
///
/// # fn f(sets: &[&[u8]], packet: &[&[u8]]) -> aurea_foundation::AureaResult<()> {
/// let context = Arc::new(ZenGpuContext::new()?);
/// let mut decoder = ZenGpuVideoDecoder::h264(&context, sets)?;
/// let picture: YuvImage = decoder.decode(packet)?;
/// # Ok(())
/// # }
/// ```
pub struct ZenGpuVideoDecoder {
    decoder: VideoDecoderHandle,
    codec: VideoCodec,
    pool: Arc<Pool>,
}

impl ZenGpuVideoDecoder {
    /// A decoder for the H.264 stream whose parameter sets are `sets`, as NAL units without start
    /// codes.
    pub fn h264(context: &Arc<ZenGpuContext>, sets: &[&[u8]]) -> AureaResult<Self> {
        Self::open(context, VideoCodec::H264, sets)
    }

    /// A decoder for the VP9 stream that starts with the packet `first`, which it only reads the
    /// format from.
    pub fn vp9(context: &Arc<ZenGpuContext>, first: &[u8]) -> AureaResult<Self> {
        Self::open(context, VideoCodec::Vp9, &[first])
    }

    /// A decoder for the AV1 stream that starts with the packet `first`, which it only reads the
    /// format from. `header` has the units that MP4 and WebM files keep apart from the packets. It
    /// may be empty.
    pub fn av1(context: &Arc<ZenGpuContext>, header: &[u8], first: &[u8]) -> AureaResult<Self> {
        Self::open(context, VideoCodec::Av1, &[header, first])
    }

    fn open(context: &Arc<ZenGpuContext>, codec: VideoCodec, units: &[&[u8]]) -> AureaResult<Self> {
        let device = context.device();
        let decoder = device
            .create_video_decoder(codec, units)
            .map_err(|error| video_err(codec, error))?;
        let pool = device
            .video_info(decoder)
            .and_then(|info| Pool::new(context, info, YuvTransfer::Sdr));
        match pool {
            Ok(pool) => Ok(Self {
                decoder,
                codec,
                pool: Arc::new(pool),
            }),
            Err(error) => {
                device.destroy_video_decoder(decoder);
                Err(video_err(codec, error))
            }
        }
    }

    /// Takes the light of video that does not tell it as following `transfer`, which its file may
    /// have. For a new decoder: pictures decoded before keep theirs.
    pub fn transfer(mut self, transfer: YuvTransfer) -> AureaResult<Self> {
        let context = &self.pool.context;
        let pool = Pool::new(context, self.pool.info, transfer);
        self.pool = Arc::new(pool.map_err(|error| video_err(self.codec, error))?);
        Ok(self)
    }

    /// Decodes one picture, from its NAL units in decoding order or one VP9 or AV1 packet. It does
    /// not wait for the GPU, so a picture that fails there may be told by a later call.
    pub fn decode(&mut self, units: &[&[u8]]) -> AureaResult<YuvImage> {
        let failed = |error| video_err(self.codec, error);
        let planes = self.pool.take().map_err(failed)?;
        let first = self.submit(units, planes);
        let Err(error) = first else {
            return first;
        };
        // the stream may have gone on to another size or other colours
        let device = self.pool.context.device();
        let info = device.video_info(self.decoder).map_err(failed)?;
        if info == self.pool.info {
            return Err(error);
        }
        self.pool =
            Arc::new(Pool::new(&self.pool.context, info, self.pool.transfer).map_err(failed)?);
        let planes = self.pool.take().map_err(failed)?;
        self.submit(units, planes)
    }

    fn submit(&self, units: &[&[u8]], planes: Planes) -> AureaResult<YuvImage> {
        // given back to the pool when it is dropped
        let picture = DevicePicture {
            pool: Arc::clone(&self.pool),
            planes,
            read: Mutex::new(None),
        };
        let device = self.pool.context.device();
        let target = VideoPlanes {
            luma: planes.luma,
            chroma: planes.chroma,
        };
        device
            .decode_video(self.decoder, units, target)
            .map_err(|error| video_err(self.codec, error))?;
        Ok(YuvImage::on_device(picture))
    }

    /// Forgets the pictures decoded so far, for a jump to a key frame.
    pub fn reset(&mut self) -> AureaResult<()> {
        let device = self.pool.context.device();
        let reset = device.reset_video_decoder(self.decoder);
        reset.map_err(|error| video_err(self.codec, error))
    }

    /// The context it decodes on.
    pub fn context(&self) -> &Arc<ZenGpuContext> {
        &self.pool.context
    }
}

impl Drop for ZenGpuVideoDecoder {
    fn drop(&mut self) {
        let device = self.pool.context.device();
        device.destroy_video_decoder(self.decoder);
    }
}

fn video_err(codec: VideoCodec, error: GpuError) -> AureaError {
    match error {
        GpuError::Unsupported(_) | GpuError::UnsupportedFeatures(_) => {
            log::warn!("this GPU cannot decode the video: {error}");
            AureaError::CodecUnsupported(match codec {
                VideoCodec::H264 => "H.264 video",
                VideoCodec::Vp9 => "VP9 video",
                VideoCodec::Av1 => "AV1 video",
                _ => "video",
            })
        }
        // common in damaged files
        GpuError::Video(what) => {
            log::debug!("video: {what}");
            AureaError::ElementOperationFailed
        }
        error => gpu_err(error),
    }
}

/// Whether textures of `format` are drawn smooth.
pub(super) fn filters(context: &ZenGpuContext, format: Format) -> bool {
    let caps = context.device().format_caps(format);
    caps.sampled && caps.filterable
}

/// The textures of one picture, bound to slots.
#[derive(Clone, Copy)]
struct Planes {
    luma: TextureHandle,
    chroma: TextureHandle,
    slots: [u32; 2],
}

/// Textures for pictures of one size, used again once a picture is dropped.
struct Pool {
    context: Arc<ZenGpuContext>,
    sampler: SamplerHandle,
    info: VideoInfo,
    /// Where the video does not tell.
    transfer: YuvTransfer,
    free: Mutex<Vec<Planes>>,
}

impl Pool {
    fn new(
        context: &Arc<ZenGpuContext>,
        info: VideoInfo,
        transfer: YuvTransfer,
    ) -> Result<Self, GpuError> {
        let formats = info.plane_formats();
        if !formats.iter().all(|&format| filters(context, format)) {
            return Err(GpuError::Unsupported("textures of 16 bits".into()));
        }
        let sampler = context.device().create_sampler(SamplerDesc {
            min_filter: FilterMode::Linear,
            mag_filter: FilterMode::Linear,
            ..SamplerDesc::default()
        })?;
        Ok(Self {
            context: Arc::clone(context),
            sampler,
            info,
            transfer,
            free: Mutex::default(),
        })
    }

    fn take(&self) -> Result<Planes, GpuError> {
        if let Some(planes) = locked(&self.free).pop() {
            return Ok(planes);
        }
        let device = self.context.device();
        let [luma, chroma] = self.info.plane_formats();
        let luma = self.texture(luma, (self.info.width, self.info.height))?;
        let chroma = match self.texture(chroma, self.info.chroma_size()) {
            Ok(chroma) => chroma,
            Err(error) => {
                device.destroy_texture(luma);
                return Err(error);
            }
        };
        let bind = |texture| device.bind_texture(texture, self.sampler);
        if let (Some(y), Some(uv)) = (bind(luma), bind(chroma)) {
            return Ok(Planes {
                luma,
                chroma,
                slots: [y, uv],
            });
        }
        device.destroy_texture(luma);
        device.destroy_texture(chroma);
        Err(GpuError::Backend("no texture slot for video".into()))
    }

    fn texture(
        &self,
        format: Format,
        (width, height): (u32, u32),
    ) -> Result<TextureHandle, GpuError> {
        self.context.device().create_texture(TextureDesc {
            width,
            height,
            depth: 1,
            format,
            usage: TextureUsage::SAMPLED | TextureUsage::TRANSFER_DST | TextureUsage::TRANSFER_SRC,
            samples: 1,
            dimension: TexDim::D2,
            mip_levels: 1,
            array_layers: 1,
        })
    }

    fn colors(&self) -> YuvColors {
        let matrix = match self.info.matrix {
            VideoMatrix::Bt601 => YuvMatrix::Bt601,
            VideoMatrix::Bt709 => YuvMatrix::Bt709,
            VideoMatrix::Bt2020 => YuvMatrix::Bt2020,
            _ if self.info.height <= SD_ROWS => YuvMatrix::Bt601,
            _ => YuvMatrix::Bt709,
        };
        let transfer = match self.info.transfer {
            VideoTransfer::Pq => YuvTransfer::Pq,
            VideoTransfer::Hlg => YuvTransfer::Hlg,
            VideoTransfer::Unspecified => self.transfer,
            _ => YuvTransfer::Sdr,
        };
        YuvColors::new(matrix, self.info.full_range).transfer(transfer)
    }

    fn is_deep(&self) -> bool {
        self.info.depth > 8
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        let device = self.context.device();
        for planes in mem::take(&mut *locked(&self.free)) {
            device.destroy_texture(planes.luma);
            device.destroy_texture(planes.chroma);
        }
        device.destroy_sampler(self.sampler);
    }
}

/// A picture in textures of a context.
pub(crate) struct DevicePicture {
    pool: Arc<Pool>,
    planes: Planes,
    /// The picture once read back.
    read: Mutex<Option<Frame>>,
}

impl Drop for DevicePicture {
    fn drop(&mut self) {
        // drawing and decoding share a queue, so the next picture waits for draws of this one
        locked(&self.pool.free).push(self.planes);
    }
}

impl DevicePicture {
    pub(crate) fn size(&self) -> Size<u32> {
        Size::new(self.pool.info.width, self.pool.info.height)
    }

    pub(crate) fn colors(&self) -> YuvColors {
        self.pool.colors()
    }

    pub(crate) fn is_deep(&self) -> bool {
        self.pool.is_deep()
    }

    /// The slots of luma and chroma, when it is on `context`.
    pub(super) fn slots_on(&self, context: &ZenGpuContext) -> Option<[u32; 2]> {
        let same = Arc::as_ptr(&self.pool.context) == &raw const *context;
        same.then_some(self.planes.slots)
    }

    /// The picture in memory, read back on the first call. Black when its device is lost.
    pub(crate) fn frame(&self) -> AureaResult<Frame> {
        let mut read = locked(&self.read);
        if let Some(frame) = &*read {
            return Ok(frame.clone());
        }
        let frame = if self.pool.context.is_lost() {
            self.black()?
        } else {
            self.read_back()?
        };
        Ok(read.insert(frame).clone())
    }

    /// Of a sample.
    fn bytes(&self) -> usize {
        if self.is_deep() { 2 } else { 1 }
    }

    fn read_back(&self) -> AureaResult<Frame> {
        let (width, height) = (self.pool.info.width, self.pool.info.height);
        let (half_width, half_height) = self.pool.info.chroma_size();
        let whole = |texture, width, height| {
            TextureRead::new(texture, TextureRegion::rect(0, 0, width, height))
        };
        let pixels = self
            .pool
            .context
            .device()
            .read_textures(&[
                whole(self.planes.luma, width, height),
                whole(self.planes.chroma, half_width, half_height),
            ])
            .map_err(gpu_err)?;
        pixels.wait(READ_TIME).map_err(gpu_err)?;
        let bytes = self.bytes();
        let mut luma = vec![0; width as usize * height as usize * bytes];
        pixels.read_into(0, &mut luma).map_err(gpu_err)?;
        let mut chroma = vec![0; half_width as usize * half_height as usize * 2 * bytes];
        pixels.read_into(1, &mut chroma).map_err(gpu_err)?;
        let half = |at: usize| {
            let pairs = chroma.chunks_exact(2 * bytes);
            pairs
                .flat_map(|pair| &pair[at * bytes..][..bytes])
                .copied()
                .collect()
        };
        self.wrap([luma, half(0), half(1)])
    }

    fn black(&self) -> AureaResult<Frame> {
        let (width, height) = self.pool.info.chroma_size();
        // the low byte of deep samples is 0
        let plane = |sample, width: u32, height: u32| {
            let mut plane = vec![0; width as usize * height as usize * self.bytes()];
            let samples = plane.iter_mut().skip(self.bytes() - 1);
            samples.step_by(self.bytes()).for_each(|out| *out = sample);
            plane
        };
        let half = plane(128, width, height);
        let darkest = if self.pool.info.full_range { 0 } else { 16 };
        let luma = plane(darkest, self.pool.info.width, self.pool.info.height);
        self.wrap([luma, half.clone(), half])
    }

    fn wrap(&self, planes: [Vec<u8>; 3]) -> AureaResult<Frame> {
        let info = self.pool.info;
        let stride = |width: u32| width as usize * self.bytes();
        let strides = (stride(info.width), stride(info.chroma_size().0));
        let size = (info.width, info.height);
        let frame = if self.is_deep() {
            Frame::from_deep_planes(size, planes, strides)
        } else {
            Frame::from_planes(size, planes, strides)
        };
        frame
            .map(|frame| frame.with_colors(self.colors()))
            .map_err(|_| AureaError::RenderingFailed)
    }
}

opaque_debug! {
    [] ZenGpuVideoDecoder, "ZenGpuVideoDecoder" { codec }
}
