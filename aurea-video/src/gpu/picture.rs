//! Pictures in textures.

use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::{Debug, Formatter, Result as FmtResult};
use core::mem;
use core::ptr;
use core::time::Duration;
use std::sync::Mutex;

use zengpu::hal::{
    FilterMode, Format, GpuDevice, GpuError, SamplerDesc, SamplerHandle, TexDim, TextureDesc,
    TextureHandle, TextureRead, TextureRegion, TextureUsage, VideoInfo, VideoMatrix, VideoTransfer,
};

use super::{Context, failed, is_smooth, locked};
use crate::{Error, Frame, YuvColors, YuvMatrix, YuvTransfer};

/// How long a picture may take to come back from the GPU.
const READ_TIME: Duration = Duration::from_secs(5);

/// The textures of one picture, bound to slots.
#[derive(Clone, Copy)]
pub(super) struct Planes {
    pub(super) luma: TextureHandle,
    pub(super) chroma: TextureHandle,
    slots: [u32; 2],
}

/// Textures for pictures of one size, used again once a picture is dropped.
pub(super) struct Pool {
    pub(super) context: Arc<dyn Context>,
    sampler: SamplerHandle,
    pub(super) info: VideoInfo,
    /// Where the video does not tell.
    pub(super) transfer: YuvTransfer,
    free: Mutex<Vec<Planes>>,
}

impl Pool {
    pub(super) fn new(
        context: &Arc<dyn Context>,
        info: VideoInfo,
        transfer: YuvTransfer,
    ) -> Result<Self, GpuError> {
        let device = context.device();
        let mut formats = info.plane_formats().into_iter();
        if !formats.all(|format| is_smooth(device, format)) {
            return Err(GpuError::Unsupported("textures of 16 bits".into()));
        }
        let sampler = device.create_sampler(SamplerDesc {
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

    pub(super) fn take(&self) -> Result<Planes, GpuError> {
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
            _ => YuvMatrix::of_height(self.info.height),
        };
        let transfer = match self.info.transfer {
            VideoTransfer::Pq => YuvTransfer::Pq,
            VideoTransfer::Hlg => YuvTransfer::Hlg,
            VideoTransfer::Unspecified => self.transfer,
            _ => YuvTransfer::Sdr,
        };
        YuvColors::new(matrix, self.info.full_range).transfer(transfer)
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

/// A picture in textures of a [`Context`]: one for luma, one for both chroma planes. Clones share
/// them, and the last one gives them back for the next picture.
#[derive(Clone)]
pub struct Picture(Arc<Inside>);

struct Inside {
    pool: Arc<Pool>,
    planes: Planes,
    /// The picture once read back.
    read: Mutex<Option<Frame>>,
}

impl Drop for Inside {
    fn drop(&mut self) {
        // drawing and decoding share a queue, so the next picture waits for draws of this one
        locked(&self.pool.free).push(self.planes);
    }
}

impl Debug for Picture {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Picture")
            .field("size", &(self.width(), self.height()))
            .finish_non_exhaustive()
    }
}

impl Picture {
    pub(super) fn new(pool: &Arc<Pool>, planes: Planes) -> Self {
        Self(Arc::new(Inside {
            pool: Arc::clone(pool),
            planes,
            read: Mutex::new(None),
        }))
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.info().width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.info().height
    }

    /// How its samples give colours.
    pub fn colors(&self) -> YuvColors {
        self.0.pool.colors()
    }

    /// Whether its samples have two bytes.
    pub fn is_deep(&self) -> bool {
        self.info().depth > 8
    }

    /// The slots that luma and chroma are bound to, when it is on `context`.
    pub fn slots_on(&self, context: &dyn Context) -> Option<[u32; 2]> {
        let own = Arc::as_ptr(&self.0.pool.context);
        ptr::addr_eq(own, context).then_some(self.0.planes.slots)
    }

    /// The picture in memory, read back on the first call. Black when its device is lost.
    pub fn frame(&self) -> Result<Frame, Error> {
        let mut read = locked(&self.0.read);
        if let Some(frame) = &*read {
            return Ok(frame.clone());
        }
        let frame = if self.0.pool.context.is_lost() {
            self.black()?
        } else {
            self.read_back()?
        };
        Ok(read.insert(frame).clone())
    }

    fn info(&self) -> &VideoInfo {
        &self.0.pool.info
    }

    /// Of a sample.
    fn bytes(&self) -> usize {
        if self.is_deep() { 2 } else { 1 }
    }

    fn read_back(&self) -> Result<Frame, Error> {
        let (width, height) = (self.width(), self.height());
        let (half_width, half_height) = self.info().chroma_size();
        let whole = |texture, width, height| {
            TextureRead::new(texture, TextureRegion::rect(0, 0, width, height))
        };
        let planes = self.0.planes;
        let device = self.0.pool.context.device();
        let pixels = device
            .read_textures(&[
                whole(planes.luma, width, height),
                whole(planes.chroma, half_width, half_height),
            ])
            .map_err(failed)?;
        pixels.wait(READ_TIME).map_err(failed)?;
        let bytes = self.bytes();
        let mut luma = vec![0; width as usize * height as usize * bytes];
        pixels.read_into(0, &mut luma).map_err(failed)?;
        let mut chroma = vec![0; half_width as usize * half_height as usize * 2 * bytes];
        pixels.read_into(1, &mut chroma).map_err(failed)?;
        let half = |at: usize| {
            let pairs = chroma.chunks_exact(2 * bytes);
            pairs
                .flat_map(|pair| &pair[at * bytes..][..bytes])
                .copied()
                .collect()
        };
        self.wrap([luma, half(0), half(1)])
    }

    fn black(&self) -> Result<Frame, Error> {
        let (width, height) = self.info().chroma_size();
        // the low byte of deep samples is 0
        let plane = |sample, width: u32, height: u32| {
            let mut plane = vec![0; width as usize * height as usize * self.bytes()];
            let samples = plane.iter_mut().skip(self.bytes() - 1);
            samples.step_by(self.bytes()).for_each(|out| *out = sample);
            plane
        };
        let half = plane(128, width, height);
        let darkest = if self.info().full_range { 0 } else { 16 };
        let luma = plane(darkest, self.width(), self.height());
        self.wrap([luma, half.clone(), half])
    }

    fn wrap(&self, planes: [Vec<u8>; 3]) -> Result<Frame, Error> {
        let stride = |width: u32| width as usize * self.bytes();
        let strides = (stride(self.width()), stride(self.info().chroma_size().0));
        let size = (self.width(), self.height());
        let frame = if self.is_deep() {
            Frame::from_deep_planes(size, planes, strides)
        } else {
            Frame::from_planes(size, planes, strides)
        };
        frame.map(|frame| frame.with_colors(self.colors()))
    }
}
