//! The headers of slices.

use alloc::boxed::Box;
use alloc::vec::Vec;

use super::sets::{HEAD, Moments, Sequence, Settings, Smoothing};
use crate::Error;
use crate::common::layout::Chroma;
use crate::common::nal::Bits;

/// What a unit is.
#[derive(Clone, Copy, Debug)]
pub(super) struct Unit {
    pub(super) kind: u8,
    /// Which part of the stream it is of. Players may leave out those above 0.
    pub(super) layer: u8,
}

impl Unit {
    /// `None` for what is not of the first view.
    pub(super) fn of(unit: &[u8]) -> Option<Self> {
        let head = u16::from_be_bytes(*unit.first_chunk::<HEAD>()?);
        let is_first = head >> 3 & 63 == 0;
        is_first.then_some(Self {
            kind: (head >> 9 & 63) as u8,
            layer: (head & 7).saturating_sub(1) as u8,
        })
    }

    pub(super) const fn is_slice(self) -> bool {
        matches!(self.kind, 0..=9 | 16..=21)
    }

    /// Whether a stream can start at it.
    pub(super) const fn is_key(self) -> bool {
        matches!(self.kind, 16..=23)
    }

    /// Whether nothing after it builds on what was before.
    pub(super) const fn is_fresh(self) -> bool {
        matches!(self.kind, 19 | 20)
    }

    /// Whether streams were joined before it.
    pub(super) const fn is_joined(self) -> bool {
        matches!(self.kind, 16..=18)
    }

    /// Whether it is shown before the key frame that it follows, and may build on what was before that.
    pub(super) const fn is_early(self) -> bool {
        matches!(self.kind, 8 | 9)
    }

    /// Whether orders of later pictures build on its own.
    pub(super) const fn has_order(self) -> bool {
        self.layer == 0 && !matches!(self.kind, 6..=9 | 0 | 2 | 4 | 10 | 12 | 14)
    }
}

/// What the blocks of a slice may be predicted from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// Other pictures, up to two.
    Two,
    /// Other pictures, one for each block.
    One,
    /// Their own one.
    Intra,
}

/// A reference that stays long.
#[derive(Clone, Copy, Debug)]
pub(super) struct Long {
    /// The lowest bits of its order.
    pub(super) order: u32,
    pub(super) is_used: bool,
    /// How often the lowest bits started again since, if that is told.
    pub(super) turns: Option<u32>,
}

/// Which pictures may be used by a picture and those after it.
#[derive(Clone, Debug, Default)]
pub(super) struct Needed {
    pub(super) moments: Moments,
    pub(super) long: Vec<Long>,
}

impl Needed {
    /// How many the picture uses.
    fn used(&self) -> usize {
        let moments = self.moments.before.iter().chain(&self.moments.after);
        let long = self.long.iter().map(|long| long.is_used);
        moments
            .map(|step| step.1)
            .chain(long)
            .filter(|&is| is)
            .count()
    }
}

/// A factor and what is added.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Weight {
    pub(super) by: i32,
    pub(super) more: i32,
}

#[derive(Clone, Debug)]
pub(super) struct Weights {
    /// Bits of the factors after the point, for luma and chroma.
    pub(super) shifts: [u32; 2],
    /// For each list, reference and plane.
    pub(super) of: [[[Weight; 3]; 16]; 2],
}

/// The header of a slice.
#[derive(Clone, Debug)]
#[allow(clippy::struct_excessive_bools)]
pub(super) struct Header {
    pub(super) kind: Kind,
    pub(super) is_shown: bool,
    /// The lowest bits of the picture's order.
    pub(super) order: u32,
    pub(super) needed: Needed,
    pub(super) temporal: bool,
    /// Whether samples of luma and chroma have offsets.
    pub(super) offsets: [bool; 2],
    pub(super) counts: [usize; 2],
    /// The numbers of references when their order is changed.
    pub(super) lists: [Option<Vec<u8>>; 2],
    /// Whether differences to vectors of the second list are 0 when there are two.
    pub(super) single_steps: bool,
    pub(super) other_contexts: bool,
    /// The list and the number of the reference whose motion is looked at.
    pub(super) collocated: (usize, usize),
    pub(super) weights: Option<Box<Weights>>,
    pub(super) merges: usize,
    pub(super) quantizer: i32,
    pub(super) chroma_quantizers: [i32; 2],
    pub(super) has_chroma_offsets: bool,
    pub(super) smoothing: Smoothing,
    /// Whether edges to slices before it are smoothed.
    pub(super) across: bool,
}

/// The first part of a header, which parts of slices have too.
#[derive(Clone, Copy, Debug)]
pub(super) struct Start {
    pub(super) is_first: bool,
    pub(super) settings: u32,
}

impl Start {
    pub(super) fn read(bits: &mut Bits<'_>, unit: Unit) -> Result<Self, Error> {
        let is_first = bits.flag();
        if unit.is_key() {
            bits.skip(1);
        }
        let settings = bits.up_to(63)?;
        Ok(Self { is_first, settings })
    }
}

/// Where a part of a slice starts, in tree units as they are in the picture, and its header if it has
/// one of its own.
pub(super) fn read(
    bits: &mut Bits<'_>,
    start: Start,
    unit: Unit,
    (sequence, settings, units): (&Sequence, &Settings, usize),
) -> Result<(usize, Option<Header>), Error> {
    let mut place = 0;
    let mut is_part = false;
    if !start.is_first {
        is_part = settings.has_dependents && bits.flag();
        place = number(bits, units) as usize;
        if place >= units {
            return Err(Error::Damaged);
        }
    }
    let header = if is_part {
        None
    } else {
        Some(Header::read(bits, unit, sequence, settings)?)
    };
    if settings.tiles.is_some() || settings.synced {
        // they can be found without where they start
        let count = bits.up_to(units as u32)?;
        if count > 0 {
            let len = bits.up_to(31)? + 1;
            for _ in 0..count {
                bits.skip(len);
            }
        }
    }
    if settings.has_extension {
        let len = bits.up_to(256)?;
        bits.skip(8 * len);
    }
    bits.skip(1);
    bits.align();
    Ok((place, header))
}

/// A number below `count`.
fn number(bits: &mut Bits<'_>, count: usize) -> u32 {
    let len = count.next_power_of_two().trailing_zeros();
    if len == 0 { 0 } else { bits.bits(len) }
}

impl Header {
    fn read(
        bits: &mut Bits<'_>,
        unit: Unit,
        sequence: &Sequence,
        settings: &Settings,
    ) -> Result<Self, Error> {
        bits.skip(settings.extra_bits);
        let kind = match bits.up_to(2)? {
            0 => Kind::Two,
            1 => Kind::One,
            _ => Kind::Intra,
        };
        let is_shown = !settings.tells_output || bits.flag();
        let has_chroma = sequence.chroma != Chroma::None;
        let mut header = Self {
            kind,
            is_shown,
            order: 0,
            needed: Needed::default(),
            temporal: false,
            offsets: [false; 2],
            counts: [0; 2],
            lists: [None, None],
            single_steps: false,
            other_contexts: false,
            collocated: (0, 0),
            weights: None,
            merges: 0,
            quantizer: 0,
            chroma_quantizers: [0; 2],
            has_chroma_offsets: false,
            smoothing: settings.smoothing,
            across: settings.smooths_slices,
        };
        if !unit.is_fresh() {
            header.order = bits.bits(sequence.order_bits);
            header.needed = needed(bits, sequence)?;
            header.temporal = sequence.temporal && bits.flag();
        }
        if sequence.offsets {
            let luma = bits.flag();
            header.offsets = [luma, has_chroma && bits.flag()];
        }
        if kind != Kind::Intra {
            header.read_references(bits, sequence, settings)?;
        }
        header.quantizer = settings.quantizer + bits.signed().clamp(-128, 128);
        let least = -6 * (i32::from(sequence.depth) - 8);
        if !(least..=51).contains(&header.quantizer) {
            return Err(Error::Damaged);
        }
        if settings.tells_chroma_quantizers {
            header.chroma_quantizers = [bits.within(12)?, bits.within(12)?];
        }
        for (own, common) in (header.chroma_quantizers.iter_mut()).zip(settings.chroma_quantizers) {
            *own += common;
        }
        header.has_chroma_offsets = settings.chroma_offsets.is_some() && bits.flag();
        if settings.tells_smoothing && bits.flag() {
            header.smoothing = Smoothing::read(bits)?;
        }
        let is_changed = header.offsets != [false; 2] || !header.smoothing.is_off;
        if settings.smooths_slices && is_changed {
            header.across = bits.flag();
        }
        bits.check()?;
        Ok(header)
    }

    fn read_references(
        &mut self,
        bits: &mut Bits<'_>,
        sequence: &Sequence,
        settings: &Settings,
    ) -> Result<(), Error> {
        let used = self.needed.used();
        if used == 0 {
            return Err(Error::Damaged);
        }
        let lists = if self.kind == Kind::Two { 2 } else { 1 };
        let own = bits.flag();
        for (count, common) in self.counts[..lists].iter_mut().zip(settings.references) {
            *count = (if own { bits.up_to(14)? + 1 } else { common }) as usize;
        }
        if settings.orders_lists && used > 1 {
            for (list, count) in self.lists[..lists].iter_mut().zip(self.counts) {
                if bits.flag() {
                    *list = Some((0..count).map(|_| number(bits, used) as u8).collect());
                }
            }
        }
        self.single_steps = self.kind == Kind::Two && bits.flag();
        self.other_contexts = settings.tells_contexts && bits.flag();
        if self.temporal {
            let list = usize::from(self.kind == Kind::Two && !bits.flag());
            let last = self.counts[list] as u32 - 1;
            let number = if last > 0 { bits.up_to(last)? } else { 0 };
            self.collocated = (list, number as usize);
        }
        if settings.weighted[lists - 1] {
            self.weights = Some(Weights::read(bits, sequence, &self.counts[..lists])?);
        }
        self.merges = 5 - bits.up_to(4)? as usize;
        Ok(())
    }
}

fn needed(bits: &mut Bits<'_>, sequence: &Sequence) -> Result<Needed, Error> {
    let moments = if bits.flag() {
        let at = number(bits, sequence.moments.len()) as usize;
        sequence.moments.get(at).ok_or(Error::Damaged)?.clone()
    } else {
        Moments::read(bits, &sequence.moments, true)?
    };
    let mut long = Vec::new();
    if let Some(common) = &sequence.long {
        let count = if common.is_empty() {
            0
        } else {
            bits.up_to(common.len() as u32)?
        };
        let own = bits.up_to(16)?;
        let mut turns = 0;
        for at in 0..count + own {
            let (order, is_used) = if at < count {
                let number = number(bits, common.len()) as usize;
                *common.get(number).ok_or(Error::Damaged)?
            } else {
                (bits.bits(sequence.order_bits), bits.flag())
            };
            if at == count {
                turns = 0;
            }
            let is_told = bits.flag();
            if is_told {
                turns += bits.up_to(1 << 28)?;
            }
            long.push(Long {
                order,
                is_used,
                turns: is_told.then_some(turns),
            });
        }
        if long.len() > 32 {
            return Err(Error::Damaged);
        }
    }
    Ok(Needed { moments, long })
}

impl Weights {
    fn read(
        bits: &mut Bits<'_>,
        sequence: &Sequence,
        counts: &[usize],
    ) -> Result<Box<Self>, Error> {
        let has_chroma = sequence.chroma != Chroma::None;
        let luma = bits.up_to(7)? as i32;
        let chroma = luma + if has_chroma { bits.within(7)? } else { 0 };
        if !(0..=7).contains(&chroma) {
            return Err(Error::Damaged);
        }
        let usual = |shift: i32| Weight {
            by: 1 << shift,
            more: 0,
        };
        let usual = [usual(luma), usual(chroma), usual(chroma)];
        let mut weights = Box::new(Self {
            shifts: [luma as u32, chroma as u32],
            of: [[usual; 16]; 2],
        });
        // offsets are of 8 bits, or of as many as samples have
        let scale = |depth: u8| {
            if sequence.extras.fine_offsets {
                0
            } else {
                depth - 8
            }
        };
        let half = |depth: u8| 1 << (depth - 1 - scale(depth));
        for (of, &count) in weights.of.iter_mut().zip(counts) {
            let mut flags = |is_there: bool| {
                (0..count).fold(0_u32, |flags, at| {
                    flags | u32::from(is_there && bits.flag()) << at
                })
            };
            let (with_luma, with_chroma) = (flags(true), flags(has_chroma));
            for (at, of) in of[..count].iter_mut().enumerate() {
                if with_luma >> at & 1 == 1 {
                    of[0].by += bits.within(128)?;
                    let more = bits.within(half(sequence.depth))?;
                    of[0].more = more << scale(sequence.depth);
                }
                if with_chroma >> at & 1 == 1 {
                    for of in &mut of[1..] {
                        let half = half(sequence.chroma_depth);
                        of.by += bits.within(128)?;
                        let more = half + bits.within(4 * half)? - ((half * of.by) >> chroma);
                        of.more = more.clamp(-half, half - 1) << scale(sequence.chroma_depth);
                    }
                }
            }
        }
        Ok(weights)
    }
}
