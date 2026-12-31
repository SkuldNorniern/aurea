//! What the pictures of a stream have in common.

use alloc::boxed::Box;
use alloc::vec::Vec;

use super::moments::Moments;
use super::scales::Lists;
use super::shown;
use crate::Error;
use crate::common::layout::{Chroma, Layout};
use crate::common::nal::{Bits, Codes};

/// Blocks whose samples are stored as they are.
#[derive(Clone, Copy, Debug)]
pub(in crate::h265) struct Raw {
    pub(in crate::h265) depth: u8,
    pub(in crate::h265) chroma_depth: u8,
    /// Their least and most sides, as powers of two.
    pub(in crate::h265) sizes: (u8, u8),
    /// Whether they are not smoothed.
    pub(in crate::h265) is_kept: bool,
}

/// What the profiles after the first ones add.
#[derive(Clone, Copy, Debug, Default)]
#[allow(clippy::struct_excessive_bools)]
pub(in crate::h265) struct Extras {
    /// Small residuals without a transform are turned around.
    pub(in crate::h265) turns: bool,
    /// They have contexts of their own.
    pub(in crate::h265) own_contexts: bool,
    /// Residuals build on those beside them as intra modes tell.
    pub(in crate::h265) implicit_steps: bool,
    /// The stream tells whether they do.
    pub(in crate::h265) explicit_steps: bool,
    /// Samples beside intra blocks are used as they are.
    pub(in crate::h265) plain_edges: bool,
    pub(in crate::h265) fine_offsets: bool,
    /// How levels are stored follows those before.
    pub(in crate::h265) adapts: bool,
    pub(in crate::h265) aligned: bool,
}

/// A sequence parameter set. Sizes of blocks are powers of two.
#[derive(Clone, Debug)]
#[allow(clippy::struct_excessive_bools)]
pub(in crate::h265) struct Sequence {
    pub(in crate::h265) chroma: Chroma,
    pub(in crate::h265) depth: u8,
    pub(in crate::h265) chroma_depth: u8,
    pub(in crate::h265) width: usize,
    pub(in crate::h265) height: usize,
    /// The samples that are not shown at the left, right, top and bottom.
    crop: [u32; 4],
    pub(in crate::h265) order_bits: u32,
    /// The least and most sides of coding units.
    pub(in crate::h265) units: (u8, u8),
    pub(in crate::h265) transforms: (u8, u8),
    /// How often transforms are split, in inter units and in intra ones.
    pub(in crate::h265) splits: [u8; 2],
    pub(in crate::h265) lists: Option<Box<Lists>>,
    pub(in crate::h265) uneven: bool,
    pub(in crate::h265) offsets: bool,
    pub(in crate::h265) raw: Option<Raw>,
    pub(in crate::h265) moments: Vec<Moments>,
    /// The lowest bits of the orders of references that stay long, and whether the picture uses them.
    pub(in crate::h265) long: Option<Vec<(u32, bool)>>,
    pub(in crate::h265) temporal: bool,
    pub(in crate::h265) strong: bool,
    pub(in crate::h265) extras: Extras,
    colors: Codes,
    /// Whether the profile is one after the first ones.
    pub(in crate::h265) is_extended: bool,
}

/// The most samples a side has.
const MOST: u32 = 1 << 16;

impl Sequence {
    /// The number of a set, and the set.
    pub(in crate::h265) fn read(mut bits: Bits<'_>) -> Result<(u32, Self), Error> {
        let bits = &mut bits;
        bits.skip(4);
        let layers = bits.bits(3);
        bits.skip(1);
        let is_extended = profile(bits, layers);
        let id = bits.up_to(15)?;
        let chroma = Chroma::of(bits.up_to(3)?);
        if chroma == Chroma::Whole && bits.flag() {
            // three pictures of their own
            return Err(Error::Unsupported);
        }
        let (width, height) = (bits.up_to(MOST)?, bits.up_to(MOST)?);
        let crop = crop(bits, chroma)?;
        let [depth, chroma_depth] = [bits.up_to(8)?, bits.up_to(8)?].map(|more| 8 + more as u8);
        if depth.max(chroma_depth) > 12 {
            return Err(Error::Unsupported);
        }
        let order_bits = 4 + bits.up_to(12)?;
        let told = if bits.flag() { layers + 1 } else { 1 };
        for _ in 0..told {
            let _ = (bits.long(), bits.long(), bits.long());
        }
        let units = sizes(bits, 3, 6)?;
        let transforms = sizes(bits, 2, 5)?;
        let splits = [bits.up_to(4)? as u8, bits.up_to(4)? as u8];
        let fits = |side: u32| side > 0 && side.is_multiple_of(1 << units.0);
        if transforms.0 >= units.0
            || transforms.1 > units.1
            || units.1 < 4
            || !fits(width)
            || !fits(height)
        {
            return Err(Error::Damaged);
        }
        let mut set = Self {
            chroma,
            depth,
            chroma_depth,
            width: width as usize,
            height: height as usize,
            crop,
            order_bits,
            units,
            transforms,
            splits,
            lists: if bits.flag() {
                let own = bits.flag();
                Some(if own {
                    Lists::read(bits)?
                } else {
                    Lists::usual()
                })
            } else {
                None
            },
            uneven: bits.flag(),
            offsets: bits.flag(),
            raw: None,
            moments: Vec::new(),
            long: None,
            temporal: false,
            strong: false,
            extras: Extras::default(),
            colors: Codes::default(),
            is_extended,
        };
        if bits.flag() {
            set.raw = Some(set.read_raw(bits)?);
        }
        set.read_references(bits)?;
        set.temporal = bits.flag();
        set.strong = bits.flag();
        bits.check()?;
        if bits.flag() {
            set.colors = shown::read(bits, layers);
        }
        // earlier profiles leave what follows to be skipped
        if bits.flag() && is_extended {
            set.read_extras(bits)?;
        }
        if set.layout()?.size.0 == 0 || set.layout()?.size.1 == 0 {
            return Err(Error::Damaged);
        }
        Ok((id, set))
    }

    fn read_raw(&self, bits: &mut Bits<'_>) -> Result<Raw, Error> {
        let [depth, chroma_depth] = [bits.bits(4), bits.bits(4)].map(|less| less as u8 + 1);
        let raw = Raw {
            depth,
            chroma_depth,
            sizes: sizes(bits, 3, 5)?,
            is_kept: bits.flag(),
        };
        if raw.depth > self.depth || raw.chroma_depth > self.chroma_depth {
            return Err(Error::Damaged);
        }
        Ok(raw)
    }

    fn read_references(&mut self, bits: &mut Bits<'_>) -> Result<(), Error> {
        let count = bits.up_to(64)?;
        for _ in 0..count {
            let moments = Moments::read(bits, &self.moments, false)?;
            self.moments.push(moments);
        }
        if bits.flag() {
            let count = bits.up_to(32)?;
            let order_bits = self.order_bits;
            let long = (0..count).map(|_| (bits.bits(order_bits), bits.flag()));
            self.long = Some(long.collect());
        }
        Ok(())
    }

    fn read_extras(&mut self, bits: &mut Bits<'_>) -> Result<(), Error> {
        let has_range = bits.flag();
        bits.skip(2);
        let has_screen = bits.flag();
        bits.skip(4);
        if has_screen {
            return Err(Error::Unsupported);
        }
        if has_range {
            let extras = &mut self.extras;
            extras.turns = bits.flag();
            extras.own_contexts = bits.flag();
            extras.implicit_steps = bits.flag();
            extras.explicit_steps = bits.flag();
            let is_precise = bits.flag();
            extras.plain_edges = bits.flag();
            extras.fine_offsets = bits.flag();
            extras.adapts = bits.flag();
            extras.aligned = bits.flag();
            if is_precise {
                return Err(Error::Unsupported);
            }
        }
        bits.check()
    }

    /// What of its pictures is shown.
    pub(in crate::h265) fn layout(&self) -> Result<Layout, Error> {
        let [left, right, top, bottom] = self.crop;
        let shown = |side: usize, less: u32| (side as u32).saturating_sub(less);
        let size = (
            shown(self.width, left.saturating_add(right)),
            shown(self.height, top.saturating_add(bottom)),
        );
        Ok(Layout {
            chroma: self.chroma,
            depth: self.depth,
            chroma_depth: self.chroma_depth,
            size,
            corner: (left as usize, top as usize),
            colors: self.colors.colors(size.1)?,
        })
    }

    /// The pixels that are shown, or if more are cut off than units have, those that must be there.
    pub(in crate::h265) fn least_pixels(&self) -> Result<u64, Error> {
        let (width, height) = self.layout()?.size;
        let least = |side: usize| (side as u64 + 1).saturating_sub(1 << self.units.0);
        let coded = least(self.width) * least(self.height);
        Ok((u64::from(width) * u64::from(height)).max(coded))
    }

    /// Whether pictures of both fit in the same memory and follow each other.
    pub(in crate::h265) fn is_like(&self, other: &Self) -> bool {
        let of = |set: &Self| {
            let depths = (set.depth, set.chroma_depth);
            (set.width, set.height, set.chroma, depths, set.units)
        };
        of(self) == of(other)
    }

    pub(in crate::h265) fn depth(&self, plane: usize) -> u8 {
        if plane == 0 {
            self.depth
        } else {
            self.chroma_depth
        }
    }

    /// How many times fewer samples a plane has across and down, as powers of two.
    pub(in crate::h265) fn shifts(&self, plane: usize) -> (u8, u8) {
        if plane == 0 {
            (0, 0)
        } else {
            self.chroma.shifts()
        }
    }

    pub(in crate::h265) fn planes(&self) -> usize {
        if self.chroma == Chroma::None { 1 } else { 3 }
    }
}

/// Who can decode the stream. Gives whether that takes a profile after the first ones.
fn profile(bits: &mut Bits<'_>, layers: u32) -> bool {
    bits.skip(3);
    let number = bits.bits(5);
    bits.skip(88);
    let mut told = [(false, false); 7];
    if layers > 0 {
        for (at, told) in told.iter_mut().enumerate() {
            let flags = (bits.flag(), bits.flag());
            if at < layers as usize {
                *told = flags;
            }
        }
        bits.skip(2);
    }
    for (has_profile, has_level) in told {
        bits.skip(if has_profile { 88 } else { 0 } + if has_level { 8 } else { 0 });
    }
    number > 3
}

fn crop(bits: &mut Bits<'_>, chroma: Chroma) -> Result<[u32; 4], Error> {
    let mut crop = [0; 4];
    if bits.flag() {
        let (across, down) = match chroma {
            Chroma::None => (0, 0),
            chroma => chroma.shifts(),
        };
        for (at, crop) in crop.iter_mut().enumerate() {
            *crop = bits.up_to(MOST)? << if at < 2 { across } else { down };
        }
    }
    Ok(crop)
}

/// The least and the most side.
fn sizes(bits: &mut Bits<'_>, least: u8, most: u8) -> Result<(u8, u8), Error> {
    let first = least + bits.up_to((most - least).into())? as u8;
    let last = first + bits.up_to((most - first).into())? as u8;
    Ok((first, last))
}
