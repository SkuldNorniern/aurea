//! Opus: speech, music, and both at once.

mod celt;
mod packet;
mod range;
mod silk;

use alloc::vec::Vec;
use core::fmt::{Debug, Formatter, Result as FmtResult};

use crate::Error;
use celt::{Frame, LEAST, Window, window};
use packet::{Kind, Mode, Packet, Width};
use range::Range;
use silk::Speech;

/// Half of what overlaps where one half takes over from the other: 2.5 ms.
const FADE: usize = LEAST;

/// The first band of music on top of speech.
const SPLIT: usize = 17;

/// The most channels.
const MOST: usize = 2;

/// Decodes the packets of one track, as WebM and MP4 files hold them, to 48 kHz.
///
/// ```no_run
/// use aurea_audio::opus::Decoder;
///
/// # fn next_packet() -> Option<Vec<u8>> { None }
/// # fn f() -> Result<(), aurea_audio::Error> {
/// let mut decoder = Decoder::new(2)?;
/// let mut samples = Vec::new();
/// while let Some(packet) = next_packet() {
///     decoder.decode(&packet, &mut samples)?;
///     println!("{} samples", samples.len() / 2);
/// }
/// # Ok(())
/// # }
/// ```
pub struct Decoder {
    channels: usize,
    silk: silk::Decoder,
    celt: celt::Decoder,
    window: Window,
    /// How the last frame was coded.
    last: Option<Mode>,
    /// Whether the last frame ended with sound for the change to music.
    is_bridged: bool,
}

/// The bands of a frame of music.
fn frame_of(kind: Kind, len: usize, start: usize) -> Frame {
    Frame {
        size: (len / LEAST).trailing_zeros() as usize,
        start,
        end: match kind.width {
            Width::Narrow => 13,
            Width::Medium | Width::Wide => 17,
            Width::SuperWide => 19,
            Width::Full => 21,
        },
        channels: 1 + usize::from(kind.is_stereo),
        is_short: false,
    }
}

/// The rest of a frame that comes with 5 ms more, for a change between speech and music.
struct Extra<'a> {
    data: &'a [u8],
    /// Whether it goes before the frame, from music to speech.
    is_before: bool,
}

/// Reads whether there is an [`Extra`], and takes it off the end.
fn read_extra<'a>(range: &mut Range<'a>, mode: Mode) -> Result<Option<Extra<'a>>, Error> {
    let is_hybrid = mode == Mode::Hybrid;
    let least = if is_hybrid { 37 } else { 17 };
    if range.used() + least > range.size() || is_hybrid && !range.rare(12) {
        return Ok(None);
    }
    let is_before = range.rare(1);
    let left = (range.size() - range.used()).max(0).unsigned_abs() as usize / 8;
    let count = if is_hybrid {
        range.even(256) as usize + 2
    } else {
        left
    };
    let data = range.cut(count);
    if range.is_over() {
        return Err(Error::Damaged);
    }
    Ok(Some(Extra { data, is_before }))
}

impl Debug for Decoder {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Decoder").finish_non_exhaustive()
    }
}

impl Decoder {
    /// Gives samples for one channel or two, whatever the packets have. [`Error::Unsupported`] for
    /// more.
    pub fn new(channels: u8) -> Result<Self, Error> {
        if !(1..=2).contains(&channels) {
            return Err(Error::Unsupported);
        }
        let channels = channels.into();
        Ok(Self {
            channels,
            silk: silk::Decoder::new(channels),
            celt: celt::Decoder::new(channels),
            window: window(),
            last: None,
            is_bridged: false,
        })
    }

    /// Forgets the packets before, for a jump to another place.
    pub fn reset(&mut self) {
        self.silk.reset();
        self.celt.reset();
        self.last = None;
        self.is_bridged = false;
    }

    /// Decodes a packet into `samples`, one of each channel in turn. Empty after an error, and the
    /// next packet can still be decoded.
    pub fn decode(&mut self, packet: &[u8], samples: &mut Vec<f32>) -> Result<(), Error> {
        samples.clear();
        let packet = Packet::read(packet)?;
        samples.resize(packet.len() * self.channels, 0.0);
        let len = packet.kind.len * self.channels;
        for (frame, out) in packet.frames().zip(samples.chunks_exact_mut(len)) {
            // a frame with nothing in it is silence between words, or was lost
            let decoded = if frame.len() < 2 {
                self.conceal(packet.kind, out);
                Ok(())
            } else {
                self.decode_frame(frame, packet.kind, out)
            };
            if let Err(error) = decoded {
                samples.clear();
                return Err(error);
            }
        }
        Ok(())
    }

    fn decode_frame(&mut self, frame: &[u8], kind: Kind, out: &mut [f32]) -> Result<(), Error> {
        let mut range = Range::new(frame);
        let last = self.last;
        let is_music = kind.mode == Mode::Celt;
        let was_music = last == Some(Mode::Celt);
        let is_change = last.is_some() && is_music != was_music && !self.is_bridged;
        let mut bridge = [0.0; 2 * FADE * MOST];
        let bridge = &mut bridge[..2 * FADE * self.channels];
        let mut extra = None;
        if !is_music {
            if was_music {
                self.silk.reset();
            }
            self.silk.decode(&mut range, speech_of(kind, kind.len), out);
            extra = read_extra(&mut range, kind.mode)?;
        }
        let after = extra.as_ref().filter(|extra| !extra.is_before);
        let before = extra.as_ref().filter(|extra| extra.is_before);
        if let Some(extra) = before {
            self.decode_extra(extra.data, kind, bridge)?;
        } else if is_change && after.is_none() {
            // the packets have nothing for the change, so what was there goes on over it
            let len = bridge.len().min(out.len());
            self.conceal(kind, &mut bridge[..len]);
        }
        if kind.mode != Mode::Silk {
            self.decode_music(&mut range, kind, out)?;
        } else if last == Some(Mode::Hybrid) && !(self.is_bridged && before.is_some()) {
            self.end_music(kind, out)?;
        }
        if let Some(extra) = after {
            self.celt.reset();
            self.decode_extra(extra.data, kind, bridge)?;
            let half = bridge.len() / 2;
            let end = out.len() - half;
            self.fade(&mut out[end..], &bridge[half..], false);
        } else if is_change || before.is_some() {
            self.take_over(bridge, out);
        }
        self.last = Some(kind.mode);
        self.is_bridged = after.is_some();
        Ok(())
    }

    /// Decodes music into `out`, on top of the speech when there is some.
    fn decode_music(
        &mut self,
        range: &mut Range<'_>,
        kind: Kind,
        out: &mut [f32],
    ) -> Result<(), Error> {
        if self.last.is_some_and(|last| last != kind.mode) && !self.is_bridged {
            self.celt.reset();
        }
        if kind.mode == Mode::Celt {
            return self.celt.decode(range, frame_of(kind, kind.len, 0), out);
        }
        let mut high = [0.0; 960 * MOST];
        let high = &mut high[..out.len()];
        let decoded = self
            .celt
            .decode(range, frame_of(kind, kind.len, SPLIT), high);
        add(out, high);
        decoded
    }

    /// Lets the music on top of speech end, in a frame without.
    fn end_music(&mut self, kind: Kind, out: &mut [f32]) -> Result<(), Error> {
        let mut end = [0.0; FADE * MOST];
        let end = &mut end[..FADE * self.channels];
        self.celt.fade(1 + usize::from(kind.is_stereo), end)?;
        add(out, end);
        Ok(())
    }

    /// Goes from `bridge` over to `out`, in its second half. A frame of 2.5 ms has no time for the
    /// first.
    fn take_over(&self, bridge: &[f32], out: &mut [f32]) {
        let half = bridge.len() / 2;
        let start = if out.len() < bridge.len() { 0 } else { half };
        out[..start].copy_from_slice(&bridge[..start]);
        self.fade(&mut out[start..][..half], &bridge[start..][..half], true);
    }

    fn decode_extra(&mut self, data: &[u8], kind: Kind, out: &mut [f32]) -> Result<(), Error> {
        let frame = frame_of(kind, 2 * FADE, 0);
        self.celt.decode(&mut Range::new(data), frame, out)
    }

    /// Fades 2.5 ms of `out` over with `other`, from it or to it.
    fn fade(&self, out: &mut [f32], other: &[f32], is_from: bool) {
        let count = self.channels;
        let pairs = out.chunks_exact_mut(count).zip(other.chunks_exact(count));
        for ((out, other), window) in pairs.zip(self.window) {
            let part = window * window;
            let part = if is_from { part } else { 1.0 - part };
            for (out, other) in out.iter_mut().zip(other) {
                *out = *out * part + other * (1.0 - part);
            }
        }
    }

    /// Goes on as the last frame was, in place of one that is not there.
    fn conceal(&mut self, kind: Kind, out: &mut [f32]) {
        out.fill(0.0);
        let Some(last) = self.last else {
            return;
        };
        for out in out.chunks_mut(960 * self.channels) {
            let mut part = [0.0; 960 * MOST];
            let len = out.len() / self.channels;
            if last != Mode::Celt {
                // speech goes on for 10 ms at least
                let speech = speech_of(kind, len.max(480));
                let part = &mut part[..len.max(480) * self.channels];
                self.silk.conceal(speech, part);
                add(out, part);
            }
            if last != Mode::Silk {
                let start = if last == Mode::Hybrid { SPLIT } else { 0 };
                let part = &mut part[..out.len()];
                self.celt.conceal(&frame_of(kind, len, start), part);
                add(out, part);
            }
        }
    }
}

fn add(out: &mut [f32], more: &[f32]) {
    for (out, more) in out.iter_mut().zip(more) {
        *out += more;
    }
}

fn speech_of(kind: Kind, len: usize) -> Speech {
    Speech {
        rate: match kind.width {
            Width::Narrow => 8,
            Width::Medium => 12,
            _ => 16,
        },
        time: len / 48,
        is_stereo: kind.is_stereo,
    }
}
