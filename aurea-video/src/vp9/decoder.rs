//! Takes packets apart and keeps what later frames build on.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt::{Debug, Formatter, Result as FmtResult};

use super::block::Motion;
use super::chances::{self, Chances};
use super::frame::{Before, decode};
use super::header::{Carried, Header, Request, read};
use super::picture::Kept;
use crate::common::crew;
use crate::common::grid::Grid;
use crate::common::sample::Picture;
use crate::{Error, Frame};

/// Pictures that later frames can be predicted from.
const SLOTS: usize = 8;
/// Frames in a packet that has several, at most.
const MOST_FRAMES: usize = 8;
/// Pictures without a use that are kept for the next frames.
const SPARES: usize = 4;

/// Decodes a VP9 stream a packet at a time, in the order they are stored.
///
/// Samples of 8 bits stay so, deeper ones give a [deep](Frame::is_deep) frame. Chroma of more samples
/// than 4:2:0 has is averaged.
///
/// ```
/// use aurea_video::vp9::Decoder;
///
/// # fn main() -> Result<(), aurea_video::Error> {
/// let mut decoder = Decoder::new(1920 * 1080);
/// # let packets: [&[u8]; 0] = [];
/// for packet in packets {
///     if let Some(frame) = decoder.decode(packet)? {
///         println!("{}x{}", frame.width(), frame.height());
///     }
/// }
/// # Ok(())
/// # }
/// ```
pub struct Decoder {
    max_pixels: u64,
    carried: Box<Carried>,
    slots: Box<[Option<Kept>; SLOTS]>,
    /// Those that frames start from.
    contexts: Box<[Chances; 4]>,
    /// The frame before, as far as the next one takes something from it.
    last: Last,
    motion: Grid<Motion>,
    segments: Option<Grid<u8>>,
    spares: Vec<Picture>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Last {
    size: (u32, u32),
    shown: bool,
    key: bool,
}

impl Debug for Decoder {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Decoder").finish_non_exhaustive()
    }
}

impl Decoder {
    /// A decoder that refuses frames of more than `max_pixels`.
    #[must_use]
    pub fn new(max_pixels: u64) -> Self {
        Self {
            max_pixels,
            carried: Box::default(),
            slots: Box::new([const { None }; SLOTS]),
            contexts: Box::default(),
            last: Last::default(),
            motion: Grid::default(),
            segments: None,
            spares: Vec::new(),
        }
    }

    /// Decodes one packet. `None` when it shows no picture, and the last one when it shows several.
    ///
    /// A stream starts at a key frame. After an error the packets up to the next key frame are
    /// [`Error::Damaged`] too.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Option<Frame>, Error> {
        let shown = self.read(packet);
        if shown.is_err() {
            self.slots.fill(None);
            self.last = Last::default();
        }
        shown?.map(|kept| kept.show()).transpose()
    }

    fn read(&mut self, packet: &[u8]) -> Result<Option<Kept>, Error> {
        let (sizes, count) = sizes(packet);
        let mut rest = packet;
        let mut shown = None;
        for &size in &sizes[..count] {
            let (frame, after) = rest.split_at_checked(size).ok_or(Error::Damaged)?;
            rest = after;
            if !frame.is_empty() {
                shown = self.frame(frame)?.or(shown);
            }
        }
        Ok(shown)
    }

    fn frame(&mut self, data: &[u8]) -> Result<Option<Kept>, Error> {
        let sizes = self.slots.each_ref().map(|slot| Some(slot.as_ref()?.size));
        let header = match read(data, &mut self.carried, &sizes)? {
            Request::Show(slot) => {
                return self.slots[slot].clone().ok_or(Error::Damaged).map(Some);
            }
            Request::Decode(header) => header,
        };
        let pixels = u64::from(header.size.0) * u64::from(header.size.1);
        if pixels > self.max_pixels {
            return Err(Error::TooLarge);
        }
        let is_same = header.size == self.last.size;
        let is_apart = header.is_intra() || header.resilient;
        if is_apart {
            self.forget(&header);
        }
        if is_apart || !is_same {
            self.segments = None;
        }
        // those of a picture of its own are always the first ones
        let context = if is_apart { 0 } else { header.context };
        let own = &self.contexts[context];
        let before = Before {
            chances: own,
            motion: (is_same && self.last.shown && !is_apart).then_some(&self.motion),
            segments: self.segments.as_ref(),
            slots: &self.slots,
            threads: crew::threads(pixels),
        };
        let done = decode(data, &header, &before, &mut self.spares)?;
        if header.keep_chances {
            self.contexts[context] = match done.counts {
                Some(counts) => chances::learn(&done.chances, own, &counts, &header, self.last.key),
                None => *done.chances,
            };
        }
        self.motion = done.motion;
        if done.segments.is_some() {
            self.segments = done.segments;
        }
        self.last = Last {
            size: header.size,
            shown: header.shown,
            key: header.key,
        };
        let kept = Kept {
            picture: done.picture,
            size: header.size,
            format: header.format,
        };
        self.keep(&kept, header.refresh);
        Ok(header.shown.then_some(kept))
    }

    /// Starts anew with the chances that a frame asks for.
    fn forget(&mut self, header: &Header) {
        if header.key || header.resilient || header.reset == 3 {
            self.contexts.fill(Chances::default());
        } else if header.reset == 2 {
            self.contexts[header.context] = Chances::default();
        }
    }

    fn keep(&mut self, kept: &Kept, refresh: u8) {
        for (at, slot) in self.slots.iter_mut().enumerate() {
            if refresh >> at & 1 == 1
                && let Some(old) = slot.replace(kept.clone())
                && self.spares.len() < SPARES
            {
                self.spares.push(old.picture);
            }
        }
    }
}

/// How many bytes each frame of a packet has, and how many of them there are.
fn sizes(packet: &[u8]) -> ([usize; MOST_FRAMES], usize) {
    const MARKER: u8 = 0b110;
    let mut sizes = [0; MOST_FRAMES];
    sizes[0] = packet.len();
    let Some(&last) = packet.last() else {
        return (sizes, 0);
    };
    let count = usize::from(last & 7) + 1;
    let bytes = usize::from(last >> 3 & 3) + 1;
    let start = packet.len().checked_sub(2 + count * bytes);
    let index = start.map_or(&[][..], |start| &packet[start..]);
    if last >> 5 != MARKER || index.first() != Some(&last) {
        return (sizes, 1);
    }
    for (size, told) in sizes
        .iter_mut()
        .zip(index[1..].chunks_exact(bytes))
        .take(count)
    {
        let bytes = told.iter().rev();
        *size = bytes.fold(0, |size, &byte| size << 8 | usize::from(byte));
    }
    (sizes, count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_index_at_the_end_tells_the_frames() {
        // two frames, sizes of two bytes
        let marker = 0b1100_1001;
        let packet = [1, 2, 3, marker, 1, 0, 2, 0, marker];
        let (all, count) = sizes(&packet);
        assert_eq!(all[..count], [1, 2]);
        // not when it does not start as it ends
        let (all, count) = sizes(&packet[4..]);
        assert_eq!(all[..count], [5]);
    }
}
