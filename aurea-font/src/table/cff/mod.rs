//! `CFF `: PostScript outlines, from Adobe's CFF (TN 5176) and Type 2 charstring (TN 5177) specs.
//!
//! A glyph is a charstring program, run into a pen. CID fonts, most CJK ones,
//! pick a Private DICT per glyph through `FDSelect`, and with it the glyph's local subroutines.

mod charstring;
mod dict;
mod index;

pub use index::Index;

use crate::data::Data;
use dict::Dict;

pub(crate) use charstring::draw;

const CHAR_STRINGS: u16 = 17;
const PRIVATE: u16 = 18;
const SUBRS: u16 = 19;
const FD_ARRAY: u16 = 1236;
const FD_SELECT: u16 = 1237;

/// The compact font format table, from [`Font::cff`](crate::Font::cff). Glyphs are drawn with
/// [`Font::draw`](crate::Font::draw).
#[derive(Clone, Copy, Debug)]
pub struct Cff<'a> {
    data: Data<'a>,
    char_strings: Index<'a>,
    global_subrs: Index<'a>,
    /// Local subroutines of a font with one Private DICT.
    local_subrs: Index<'a>,
    fd_array: Index<'a>,
    fd_select: Option<Data<'a>>,
}

impl<'a> Cff<'a> {
    pub(crate) fn new(data: Data<'a>) -> Option<Self> {
        let header = usize::from(data.u8(2)?);
        let (_names, at) = Index::read(data, header)?;
        let (top, at) = Index::read(data, at)?;
        let (_strings, at) = Index::read(data, at)?;
        let (global_subrs, _) = Index::read(data, at)?;
        let mut cff = Self {
            data,
            char_strings: Index::default(),
            global_subrs,
            local_subrs: Index::default(),
            fd_array: Index::default(),
            fd_select: None,
        };
        if let Some((size, offset)) = cff.read_top(top.get(0)?)? {
            cff.local_subrs = cff.subrs_of_private(size, offset).unwrap_or_default();
        }
        (!cff.char_strings.is_empty()).then_some(cff)
    }

    /// Takes what the outlines need from the Top DICT; gives its Private DICT's size and offset.
    fn read_top(&mut self, top: Data<'a>) -> Option<Option<(usize, usize)>> {
        let mut private = None;
        for entry in Dict::new(top) {
            match entry.op {
                CHAR_STRINGS => self.char_strings = Index::read(self.data, entry.usize(0)?)?.0,
                PRIVATE => private = Some((entry.usize(0)?, entry.usize(1)?)),
                FD_ARRAY => self.fd_array = Index::read(self.data, entry.usize(0)?)?.0,
                FD_SELECT => self.fd_select = self.data.from(entry.usize(0)?),
                _ => {}
            }
        }
        Some(private)
    }

    /// How many glyphs there are.
    pub fn glyph_count(&self) -> usize {
        self.char_strings.len()
    }

    /// The local subroutines a Private DICT of `size` bytes at `offset` names.
    fn subrs_of_private(&self, size: usize, offset: usize) -> Option<Index<'a>> {
        let private = self.data.slice(offset, size)?;
        let subrs = Dict::new(private).find(|e| e.op == SUBRS)?.usize(0)?;
        Some(Index::read(self.data, offset.checked_add(subrs)?)?.0)
    }

    /// The charstring of `glyph` and the local subroutines it calls.
    pub(crate) fn glyph(&self, glyph: u16) -> Option<(Data<'a>, Index<'a>)> {
        let program = self.char_strings.get(usize::from(glyph))?;
        let Some(select) = self.fd_select else {
            return Some((program, self.local_subrs));
        };
        let fd = fd_of(select, glyph)?;
        let mut private = None;
        for entry in Dict::new(self.fd_array.get(fd)?) {
            if entry.op == PRIVATE {
                private = Some((entry.usize(0)?, entry.usize(1)?));
            }
        }
        let subrs = private
            .and_then(|(size, offset)| self.subrs_of_private(size, offset))
            .unwrap_or_default();
        Some((program, subrs))
    }

    pub(crate) fn global_subrs(&self) -> Index<'a> {
        self.global_subrs
    }
}

/// The font DICT `glyph` uses, from an `FDSelect` in format 0 (a byte per glyph) or 3 (ranges).
fn fd_of(select: Data, glyph: u16) -> Option<usize> {
    let glyph = usize::from(glyph);
    match select.u8(0)? {
        0 => select.u8(1 + glyph).map(usize::from),
        3 => {
            let ranges = select.u16_usize(1)?;
            // ranges are sorted by first glyph; the sentinel after them ends the last
            let (mut lo, mut hi) = (0, ranges);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let first = select.u16_usize(3 + mid * 3)?;
                let next = select.u16_usize(3 + (mid + 1) * 3)?;
                if glyph < first {
                    hi = mid;
                } else if glyph >= next {
                    lo = mid + 1;
                } else {
                    return select.u8(3 + mid * 3 + 2).map(usize::from);
                }
            }
            None
        }
        _ => None,
    }
}
