//! `CBLC` and `CBDT`: color bitmaps as Google's emoji fonts keep them, a PNG per glyph in strikes
//! of set sizes. `CBLC` says where each glyph's picture is, `CBDT` holds them.

use crate::bitmap::{ColorBitmap, better_strike};
use crate::data::Data;

/// One `BitmapSize` record of `CBLC`.
const SIZE_RECORD: usize = 48;
/// One `IndexSubTableArray` entry.
const SUBTABLE_RECORD: usize = 8;
/// `bigGlyphMetrics`.
const BIG_METRICS: usize = 8;

/// The color bitmap tables, from [`Font::cbdt`](crate::Font::cbdt).
#[derive(Clone, Copy, Debug)]
pub struct Cbdt<'a> {
    locations: Data<'a>,
    images: Data<'a>,
}

impl<'a> Cbdt<'a> {
    pub(crate) fn new(locations: Data<'a>, images: Data<'a>) -> Option<Self> {
        (locations.len() >= 8 && images.len() >= 4).then_some(Self { locations, images })
    }

    /// The size record closest to `ppem` among those holding `glyph`, and its size.
    fn size(&self, glyph: u16, ppem: u16) -> Option<(Data<'a>, u16)> {
        let count = usize::try_from(self.locations.u32(4)?).ok()?;
        let mut best: Option<(Data<'a>, u16)> = None;
        for i in 0..count {
            let Some(record) = self.locations.slice(8 + i * SIZE_RECORD, SIZE_RECORD) else {
                break;
            };
            let (Some(first), Some(last), Some(size)) =
                (record.u16(40), record.u16(42), record.u8(45))
            else {
                continue;
            };
            let size = u16::from(size);
            if (first..=last).contains(&glyph)
                && best.is_none_or(|(_, have)| better_strike(size, have, ppem))
            {
                best = Some((record, size));
            }
        }
        best
    }

    /// `glyph`'s PNG from the strike closest to `ppem`; `None` when it has none.
    pub fn bitmap(&self, glyph: u16, ppem: u16) -> Option<ColorBitmap<'a>> {
        let (record, size) = self.size(glyph, ppem)?;
        let (sub, first) = subtable(self.locations, record, glyph)?;
        let (start, end, metrics) = location(sub, glyph, first)?;
        let data = self.images.slice(
            sub.offset32(4)?.checked_add(start)?,
            end.checked_sub(start)?,
        )?;
        picture(data, sub.u16(2)?, metrics, size)
    }
}

/// The index subtable of `record` that holds `glyph`, and its first glyph.
fn subtable<'a>(locations: Data<'a>, record: Data<'a>, glyph: u16) -> Option<(Data<'a>, u16)> {
    let array = locations.from(record.offset32(0)?)?;
    let tables = usize::try_from(record.u32(8)?).ok()?;
    let entry = (0..tables)
        .map_while(|i| array.slice(i * SUBTABLE_RECORD, SUBTABLE_RECORD))
        .find(|e| {
            e.u16(0)
                .zip(e.u16(2))
                .is_some_and(|(f, l)| (f..=l).contains(&glyph))
        })?;
    Some((array.from(entry.offset32(4)?)?, entry.u16(0)?))
}

/// Where `glyph`'s data starts and ends, from the subtable's image data, and the metrics the
/// subtable keeps for it.
fn location<'a>(sub: Data<'a>, glyph: u16, first: u16) -> Option<(usize, usize, Option<Data<'a>>)> {
    let nth = usize::from(glyph.checked_sub(first)?);
    Some(match sub.u16(0)? {
        1 => (
            sub.offset32(8 + nth * 4)?,
            sub.offset32(12 + nth * 4)?,
            None,
        ),
        3 => (
            sub.u16_usize(8 + nth * 2)?,
            sub.u16_usize(10 + nth * 2)?,
            None,
        ),
        2 => {
            let (start, end) = nth_of(nth, sub.offset32(8)?)?;
            (start, end, sub.slice(12, BIG_METRICS))
        }
        4 => {
            let at = listed(sub, 12, 4, sub.u32(8)?, glyph)?;
            (
                sub.u16_usize(14 + at * 4)?,
                sub.u16_usize(18 + at * 4)?,
                None,
            )
        }
        5 => {
            let at = listed(sub, 24, 2, sub.u32(20)?, glyph)?;
            let (start, end) = nth_of(at, sub.offset32(8)?)?;
            (start, end, sub.slice(12, BIG_METRICS))
        }
        _ => return None,
    })
}

/// Where the `nth` of pictures all `len` long starts and ends.
fn nth_of(nth: usize, len: usize) -> Option<(usize, usize)> {
    Some((nth.checked_mul(len)?, (nth + 1).checked_mul(len)?))
}

/// Which of `count` glyph ids, `step` apart from `at`, is `glyph`. A count past the end stops there.
fn listed(sub: Data<'_>, at: usize, step: usize, count: u32, glyph: u16) -> Option<usize> {
    (0..usize::try_from(count).ok()?)
        .map_while(|i| sub.u16(at + i * step))
        .position(|id| id == glyph)
}

/// The PNG in a glyph's `data` of image `format`, placed by its own metrics or `metrics`.
fn picture<'a>(
    data: Data<'a>,
    format: u16,
    metrics: Option<Data<'a>>,
    ppem: u16,
) -> Option<ColorBitmap<'a>> {
    let signed = |of: Data<'a>, at: usize| of.u8(at).map(|b| i32::from(b.cast_signed()));
    // the bearings, then where the PNG's length is
    let (left, top, png_at) = match format {
        17 => (signed(data, 2)?, signed(data, 3)?, 5),
        18 => (signed(data, 2)?, signed(data, 3)?, 8),
        19 => (signed(metrics?, 2)?, signed(metrics?, 3)?, 0),
        _ => return None,
    };
    let len = data.offset32(png_at)?;
    Some(ColorBitmap {
        png: data.slice(png_at + 4, len)?.bytes(),
        ppem,
        left,
        top,
    })
}
