//! `CFF `: PostScript outlines, from Adobe's CFF (TN 5176) and Type 2 charstring (TN 5177) specs.
//!
//! A glyph is a charstring program, run into a pen. CID fonts, most CJK ones,
//! pick a Private DICT per glyph through `FDSelect`, and with it the glyph's local subroutines.
//! The FontMatrix of the Top DICT, and of the glyph's font DICT, takes units to the em.

mod charstring;
mod dict;
mod index;

pub use index::Index;

use crate::data::Data;
use dict::Dict;

pub(crate) use charstring::draw;

const CHAR_STRINGS: u16 = 17;
const FONT_MATRIX: u16 = 1207;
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
    /// The Top DICT, when it has a FontMatrix: read again per glyph, which keeps
    /// [`Outlines`](crate::Outlines) small.
    matrix_dict: Option<Data<'a>>,
}

/// A FontMatrix: x' = a·x + c·y + e, y' = b·x + d·y + f.
pub(crate) type Matrix = [f64; 6];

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
            matrix_dict: None,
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
                FONT_MATRIX if matrix(entry.operands()).is_some() => self.matrix_dict = Some(top),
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

    /// The charstring of `glyph`, the local subroutines it calls, and its FontMatrix: the font
    /// DICT's then the Top DICT's, either alone, or `None` when neither has one.
    pub(crate) fn glyph(&self, glyph: u16) -> Option<(Data<'a>, Index<'a>, Option<Matrix>)> {
        let program = self.char_strings.get(usize::from(glyph))?;
        let Some(select) = self.fd_select else {
            return Some((program, self.local_subrs, self.top_matrix()));
        };
        let fd = fd_of(select, glyph)?;
        let (mut private, mut own) = (None, None);
        for entry in Dict::new(self.fd_array.get(fd)?) {
            match entry.op {
                PRIVATE => private = Some((entry.usize(0)?, entry.usize(1)?)),
                FONT_MATRIX => own = matrix(entry.operands()),
                _ => {}
            }
        }
        let subrs = private
            .and_then(|(size, offset)| self.subrs_of_private(size, offset))
            .unwrap_or_default();
        let matrix = match (self.top_matrix(), own) {
            (Some(top), Some(own)) => Some(then(own, top)),
            (top, own) => own.or(top),
        };
        Some((program, subrs, matrix))
    }

    fn top_matrix(&self) -> Option<Matrix> {
        let entry = Dict::new(self.matrix_dict?).find(|e| e.op == FONT_MATRIX)?;
        matrix(entry.operands())
    }

    pub(crate) fn global_subrs(&self) -> Index<'a> {
        self.global_subrs
    }
}

/// Six finite operands that keep an area, or nothing: a flat matrix would draw no glyph at all.
fn matrix(operands: &[f64]) -> Option<Matrix> {
    let m: Matrix = operands.try_into().ok()?;
    let area = m[0] * m[3] - m[1] * m[2];
    (m.iter().all(|v| v.is_finite()) && area.abs() > f64::EPSILON).then_some(m)
}

/// `first`, then `second`.
fn then(first: Matrix, second: Matrix) -> Matrix {
    let [a, b, c, d, e, f] = first;
    let [p, q, r, s, t, u] = second;
    [
        p * a + r * b,
        q * a + s * b,
        p * c + r * d,
        q * c + s * d,
        p * e + r * f + t,
        q * e + s * f + u,
    ]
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

#[cfg(test)]
mod tests {
    use super::{Cff, draw};
    use crate::data::Data;
    use crate::outline::Pen;
    use std::vec;
    use std::vec::Vec;

    /// The points a pen got.
    #[derive(Default)]
    struct Points(Vec<(f32, f32)>);

    impl Pen for Points {
        fn move_to(&mut self, x: f32, y: f32) {
            self.0.push((x, y));
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.0.push((x, y));
        }
        fn quad_to(&mut self, _: f32, _: f32, x: f32, y: f32) {
            self.0.push((x, y));
        }
        fn cubic_to(&mut self, _: f32, _: f32, _: f32, _: f32, x: f32, y: f32) {
            self.0.push((x, y));
        }
        fn close(&mut self) {}
    }

    /// An INDEX of one item.
    fn index(item: &[u8]) -> Vec<u8> {
        let end = u8::try_from(item.len() + 1).expect("small");
        [&[0, 1, 1, 1, end][..], item].concat()
    }

    /// A DICT integer, five bytes whatever its value.
    fn int(v: usize) -> Vec<u8> {
        let v = i32::try_from(v).expect("small");
        [&[29][..], &v.to_be_bytes()].concat()
    }

    /// A FontMatrix of `scale` on both axes: reals for the scale, small integers for the zeros.
    fn font_matrix(scale: &[u8]) -> Vec<u8> {
        let real = [&[30][..], scale].concat();
        [&real[..], &[139, 139], &real, &[139, 139, 12, 7]].concat()
    }

    /// A CFF table with one glyph, a line from (100, 200) to (150, 200). `top` and `font` are
    /// extra Top DICT and font DICT entries; with `font` the font is CID-keyed.
    fn cff(top: &[u8], font: Option<&[u8]>) -> Vec<u8> {
        // 100 200 rmoveto 50 0 rlineto endchar
        let glyph = index(&[239, 247, 92, 21, 189, 139, 5, 14]);
        let head = [1, 0, 4, 1];
        let name = index(b"A");
        // the Top DICT's own size: the parts below, offsets five bytes each
        let mut top_dict = [top, &int(0), &[17]].concat();
        if font.is_some() {
            top_dict.extend([int(0), vec![12, 36], int(0), vec![12, 37]].concat());
        }
        let at = head.len() + name.len() + index(&top_dict).len() + 4;
        let fd_array = font.map(index).unwrap_or_default();
        let fd_select = [0u8, 0];
        let mut top_dict = [top, &int(at), &[17]].concat();
        if font.is_some() {
            let fds = at + glyph.len();
            let select = fds + fd_array.len();
            top_dict.extend([int(fds), vec![12, 36], int(select), vec![12, 37]].concat());
        }
        let mut table = [&head[..], &name, &index(&top_dict), &[0, 0, 0, 0], &glyph].concat();
        if font.is_some() {
            table.extend([&fd_array[..], &fd_select].concat());
        }
        table
    }

    fn drawn(table: &[u8], units_per_em: u16) -> Vec<(f32, f32)> {
        let cff = Cff::new(Data::new(table)).expect("cff");
        let mut points = Points::default();
        draw(&cff, 0, 10.0, units_per_em, &mut points).expect("drawn");
        points.0
    }

    #[test]
    fn the_font_matrix_sizes_a_glyph_and_units_per_em_only_without_one() {
        // 0.002, as nibbles
        let matrix = font_matrix(&[0x0a, 0x00, 0x2f]);
        let want = [(2.0, 4.0), (3.0, 4.0)];
        assert_eq!(drawn(&cff(&matrix, None), 1000), want, "top");
        assert_eq!(drawn(&cff(&[], Some(&matrix)), 1000), want, "font dict");
        // 1, as the Top DICT of a CID font often is, before the font DICT's
        let one = font_matrix(&[0x1f]);
        assert_eq!(drawn(&cff(&one, Some(&matrix)), 1000), want, "both");
        assert_eq!(
            drawn(&cff(&[], None), 1000),
            [(1.0, 2.0), (1.5, 2.0)],
            "none"
        );
    }
}
