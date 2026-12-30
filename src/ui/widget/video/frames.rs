//! What the worker of a video gets its frames from.

use std::task::Waker;
use std::time::Duration;

use aurea_media::Codec;
use aurea_video::{Error as DecodeError, YuvTransfer, av1, vp8, vp9};

use super::gpu::{self, Gpu};
use super::packets::{Next, Packet, Packets};
use super::{VideoFrame, VideoSource};
use crate::image::limit_error;
use crate::render::YuvImage;
use crate::{AureaError, AureaResult};

/// Pictures held back for one that shows before them. H.264 needs no more.
const HELD: usize = 16;
/// The largest picture decoded in software, twice an 8K one.
const MAX_PIXELS: u64 = 1 << 26;

pub(super) trait Frames: Send {
    /// The next frame, in the order they show. `waker` is woken when one that has not come may be
    /// there.
    fn next(&mut self, waker: &Waker) -> AureaResult<Next<VideoFrame>>;

    /// Goes to `time`. The next frame is the one shown then, or an earlier one.
    fn seek(&mut self, time: Duration) -> AureaResult<()>;

    fn duration(&self) -> Option<Duration>;

    fn quarter_turns(&self) -> u8;
}

/// The frames of the app's own decoder.
pub(super) struct Given {
    source: Box<dyn VideoSource>,
    duration: Option<Duration>,
    quarter_turns: u8,
}

impl Given {
    pub(super) fn new(source: Box<dyn VideoSource>) -> Self {
        Self {
            duration: source.duration(),
            quarter_turns: source.quarter_turns(),
            source,
        }
    }
}

impl Frames for Given {
    fn next(&mut self, _: &Waker) -> AureaResult<Next<VideoFrame>> {
        Ok(self.source.next_frame()?.map_or(Next::End, Next::Some))
    }

    fn seek(&mut self, time: Duration) -> AureaResult<()> {
        self.source.seek(time)
    }

    fn duration(&self) -> Option<Duration> {
        self.duration
    }

    fn quarter_turns(&self) -> u8 {
        self.quarter_turns
    }
}

enum Decoder {
    Vp8(vp8::Decoder),
    /// With the transfer the file tells, as the stream does not.
    Vp9(vp9::Decoder, YuvTransfer),
    Av1(av1::Decoder),
    Gpu(gpu::Decoder),
}

impl Decoder {
    /// A decoder for the stream that starts with `packet`. VP9 and AV1 are decoded in software where
    /// the GPU does not.
    fn new(gpu: Gpu, packet: &Packet<'_>) -> AureaResult<Self> {
        let codec = packet.codec;
        if let Codec::Vp8 = codec {
            return Ok(Self::Vp8(vp8::Decoder::new(MAX_PIXELS)));
        }
        match (gpu::Decoder::new(gpu, packet), codec) {
            (Err(_), Codec::Vp9) => Ok(Self::Vp9(
                vp9::Decoder::new(MAX_PIXELS),
                YuvTransfer::from_code(packet.transfer),
            )),
            (Err(_), Codec::Av1(header)) => {
                let mut decoder = av1::Decoder::new(MAX_PIXELS);
                decoder.decode(header).map_err(av1_error)?;
                Ok(Self::Av1(decoder))
            }
            (decoder, _) => decoder.map(Self::Gpu),
        }
    }

    /// The picture of `packet`, `None` when it shows none.
    fn decode(&mut self, packet: &[u8]) -> AureaResult<Option<YuvImage>> {
        match self {
            Self::Vp8(decoder) => {
                let frame = decoder
                    .decode(packet)
                    .map_err(|error| decode_error(error, "VP8 video"))?;
                Ok(frame.map(YuvImage::from))
            }
            Self::Vp9(decoder, transfer) => {
                let frame = decoder
                    .decode(packet)
                    .map_err(|error| decode_error(error, "VP9 video"))?;
                let colored = frame.map(|frame| {
                    let colors = frame.colors().transfer(*transfer);
                    frame.with_colors(colors)
                });
                Ok(colored.map(YuvImage::from))
            }
            Self::Av1(decoder) => {
                let still = decoder.decode(packet).map_err(av1_error)?;
                let frame = still.map(|still| still.to_frame()).transpose();
                Ok(frame.map_err(av1_error)?.map(YuvImage::from))
            }
            Self::Gpu(decoder) => decoder.decode(packet).map(Some),
        }
    }

    fn is_lost(&self) -> bool {
        match self {
            Self::Vp8(_) | Self::Vp9(..) | Self::Av1(_) => false,
            Self::Gpu(decoder) => decoder.is_lost(),
        }
    }
}

fn av1_error(error: DecodeError) -> AureaError {
    decode_error(error, "AV1 video")
}

fn decode_error(error: DecodeError, what: &'static str) -> AureaError {
    match error {
        DecodeError::TooLarge => limit_error(),
        DecodeError::Unsupported => AureaError::CodecUnsupported(what),
        _ => AureaError::ElementOperationFailed,
    }
}

/// A decoder and the format it is for.
struct Open {
    codec: Codec,
    size: (u32, u32),
    transfer: u8,
    decoder: Decoder,
}

impl Open {
    fn fits(&self, packet: &Packet<'_>) -> bool {
        self.codec == *packet.codec && self.size == packet.size && self.transfer == packet.transfer
    }
}

type Picture = (Duration, YuvImage);

/// The frames decoded from packets.
pub(super) struct Decoded {
    packets: Box<dyn Packets>,
    /// The device to decode on.
    gpu: Gpu,
    /// From the first packet on, with what it is for.
    decoder: Option<Open>,
    /// Pictures for later.
    held: Vec<Picture>,
    /// Where a seek goes, until its picture is given, and the best one so far.
    goal: Option<Duration>,
    found: Option<Picture>,
    /// The last picture given since a seek.
    last: Option<Picture>,
    /// Where it is.
    at: Duration,
    /// Why the last packet did not decode, until one does.
    error: Option<AureaError>,
}

impl Decoded {
    pub(super) fn new(packets: Box<dyn Packets>, gpu: Gpu) -> Self {
        Self {
            packets,
            gpu,
            decoder: None,
            held: Vec::new(),
            goal: None,
            found: None,
            last: None,
            at: Duration::ZERO,
            error: None,
        }
    }

    /// Decodes the next packet. `Next::Some` when there was one.
    ///
    /// A damaged one is skipped, and decoding recovers at the next key frame.
    fn decode(&mut self, waker: &Waker) -> AureaResult<Next<()>> {
        let packet = match self.packets.next(waker)? {
            Next::Some(packet) => packet,
            Next::Waiting => return Ok(Next::Waiting),
            Next::End => return Ok(Next::End),
        };
        if !self.decoder.as_ref().is_some_and(|open| open.fits(&packet)) {
            if let Some(Decoder::Gpu(old)) = self.decoder.take().map(|open| open.decoder) {
                self.gpu = old.gpu();
            }
            let decoder = Decoder::new(self.gpu.clone(), &packet)?;
            self.decoder = Some(Open {
                codec: packet.codec.clone(),
                size: packet.size,
                transfer: packet.transfer,
                decoder,
            });
        }
        let Some(Open { decoder, .. }) = &mut self.decoder else {
            return Ok(Next::Some(()));
        };
        match decoder.decode(packet.data) {
            Ok(image) => {
                self.held.extend(image.map(|image| (packet.time, image)));
                self.error = None;
            }
            Err(error) if error.is_unsupported() || decoder.is_lost() => return Err(error),
            Err(error) => self.error = Some(error),
        }
        Ok(Next::Some(()))
    }

    /// Takes the held picture that shows first, once none before it is left to decode.
    fn take_held(&mut self) -> Option<Picture> {
        let times = self.held.iter().enumerate();
        let (first, &(time, _)) = times.min_by_key(|(_, (time, _))| *time)?;
        let due = self.packets.earliest().is_none_or(|next| time < next);
        (due || self.held.len() > HELD).then(|| self.held.swap_remove(first))
    }

    /// Whether `picture` is the one to show next. One up to the goal of a seek waits for a better
    /// one, and one that was shown is dropped.
    fn pick(&mut self, picture: Picture) -> Option<Picture> {
        if self.last.as_ref().is_some_and(|last| picture.0 <= last.0) {
            return None;
        }
        if self.goal.is_some_and(|goal| picture.0 <= goal) {
            self.found = Some(picture);
            return None;
        }
        let Some(found) = self.take_found() else {
            return Some(picture);
        };
        self.held.push(picture);
        Some(found)
    }

    /// The picture a seek went to. It is over then.
    fn take_found(&mut self) -> Option<Picture> {
        self.goal = None;
        self.found.take()
    }

    fn next_picture(&mut self, waker: &Waker) -> AureaResult<Next<Picture>> {
        loop {
            if let Some(picture) = self.take_held() {
                match self.pick(picture) {
                    Some(picture) => return Ok(Next::Some(picture)),
                    None => continue,
                }
            }
            let missing = match self.decode(waker)? {
                Next::Some(()) => continue,
                Next::Waiting => Next::Waiting,
                Next::End => Next::End,
            };
            if self.found.is_some() {
                return Ok(self.take_found().map_or(missing, Next::Some));
            }
            return match self.error.take() {
                Some(error) if matches!(missing, Next::End) => Err(error),
                _ => Ok(missing),
            };
        }
    }

    fn go(&mut self, time: Duration) -> AureaResult<()> {
        self.goal = Some(time);
        self.at = time;
        match &self.last {
            // decoding goes on to there, unless a later key frame is closer
            Some(last) if last.0 <= time => {
                if !self.packets.seek_ahead(time)? {
                    self.found = Some(last.clone());
                    return Ok(());
                }
            }
            _ => self.packets.seek(time)?,
        }
        self.held.clear();
        self.found = None;
        self.last = None;
        self.error = None;
        match &mut self.decoder {
            Some(Open {
                decoder: Decoder::Gpu(decoder),
                ..
            }) => decoder.reset(),
            _ => Ok(()),
        }
    }

    /// Whether the device was lost, and decoding goes on with another.
    fn renew(&mut self) -> AureaResult<bool> {
        match &mut self.decoder {
            Some(Open {
                decoder: Decoder::Gpu(decoder),
                ..
            }) => decoder.renew(),
            _ => Ok(false),
        }
    }
}

impl Frames for Decoded {
    fn next(&mut self, waker: &Waker) -> AureaResult<Next<VideoFrame>> {
        let mut next = self.next_picture(waker);
        if self.renew()? {
            self.last = None;
            self.go(self.at)?;
            next = self.next_picture(waker);
        }
        Ok(match next? {
            Next::Some((time, image)) => {
                self.last = Some((time, image.clone()));
                self.at = time;
                Next::Some(VideoFrame::new(time, image))
            }
            Next::Waiting => Next::Waiting,
            Next::End => Next::End,
        })
    }

    fn seek(&mut self, time: Duration) -> AureaResult<()> {
        let gone = self.go(time);
        if self.renew()? {
            self.last = None;
            return self.go(time);
        }
        gone
    }

    fn duration(&self) -> Option<Duration> {
        self.packets.duration()
    }

    fn quarter_turns(&self) -> u8 {
        self.packets.quarter_turns()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::MediaSource;
    use crate::render::Image;
    #[cfg(feature = "zengpu")]
    use crate::render::ZenGpuContext;
    use crate::ui::widget::video::VideoPicture;
    use crate::ui::widget::video::file::Input;
    use crate::ui::widget::video::packets::{self, InStream};

    const VP8: &[u8] = include_bytes!("../../../../aurea-video/tests/clip.webm");
    const VP9: &[u8] = include_bytes!("../../../../aurea-video/tests/vp9.webm");
    const AV1: &[u8] = include_bytes!("../../../../aurea-video/tests/av1.webm");
    #[cfg(feature = "zengpu")]
    const H264: &[u8] = include_bytes!("../../../../aurea-video/tests/clip.mp4");

    fn rgba(frame: &VideoFrame) -> AureaResult<Image> {
        match &frame.picture {
            VideoPicture::Rgba(image) => Ok(image.clone()),
            VideoPicture::Yuv(image) => image.image(),
        }
    }

    fn next(clip: &mut Decoded) -> AureaResult<Option<VideoFrame>> {
        Ok(match clip.next(Waker::noop())? {
            Next::Some(frame) => Some(frame),
            Next::Waiting | Next::End => None,
        })
    }

    /// The frames up to the end, or to where it waits.
    fn rest(clip: &mut Decoded) -> AureaResult<Vec<(Duration, Image)>> {
        let mut frames = Vec::new();
        while let Some(frame) = next(clip)? {
            frames.push((frame.time, rgba(&frame)?));
        }
        Ok(frames)
    }

    fn same(one: &[(Duration, Image)], other: &[(Duration, Image)]) -> bool {
        let mut both = one.iter().zip(other);
        one.len() == other.len() && both.all(|((a, x), (b, y))| a == b && x.data[..] == y.data[..])
    }

    fn in_software(file: &[u8]) -> AureaResult<Decoded> {
        let packets = packets::open(Input::Bytes(file.into()))?;
        Ok(Decoded::new(packets, Gpu::of_this_thread()))
    }

    fn seeks_as_it_plays(clip: &mut Decoded) -> AureaResult<()> {
        clip.seek(Duration::ZERO)?;
        let played = rest(clip)?;
        assert!(played.is_sorted_by(|(a, _), (b, _)| a < b));
        let shown = |ms| {
            let time = Duration::from_millis(ms);
            let at = played.partition_point(|(at, _)| *at <= time) - 1;
            (time, &played[at..])
        };
        for ms in [900, 0, 433, 9000] {
            let (time, expected) = shown(ms);
            clip.seek(time)?;
            assert!(same(&rest(clip)?, expected), "at {ms} ms");
        }
        // on from a frame without a jump back, also to the same one
        for ms in [100, 110, 433, 433, 700, 200, 9000, 9000] {
            let (time, expected) = shown(ms);
            clip.seek(time)?;
            let frame = next(clip)?.expect("a frame");
            assert!(
                same(&[(frame.time, rgba(&frame)?)], &expected[..1]),
                "at {ms} ms"
            );
        }
        Ok(())
    }

    #[test]
    fn a_seek_gives_the_frame_that_playing_there_shows() -> AureaResult<()> {
        for file in [VP8, VP9, AV1] {
            seeks_as_it_plays(&mut in_software(file)?)?;
        }
        Ok(())
    }

    #[test]
    fn a_stream_plays_as_the_file_does() -> AureaResult<()> {
        let played = rest(&mut in_software(VP8)?)?;
        let source = MediaSource::new();
        let buffer = source.add_buffer();
        let packets = Box::new(InStream::new(&source));
        let mut clip = Decoded::new(packets, Gpu::of_this_thread());
        let mut frames = Vec::new();
        for part in VP8.chunks(VP8.len() / 7) {
            buffer.append(part)?;
            frames.extend(rest(&mut clip)?);
        }
        source.finish();
        assert!(same(&frames, &played));
        seeks_as_it_plays(&mut clip)
    }

    #[test]
    fn a_part_that_took_the_place_of_another_plays_no_frame_twice() -> AureaResult<()> {
        let played = rest(&mut in_software(VP8)?)?;
        let source = MediaSource::new();
        let buffer = source.add_buffer();
        buffer.append(VP8)?;
        source.finish();
        let packets = Box::new(InStream::new(&source));
        let mut clip = Decoded::new(packets, Gpu::of_this_thread());
        let mut frames = Vec::new();
        for _ in 0..10 {
            let frame = next(&mut clip)?.expect("a frame");
            frames.push((frame.time, rgba(&frame)?));
        }
        buffer.abort();
        buffer.append(VP8)?;
        source.finish();
        frames.extend(rest(&mut clip)?);
        assert!(same(&frames, &played));
        Ok(())
    }

    /// `None` when no GPU here decodes it.
    #[cfg(feature = "zengpu")]
    fn on_gpu(file: &'static [u8]) -> Option<Decoded> {
        let gpu = Gpu::given(ZenGpuContext::new().ok()?.into());
        let packets = packets::open(Input::Bytes(file.into())).ok()?;
        let mut clip = Decoded::new(packets, gpu);
        clip.next(Waker::noop()).ok()?;
        // VP9 and AV1 may be decoded in software
        let is_there =
            matches!(&clip.decoder, Some(open) if matches!(open.decoder, Decoder::Gpu(_)));
        is_there.then_some(clip)
    }

    #[cfg(feature = "zengpu")]
    #[test]
    fn a_seek_on_the_gpu_gives_the_frame_that_playing_there_shows() -> AureaResult<()> {
        for mut clip in [H264, VP9, AV1].into_iter().filter_map(on_gpu) {
            seeks_as_it_plays(&mut clip)?;
        }
        Ok(())
    }

    #[cfg(all(feature = "zengpu", not(target_vendor = "apple")))]
    #[test]
    fn it_goes_on_where_it_was_after_the_device_is_lost() -> AureaResult<()> {
        for mut clip in [H264, VP9, AV1].into_iter().filter_map(on_gpu) {
            let mut last = Duration::ZERO;
            for _ in 0..5 {
                last = next(&mut clip)?.expect("a frame").time;
            }
            if let Some(Open {
                decoder: Decoder::Gpu(decoder),
                ..
            }) = &clip.decoder
            {
                decoder.context().device().simulate_loss();
            }
            assert_eq!(next(&mut clip)?.expect("a frame").time, last);
            assert!(next(&mut clip)?.expect("a frame").time > last);
        }
        Ok(())
    }
}
