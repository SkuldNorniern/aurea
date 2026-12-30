//! What a stream is like: its parameter sets.

use alloc::boxed::Box;
use alloc::vec::Vec;

use super::tables::scans;
use crate::common::nal::Bits;
use crate::{Error, YuvColors, YuvMatrix, YuvTransfer};

/// How chroma is stored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Chroma {
    None,
    #[default]
    Quarter,
    Half,
    Whole,
}

impl Chroma {
    /// How many times fewer samples it has across and down, as powers of two.
    pub(super) const fn shifts(self) -> (u8, u8) {
        match self {
            Self::None | Self::Quarter => (1, 1),
            Self::Half => (1, 0),
            Self::Whole => (0, 0),
        }
    }

    /// Whether it has a part of its own in macroblocks, and is not like luma.
    pub(super) const fn is_apart(self) -> bool {
        matches!(self, Self::Quarter | Self::Half)
    }
}

/// How the order of pictures is told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Order {
    /// The lowest bits of it.
    Bits(u32),
    /// What is not as expected.
    Cycle {
        is_as_expected: bool,
        other: i32,
        bottom: i32,
        frames: Vec<i32>,
    },
    /// They are shown as they are stored.
    Stored,
}

/// Lists of scales that a set has: none, or those of other lists, or its own.
type Lists = [List; 12];

#[derive(Clone, Copy, Debug, Default)]
enum List {
    #[default]
    Missing,
    /// That of the specification.
    Usual,
    Own([u8; 64]),
}

/// A sequence parameter set.
#[derive(Clone, Debug)]
pub(super) struct Sequence {
    pub(super) chroma: Chroma,
    pub(super) depth: u8,
    pub(super) chroma_depth: u8,
    /// Whether the lowest quantizer keeps samples as they are.
    pub(super) lossless: bool,
    lists: Option<Box<Lists>>,
    pub(super) frame_num_bits: u32,
    pub(super) order: Order,
    pub(super) references: u32,
    pub(super) may_have_gaps: bool,
    /// In macroblocks.
    pub(super) columns: usize,
    /// Of a frame.
    pub(super) rows: usize,
    pub(super) only_frames: bool,
    /// Whether macroblocks may be fields in a frame.
    pub(super) mixed: bool,
    pub(super) direct_of_corners: bool,
    /// The samples that are not shown at the left, right, top and bottom.
    pub(super) crop: [u32; 4],
    colors: Option<(bool, [u8; 3])>,
}

const HAVE_CHROMA: [u32; 13] = [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135];

impl Sequence {
    /// The number of a set, and the set.
    pub(super) fn read(mut bits: Bits<'_>) -> Result<(u32, Self), Error> {
        let bits = &mut bits;
        let profile = bits.bits(8);
        bits.skip(16);
        let id = bits.up_to(31)?;
        let mut set = Self {
            chroma: Chroma::Quarter,
            depth: 8,
            chroma_depth: 8,
            lossless: false,
            lists: None,
            frame_num_bits: 4,
            order: Order::Stored,
            references: 0,
            may_have_gaps: false,
            columns: 0,
            rows: 0,
            only_frames: true,
            mixed: false,
            direct_of_corners: false,
            crop: [0; 4],
            colors: None,
        };
        if HAVE_CHROMA.contains(&profile) {
            set.read_samples(bits)?;
        }
        set.frame_num_bits = 4 + bits.up_to(12)?;
        set.order = order(bits)?;
        set.references = bits.up_to(16)?;
        set.may_have_gaps = bits.flag();
        set.read_size(bits)?;
        bits.check()?;
        if bits.flag() {
            set.colors = colors(bits);
        }
        Ok((id, set))
    }

    fn read_samples(&mut self, bits: &mut Bits<'_>) -> Result<(), Error> {
        self.chroma = match bits.up_to(3)? {
            0 => Chroma::None,
            1 => Chroma::Quarter,
            2 => Chroma::Half,
            _ => Chroma::Whole,
        };
        if self.chroma == Chroma::Whole && bits.flag() {
            // three pictures of their own
            return Err(Error::Unsupported);
        }
        let mut depth = || Ok(8 + bits.up_to(6)?.to_le_bytes()[0]);
        self.depth = depth()?;
        self.chroma_depth = depth()?;
        self.lossless = bits.flag();
        if bits.flag() {
            let count = if self.chroma == Chroma::Whole { 12 } else { 8 };
            self.lists = Some(lists(bits, count)?);
        }
        Ok(())
    }

    fn read_size(&mut self, bits: &mut Bits<'_>) -> Result<(), Error> {
        /// More than any level allows.
        const MOST: u32 = 1 << 12;
        self.columns = bits.up_to(MOST)? as usize + 1;
        let units = bits.up_to(MOST)? as usize + 1;
        self.only_frames = bits.flag();
        self.rows = if self.only_frames { units } else { 2 * units };
        self.mixed = !self.only_frames && bits.flag();
        self.direct_of_corners = bits.flag();
        if bits.flag() {
            let (across, down) = match self.chroma {
                Chroma::None => (0, 0),
                chroma => chroma.shifts(),
            };
            let down = down + u8::from(!self.only_frames);
            for (at, crop) in self.crop.iter_mut().enumerate() {
                *crop = bits.up_to(MOST << 4)? << if at < 2 { across } else { down };
            }
        }
        let (width, height) = self.size();
        if width == 0 || height == 0 {
            return Err(Error::Damaged);
        }
        Ok(())
    }

    /// The samples that are shown, across and down.
    pub(super) fn size(&self) -> (u32, u32) {
        let [left, right, top, bottom] = self.crop;
        let shown = |blocks: usize, less: u32| (16 * blocks as u32).saturating_sub(less);
        (
            shown(self.columns, left + right),
            shown(self.rows, top + bottom),
        )
    }

    pub(super) fn colors(&self) -> Result<YuvColors, Error> {
        let (full_range, [_, transfer, matrix]) = self.colors.unwrap_or((false, [2; 3]));
        let matrix = match matrix {
            // red, green and blue
            0 => return Err(Error::Unsupported),
            1 => YuvMatrix::Bt709,
            4..=6 => YuvMatrix::Bt601,
            9 | 10 => YuvMatrix::Bt2020,
            _ => YuvMatrix::of_height(self.size().1),
        };
        let colors = YuvColors::new(matrix, full_range);
        Ok(colors.transfer(YuvTransfer::from_code(transfer)))
    }

    /// Whether pictures of both fit in the same memory and follow each other.
    pub(super) fn is_like(&self, other: &Self) -> bool {
        let of = |set: &Self| {
            let depths = (set.depth, set.chroma_depth);
            (set.columns, set.rows, set.chroma, depths, set.references)
        };
        of(self) == of(other)
    }
}

fn order(bits: &mut Bits<'_>) -> Result<Order, Error> {
    Ok(match bits.up_to(2)? {
        0 => Order::Bits(4 + bits.up_to(12)?),
        1 => {
            let is_as_expected = bits.flag();
            let (other, bottom) = (bits.signed(), bits.signed());
            let frames = bits.up_to(255)?;
            Order::Cycle {
                is_as_expected,
                other,
                bottom,
                frames: (0..frames).map(|_| bits.signed()).collect(),
            }
        }
        _ => Order::Stored,
    })
}

/// Whether samples have the full range, and the codes of their colours.
fn colors(bits: &mut Bits<'_>) -> Option<(bool, [u8; 3])> {
    /// A shape of pixels that follows.
    const OWN_SHAPE: u32 = 255;
    if bits.flag() && bits.bits(8) == OWN_SHAPE {
        bits.skip(32);
    }
    if bits.flag() {
        bits.skip(1);
    }
    if !bits.flag() {
        return None;
    }
    bits.skip(3);
    let full_range = bits.flag();
    let codes = if bits.flag() {
        [(); 3].map(|()| bits.bits(8).to_le_bytes()[0])
    } else {
        [2; 3]
    };
    bits.check().ok()?;
    Some((full_range, codes))
}

fn lists(bits: &mut Bits<'_>, count: usize) -> Result<Box<Lists>, Error> {
    let mut lists = Box::new([List::Missing; 12]);
    for (at, list) in lists.iter_mut().enumerate().take(count) {
        if bits.flag() {
            *list = scales(bits, if at < 6 { 16 } else { 64 });
        }
    }
    bits.check()?;
    Ok(lists)
}

fn scales(bits: &mut Bits<'_>, count: usize) -> List {
    let mut list = [8; 64];
    let (mut last, mut next) = (8_i32, 8);
    for (at, scale) in list.iter_mut().enumerate().take(count) {
        if next != 0 {
            next = last.wrapping_add(bits.signed()) & 0xFF;
            if at == 0 && next == 0 {
                return List::Usual;
            }
        }
        if next != 0 {
            last = next;
        }
        *scale = last as u8;
    }
    List::Own(list)
}

/// A picture parameter set.
#[derive(Clone, Debug)]
pub(super) struct Settings {
    pub(super) arithmetic: bool,
    pub(super) tells_order: bool,
    pub(super) references: [u32; 2],
    pub(super) weighted: bool,
    /// How pictures of two references are: 1 as slices tell, 2 by how far they are.
    pub(super) weighted_pairs: u8,
    pub(super) quantizer: i32,
    /// How far those of chroma are from the one of luma.
    pub(super) chroma_quantizers: [i32; 2],
    pub(super) tells_smoothing: bool,
    /// Whether intra macroblocks look at no others.
    pub(super) intra_alone: bool,
    pub(super) has_copies: bool,
    pub(super) large_transforms: bool,
    lists: Option<Box<Lists>>,
}

impl Settings {
    /// Reads the numbers of a set and of its sequence, which must be known to read the rest.
    pub(super) fn ids(bits: &mut Bits<'_>) -> Result<(u32, u32), Error> {
        Ok((bits.up_to(255)?, bits.up_to(31)?))
    }

    pub(super) fn read(mut bits: Bits<'_>, of: &Sequence) -> Result<Self, Error> {
        let bits = &mut bits;
        Self::ids(bits)?;
        let arithmetic = bits.flag();
        let tells_order = bits.flag();
        if bits.long() > 0 {
            // macroblocks in groups
            return Err(Error::Unsupported);
        }
        let references = [bits.up_to(31)? + 1, bits.up_to(31)? + 1];
        let weighted = bits.flag();
        let weighted_pairs = bits.bits(2) as u8;
        let quantizer = 26 + bits.within(26 + 6 * 6)?;
        bits.within(26)?;
        let chroma = bits.within(12)?;
        let mut set = Self {
            arithmetic,
            tells_order,
            references,
            weighted,
            weighted_pairs,
            quantizer,
            chroma_quantizers: [chroma; 2],
            tells_smoothing: bits.flag(),
            intra_alone: bits.flag(),
            has_copies: bits.flag(),
            large_transforms: false,
            lists: None,
        };
        bits.check()?;
        if bits.is_more() {
            set.large_transforms = bits.flag();
            if bits.flag() {
                let large = if of.chroma == Chroma::Whole { 6 } else { 2 };
                let count = if set.large_transforms { 6 + large } else { 6 };
                set.lists = Some(lists(bits, count)?);
            }
            set.chroma_quantizers[1] = bits.within(12)?;
            bits.check()?;
        }
        Ok(set)
    }
}

/// How much coefficients are scaled, by what is left of the quantizer after sixths and by place. For
/// luma and both chroma planes of intra macroblocks, then of others.
#[derive(Debug)]
pub(super) struct Scales {
    pub(super) small: [[[i32; 16]; 6]; 6],
    pub(super) large: [[[i32; 64]; 6]; 6],
}

impl Scales {
    pub(super) fn new(sequence: &Sequence, settings: &Settings) -> Box<Self> {
        let flat = [[16; 64]; 12];
        let weights = match (&sequence.lists, &settings.lists) {
            (None, None) => flat,
            (Some(lists), None) => resolved(lists, &USUAL),
            (None, Some(lists)) => resolved(lists, &USUAL),
            (Some(of), Some(lists)) => {
                let before = resolved(of, &USUAL);
                resolved(lists, &[0, 3, 6, 7].map(|at| before[at]))
            }
        };
        let mut scales = Box::new(Self {
            small: [[[0; 16]; 6]; 6],
            large: [[[0; 64]; 6]; 6],
        });
        for list in 0..6 {
            for rest in 0..6 {
                for (at, &place) in scans::FRAME_4.iter().enumerate() {
                    let place = usize::from(place);
                    let step = i32::from(STEPS_4[rest][place_4(place)]);
                    scales.small[list][rest][place] = i32::from(weights[list][at]) * step;
                }
                // those of planes take turns
                let from = 6 + 2 * (list % 3) + list / 3;
                for (at, &place) in scans::FRAME_8.iter().enumerate() {
                    let place = usize::from(place);
                    let step = i32::from(STEPS_8[rest][place_8(place)]);
                    scales.large[list][rest][place] = i32::from(weights[from][at]) * step;
                }
            }
        }
        scales
    }
}

/// The lists for intra and inter macroblocks, of 4 by 4 and of 8 by 8.
const USUAL: [[u8; 64]; 4] = [
    wide(&scans::INTRA_4),
    wide(&scans::INTER_4),
    scans::INTRA_8,
    scans::INTER_8,
];

const fn wide(list: &[u8; 16]) -> [u8; 64] {
    let mut out = [0; 64];
    let mut at = 0;
    while at < 16 {
        out[at] = list[at];
        at += 1;
    }
    out
}

/// All lists, with those that are missing as the one before or as those of `first`.
fn resolved(lists: &Lists, first: &[[u8; 64]; 4]) -> [[u8; 64]; 12] {
    let mut out = [[16; 64]; 12];
    for at in 0..12 {
        let (kind, before) = if at < 6 {
            (at / 3, (at % 3 > 0).then(|| at - 1))
        } else {
            (2 + at % 2, (at >= 8).then(|| at - 2))
        };
        out[at] = match lists[at] {
            List::Own(list) => list,
            List::Usual => USUAL[kind],
            List::Missing => before.map_or(first[kind], |before| out[before]),
        };
    }
    out
}

/// Steps between values of coefficients by what is left of the quantizer.
const STEPS_4: [[u8; 3]; 6] = [
    [10, 16, 13],
    [11, 18, 14],
    [13, 20, 16],
    [14, 23, 18],
    [16, 25, 20],
    [18, 29, 23],
];

const STEPS_8: [[u8; 6]; 6] = [
    [20, 18, 32, 19, 25, 24],
    [22, 19, 35, 21, 28, 26],
    [26, 23, 42, 24, 33, 31],
    [28, 25, 45, 26, 35, 33],
    [32, 28, 51, 30, 40, 38],
    [36, 32, 58, 34, 46, 43],
];

const fn place_4(place: usize) -> usize {
    match (place / 4 % 2, place % 2) {
        (0, 0) => 0,
        (1, 1) => 1,
        _ => 2,
    }
}

const fn place_8(place: usize) -> usize {
    let (row, column) = (place / 8, place % 8);
    match (row % 4, column % 4) {
        (0, 0) => 0,
        (1 | 3, 1 | 3) => 1,
        (2, 2) => 2,
        (0, 1 | 3) | (1 | 3, 0) => 3,
        (0, 2) | (2, 0) => 4,
        _ => 5,
    }
}
