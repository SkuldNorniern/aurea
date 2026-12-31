//! Takes packets apart and keeps what later pictures build on.

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::fmt::{Debug, Formatter, Result as FmtResult};

use super::map::Map;
use super::queue::Queue;
use super::references::References;
use super::sets::{Active, HEAD, Sequence, Sets};
use super::slice::{Start, Unit, read};
use super::work::Work;
use crate::common::nal::{Bits, Payload};
use crate::common::pool::Pool;
use crate::{Error, Frame};

/// Decodes an H.265 stream a packet at a time, in the order they are stored.
///
/// Samples of 8 bits stay so, those of up to 12 give a [deep](Frame::is_deep) frame. Chroma of more
/// samples than 4:2:0 has is averaged, and pictures without chroma are grey.
///
/// ```
/// use aurea_video::h265::Decoder;
///
/// # fn main() -> Result<(), aurea_video::Error> {
/// let mut decoder = Decoder::new(1920 * 1080);
/// # let packets: [&[&[u8]]; 0] = [];
/// for units in packets {
///     if let Some(frame) = decoder.decode(units)? {
///         println!("{}x{}", frame.width(), frame.height());
///     }
/// }
/// # Ok(())
/// # }
/// ```
pub struct Decoder {
    max_pixels: u64,
    sets: Sets,
    references: References,
    map: Map,
    queue: Queue,
    pool: Pool,
    work: Option<Box<Work>>,
    /// What the pictures so far are like.
    sequence: Option<Arc<Sequence>>,
    /// Whether the next key frame builds on nothing before it.
    is_new: bool,
    /// Whether pictures that others build on are missing.
    is_lost: bool,
    /// Whether pictures before the last key frame cannot be decoded.
    skips_early: bool,
    /// Whether the picture that comes in is one of them.
    is_skipped: bool,
}

impl Debug for Decoder {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Decoder").finish_non_exhaustive()
    }
}

impl Decoder {
    /// A decoder that refuses pictures of more than `max_pixels`.
    #[must_use]
    pub fn new(max_pixels: u64) -> Self {
        Self {
            max_pixels,
            sets: Sets::default(),
            references: References::default(),
            map: Map::default(),
            queue: Queue::default(),
            pool: Pool::default(),
            work: None,
            sequence: None,
            is_new: true,
            is_lost: true,
            skips_early: true,
            is_skipped: false,
        }
    }

    /// Decodes one packet: NAL units without start codes, all those of a picture. Parameter sets may
    /// come in a packet of their own. Gives the picture if it is to be shown.
    ///
    /// A stream starts at a key frame. Pictures after it that are shown before it and build on what was
    /// there earlier are left out. After an error the packets up to the next key frame are
    /// [`Error::Damaged`] too.
    pub fn decode(&mut self, units: &[&[u8]]) -> Result<Option<Frame>, Error> {
        let shown = self.read(units);
        if shown.is_err() {
            self.lose();
        }
        shown
    }

    /// Forgets the pictures decoded so far, for a jump to a key frame.
    pub fn reset(&mut self) {
        self.references.clear();
        self.lose();
    }

    fn lose(&mut self) {
        self.work = None;
        self.is_lost = true;
        self.is_skipped = false;
    }

    fn read(&mut self, units: &[&[u8]]) -> Result<Option<Frame>, Error> {
        let mut shown = None;
        for unit in units {
            let Some(of) = Unit::of(unit) else {
                continue;
            };
            match of.kind {
                33 => self.sets.add_sequence(unit)?,
                34 => self.sets.add_settings(unit)?,
                // the stream ends, and another one may follow
                36 | 37 => self.is_new = true,
                _ if of.is_slice() => shown = self.slice(unit, of)?.or(shown),
                _ => {}
            }
        }
        Ok(self.end()?.or(shown))
    }

    /// Reads a slice. Gives the picture before it if it begins another one.
    fn slice(&mut self, unit: &[u8], of: Unit) -> Result<Option<Frame>, Error> {
        let payload = Payload::new(unit, HEAD)?;
        let mut bits = payload.bits();
        let start = Start::read(&mut bits, of)?;
        let mut shown = None;
        if start.is_first {
            shown = self.end()?;
            self.is_skipped = of.is_early() && self.skips_early && !self.is_lost;
        }
        if self.is_skipped {
            return Ok(shown);
        }
        let active = self.sets.active(start.settings)?.clone();
        let (sequence, settings) = (&*active.sequence, &*active.settings);
        let units = active.order.places.len();
        let (place, header) = read(&mut bits, start, of, (sequence, settings, units))?;
        if start.is_first {
            let header = header.as_ref().ok_or(Error::Damaged)?;
            let is_new = self.begin(&active, of)?;
            let order = self.references.order(header, sequence, (of, is_new));
            let used = self.references.take(header, sequence, order);
            let work = Work::new(&active, order, used, header.is_shown);
            self.work = Some(Box::new(work));
        }
        self.add(&active, (place, header), (&payload, bits))?;
        Ok(shown)
    }

    fn add(
        &mut self,
        active: &Active,
        part: (usize, Option<super::slice::Header>),
        (payload, bits): (&Payload, Bits<'_>),
    ) -> Result<(), Error> {
        let work = self.work.as_mut().ok_or(Error::Damaged)?;
        let bytes = payload.from(bits.byte());
        work.slice(active, part, bytes, (&mut self.map, &mut self.queue))
    }

    /// Prepares for a picture. Gives whether nothing before it counts.
    fn begin(&mut self, active: &Active, of: Unit) -> Result<bool, Error> {
        let sequence = &active.sequence;
        if self.is_lost && !of.is_key() {
            return Err(Error::Damaged);
        }
        let is_new =
            of.is_key() && (self.is_new || self.is_lost || of.is_fresh() || of.is_joined());
        if of.is_key() {
            self.skips_early = is_new;
        }
        if is_new {
            self.references.clear();
        }
        (self.is_new, self.is_lost) = (false, false);
        let is_like = |old: &Arc<Sequence>| Arc::ptr_eq(old, sequence) || old.is_like(sequence);
        if !self.sequence.as_ref().is_some_and(is_like) {
            if sequence.least_pixels()? > self.max_pixels {
                return Err(Error::TooLarge);
            }
            self.references.clear();
            self.pool.clear();
            self.map = Map::new(sequence)?;
        }
        self.sequence = Some(Arc::clone(sequence));
        self.map.begin();
        self.queue.clear();
        Ok(is_new)
    }

    /// Paints the picture that was read.
    fn end(&mut self) -> Result<Option<Frame>, Error> {
        let Some(work) = self.work.take() else {
            return Ok(None);
        };
        let (is_shown, sequence) = (work.is_shown, Arc::clone(&work.sequence));
        let kept = work.done((&self.map, &self.queue), &mut self.pool)?;
        self.references.add(Arc::clone(&kept));
        if !is_shown {
            return Ok(None);
        }
        sequence.layout()?.show(&kept.picture).map(Some)
    }
}
