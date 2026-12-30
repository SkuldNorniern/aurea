//! Takes packets apart and keeps what later pictures build on.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt::{Debug, Formatter, Result as FmtResult};

use super::cell::Cell;
use super::picture::Kept;
use super::pool::Pool;
use super::references::References;
use super::sets::Sequence;
use super::slice::{Header, Kind, Unit, settings_of};
use super::store::{Active, Sets};
use super::work::{Start, Work};
use crate::common::nal::{Bits, Payload};
use crate::common::picture::filled;
use crate::{Error, Frame};

/// Decodes an H.264 stream a packet at a time, in the order they are stored.
///
/// Samples of 8 bits stay so, deeper ones give a [deep](Frame::is_deep) frame. Chroma of more samples
/// than 4:2:0 has is averaged, and pictures without chroma are grey.
///
/// ```
/// use aurea_video::h264::Decoder;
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
    cells: Vec<Cell>,
    pool: Pool,
    work: Option<Box<Work>>,
    /// A field that waits for the other one.
    first: Option<Box<First>>,
    /// What the pictures so far are like.
    sequence: Option<Arc<Sequence>>,
    next_id: u32,
    /// Whether pictures that others build on are missing.
    is_lost: bool,
}

struct First {
    header: Header,
    kept: Arc<Kept>,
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
            cells: Vec::new(),
            pool: Pool::default(),
            work: None,
            first: None,
            sequence: None,
            next_id: 1,
            is_lost: false,
        }
    }

    /// Decodes one packet: NAL units without start codes, all those of a picture. Parameter sets may
    /// come in a packet of their own. Gives the picture when it is whole, which one of a single field
    /// is not.
    ///
    /// A stream starts at a key frame. After an error the packets up to the next one are
    /// [`Error::Damaged`] too.
    pub fn decode(&mut self, units: &[&[u8]]) -> Result<Option<Frame>, Error> {
        let shown = self.read(units);
        if shown.is_err() {
            self.work = None;
            self.first = None;
            self.is_lost = true;
        }
        shown
    }

    /// Forgets the pictures decoded so far, for a jump to a key frame.
    pub fn reset(&mut self) {
        self.references.clear();
        self.work = None;
        self.first = None;
        self.is_lost = true;
    }

    fn read(&mut self, units: &[&[u8]]) -> Result<Option<Frame>, Error> {
        let mut shown = None;
        for unit in units {
            let Some(&head) = unit.first() else {
                continue;
            };
            let of = Unit {
                kind: head & 31,
                is_reference: head >> 5 & 3 != 0,
            };
            match of.kind {
                1 | 5 => shown = self.slice(unit, of)?.or(shown),
                // slices in parts
                2..=4 => return Err(Error::Unsupported),
                7 => self.sets.add_sequence(unit)?,
                8 => self.sets.add_settings(unit)?,
                _ => {}
            }
        }
        Ok(self.end()?.or(shown))
    }

    /// Reads a slice. Gives the picture before it if it begins another one.
    fn slice(&mut self, unit: &[u8], of: Unit) -> Result<Option<Frame>, Error> {
        let payload = Payload::new(unit, 1)?;
        let mut bits = payload.bits();
        let active = self.sets.active(settings_of(bits.clone())?)?.clone();
        let header = Header::read(&mut bits, of, &active.sequence, &active.settings)?;
        if header.copy > 0 {
            return Ok(None);
        }
        let is_same = |work: &Work| work.header.is_of_same(&header);
        let shown = if self.work.as_deref().is_some_and(is_same) {
            None
        } else {
            let shown = self.end()?;
            self.work = Some(Box::new(self.begin(&header, &active)?));
            shown
        };
        self.add(header, &active, (&payload, bits))?;
        Ok(shown)
    }

    fn add(
        &mut self,
        header: Header,
        active: &Active,
        rest: (&Payload, Bits<'_>),
    ) -> Result<(), Error> {
        let work = self.work.as_mut().ok_or(Error::Damaged)?;
        let into = (self.cells.as_mut_slice(), self.pool.queue());
        work.slice(header, active, &self.references, rest, into)
    }

    /// Starts a picture.
    fn begin(&mut self, header: &Header, active: &Active) -> Result<Work, Error> {
        let sequence = &active.sequence;
        if self.is_lost && !header.is_key && header.kind != Kind::Intra {
            return Err(Error::Damaged);
        }
        self.is_lost = false;
        let is_like = |old: &Arc<Sequence>| Arc::ptr_eq(old, sequence) || old.is_like(sequence);
        let count = sequence.columns * sequence.rows;
        if !self.sequence.as_ref().is_some_and(is_like) {
            if least_pixels(sequence) > self.max_pixels {
                return Err(Error::TooLarge);
            }
            self.references.clear();
            self.first = None;
            self.pool.clear();
            self.cells = filled(count, Cell::default())?;
        }
        self.sequence = Some(Arc::clone(sequence));
        let first = self.first.take().filter(|first| {
            let is_other = header.part.is_field() && header.part == first.header.part.other();
            is_other && !header.is_key && header.frame_num == first.header.frame_num
        });
        let orders = self.references.begin(header, sequence, first.is_some());
        let id = if let Some(first) = &first {
            first.kept.id
        } else {
            self.next_id = self.next_id % (u32::MAX >> 2) + 1;
            self.next_id
        };
        let motion = match &first {
            Some(first) => {
                let mut motion = self.pool.motion(count)?;
                motion.copy_from_slice(&first.kept.motion);
                motion
            }
            None => self.pool.motion(count)?,
        };
        let start = Start {
            header: header.clone(),
            sequence: Arc::clone(sequence),
            id,
            orders,
            first: first.map(|first| first.kept),
            motion,
        };
        Ok(Work::new(start, &mut self.cells))
    }

    /// Paints the picture that was read.
    fn end(&mut self) -> Result<Option<Frame>, Error> {
        let Some(work) = self.work.take() else {
            return Ok(None);
        };
        let (header, sequence) = (work.header.clone(), Arc::clone(&work.sequence));
        let is_first = header.part.is_field() && !work.is_second();
        let kept = work.done(&self.cells, &mut self.references, &mut self.pool)?;
        if is_first {
            self.first = Some(Box::new(First { header, kept }));
            return Ok(None);
        }
        sequence.layout()?.show(&kept.picture).map(Some)
    }
}

/// The pixels that are shown, or if more are cut off than blocks have, those that must be there.
fn least_pixels(sequence: &Sequence) -> u64 {
    let (width, height) = sequence.size();
    // blocks of fields have twice the rows
    let columns = (16 * sequence.columns as u64).saturating_sub(15);
    let rows = (16 * sequence.rows as u64).saturating_sub(31);
    (u64::from(width) * u64::from(height)).max(columns * rows)
}
