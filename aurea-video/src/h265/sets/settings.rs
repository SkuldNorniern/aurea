//! What some pictures of a stream have in common.

use alloc::boxed::Box;
use alloc::vec::Vec;

use super::scales::Lists;
use crate::Error;
use crate::common::nal::Bits;

/// Where tiles are, in columns and rows of tree units.
#[derive(Clone, Debug)]
pub(in crate::h265) enum Tiles {
    /// So many of the same size.
    Even(usize, usize),
    /// The sizes of all but the last.
    Sized(Vec<usize>, Vec<usize>),
}

/// How edges are smoothed.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::h265) struct Smoothing {
    pub(in crate::h265) is_off: bool,
    /// Added to the quantizer for how different samples may be, and for how much they are changed.
    pub(in crate::h265) offsets: [i8; 2],
}

impl Smoothing {
    pub(in crate::h265) fn read(bits: &mut Bits<'_>) -> Result<Self, Error> {
        let is_off = bits.flag();
        let mut offsets = [0; 2];
        if !is_off {
            for offset in &mut offsets {
                *offset = 2 * bits.within(6)? as i8;
            }
        }
        Ok(Self { is_off, offsets })
    }
}

/// A picture parameter set.
#[derive(Clone, Debug)]
#[allow(clippy::struct_excessive_bools)]
pub(in crate::h265) struct Settings {
    pub(in crate::h265) has_dependents: bool,
    pub(in crate::h265) tells_output: bool,
    pub(in crate::h265) extra_bits: u32,
    pub(in crate::h265) hides_signs: bool,
    pub(in crate::h265) tells_contexts: bool,
    pub(in crate::h265) references: [u32; 2],
    pub(in crate::h265) quantizer: i32,
    /// Whether intra blocks look at no others.
    pub(in crate::h265) intra_alone: bool,
    /// Up to which size blocks may have no transform, as a power of two.
    pub(in crate::h265) skips: Option<u8>,
    /// How often tree units are split for quantizers of their own.
    pub(in crate::h265) quantizers: Option<u8>,
    pub(in crate::h265) chroma_quantizers: [i32; 2],
    pub(in crate::h265) tells_chroma_quantizers: bool,
    /// Whether predictions are weighed, those of one reference and of two.
    pub(in crate::h265) weighted: [bool; 2],
    pub(in crate::h265) has_lossless: bool,
    pub(in crate::h265) tiles: Option<Tiles>,
    /// Whether contexts of each row start as those above.
    pub(in crate::h265) synced: bool,
    pub(in crate::h265) smooths_tiles: bool,
    pub(in crate::h265) smooths_slices: bool,
    pub(in crate::h265) tells_smoothing: bool,
    pub(in crate::h265) smoothing: Smoothing,
    pub(in crate::h265) lists: Option<Box<Lists>>,
    pub(in crate::h265) orders_lists: bool,
    /// Blocks of this size are merged without looking at each other, as a power of two.
    pub(in crate::h265) merges: u8,
    pub(in crate::h265) has_extension: bool,
    /// Whether residuals of chroma build on luma.
    pub(in crate::h265) crosses: bool,
    /// How often tree units are split for chroma quantizers, and what is added to them.
    pub(in crate::h265) chroma_offsets: Option<(u8, Vec<[i32; 2]>)>,
    /// How much offsets of samples are scaled, for luma and chroma.
    pub(in crate::h265) offset_shifts: [u8; 2],
}

impl Settings {
    /// The numbers of a set and of its sequence.
    pub(in crate::h265) fn ids(bits: &mut Bits<'_>) -> Result<(u32, u32), Error> {
        Ok((bits.up_to(63)?, bits.up_to(15)?))
    }

    pub(in crate::h265) fn read(mut bits: Bits<'_>, is_extended: bool) -> Result<Self, Error> {
        let bits = &mut bits;
        Self::ids(bits)?;
        let has_dependents = bits.flag();
        let tells_output = bits.flag();
        let extra_bits = bits.bits(3);
        let hides_signs = bits.flag();
        let tells_contexts = bits.flag();
        let references = [bits.up_to(14)? + 1, bits.up_to(14)? + 1];
        let quantizer = 26 + bits.within(26 + 6 * 4)?;
        let intra_alone = bits.flag();
        let skips = bits.flag().then_some(2);
        let quantizers = if bits.flag() {
            Some(bits.up_to(3)? as u8)
        } else {
            None
        };
        let chroma_quantizers = [bits.within(12)?, bits.within(12)?];
        let tells_chroma_quantizers = bits.flag();
        let weighted = [bits.flag(), bits.flag()];
        let has_lossless = bits.flag();
        let has_tiles = bits.flag();
        let synced = bits.flag();
        let tiles = if has_tiles { Some(tiles(bits)?) } else { None };
        let smooths_tiles = !has_tiles || bits.flag();
        let smooths_slices = bits.flag();
        let mut set = Self {
            has_dependents,
            tells_output,
            extra_bits,
            hides_signs,
            tells_contexts,
            references,
            quantizer,
            intra_alone,
            skips,
            quantizers,
            chroma_quantizers,
            tells_chroma_quantizers,
            weighted,
            has_lossless,
            tiles,
            synced,
            smooths_tiles,
            smooths_slices,
            tells_smoothing: false,
            smoothing: Smoothing::default(),
            lists: None,
            orders_lists: false,
            merges: 2,
            has_extension: false,
            crosses: false,
            chroma_offsets: None,
            offset_shifts: [0; 2],
        };
        if bits.flag() {
            set.tells_smoothing = bits.flag();
            set.smoothing = Smoothing::read(bits)?;
        }
        if bits.flag() {
            set.lists = Some(Lists::read(bits)?);
        }
        set.orders_lists = bits.flag();
        set.merges = 2 + bits.up_to(4)? as u8;
        set.has_extension = bits.flag();
        bits.check()?;
        // earlier profiles leave what follows to be skipped
        if bits.flag() && is_extended {
            set.read_extras(bits)?;
        }
        Ok(set)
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
            if let Some(most) = &mut self.skips {
                // some streams tell more than there is
                *most += bits.up_to(29)? as u8;
            }
            self.crosses = bits.flag();
            if bits.flag() {
                let splits = bits.up_to(3)? as u8;
                let count = bits.up_to(5)? + 1;
                let offsets = (0..count).map(|_| Ok([bits.within(12)?, bits.within(12)?]));
                let offsets = offsets.collect::<Result<_, Error>>()?;
                self.chroma_offsets = Some((splits, offsets));
            }
            self.offset_shifts = [bits.up_to(2)? as u8, bits.up_to(2)? as u8];
        }
        bits.check()
    }
}

fn tiles(bits: &mut Bits<'_>) -> Result<Tiles, Error> {
    /// More than any level allows.
    const MOST: u32 = 63;
    let (columns, rows) = (bits.up_to(MOST)?, bits.up_to(MOST)?);
    if bits.flag() {
        return Ok(Tiles::Even(columns as usize + 1, rows as usize + 1));
    }
    let mut sizes = |count: u32| -> Result<Vec<usize>, Error> {
        let sizes = (0..count).map(|_| Ok(bits.up_to(1 << 13)? as usize + 1));
        sizes.collect()
    };
    Ok(Tiles::Sized(sizes(columns)?, sizes(rows)?))
}
