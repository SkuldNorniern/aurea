//! Packed point numbers and packed deltas of tuple variation data.

const POINTS_ARE_WORDS: u8 = 0x80;
const DELTAS_ARE_ZERO: u8 = 0x80;
const DELTAS_ARE_WORDS: u8 = 0x40;

/// Reads `N` bytes from the front of `bytes`, advancing it.
fn take_array<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    let s = *bytes;
    let head = s.get(..N)?;
    *bytes = s.get(N..)?;
    head.try_into().ok()
}

/// Which points a tuple touches.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Points<'a> {
    /// Every point in the glyph.
    All,
    /// The listed point numbers.
    Listed(PointNumbers<'a>),
}

/// Point numbers of a tuple, read as they are needed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PointNumbers<'a> {
    bytes: &'a [u8],
    count: usize,
    left: usize,
    run: usize,
    words: bool,
    last: u16,
}

impl PointNumbers<'_> {
    /// Total number of points listed.
    pub(crate) fn len(&self) -> usize {
        self.count
    }
}

impl Iterator for PointNumbers<'_> {
    type Item = u16;

    fn next(&mut self) -> Option<u16> {
        if self.left == 0 {
            return None;
        }
        if self.run == 0 {
            let [control] = take_array::<1>(&mut self.bytes)?;
            self.run = usize::from(control & 0x7F) + 1;
            self.words = control & POINTS_ARE_WORDS != 0;
        }
        let delta = if self.words {
            u16::from_be_bytes(take_array(&mut self.bytes)?)
        } else {
            u16::from(u8::from_be_bytes(take_array(&mut self.bytes)?))
        };
        self.last = self.last.wrapping_add(delta);
        self.run -= 1;
        self.left -= 1;
        Some(self.last)
    }
}

/// Reads the point numbers at the start of `bytes`.
/// Returns them with the bytes after them, or `None` when cut short.
pub(crate) fn points(bytes: &[u8]) -> Option<(Points<'_>, &[u8])> {
    let mut rest = bytes;
    let [b0] = take_array::<1>(&mut rest)?;
    if b0 == 0 {
        return Some((Points::All, rest));
    }
    let count = if b0 & 0x80 != 0 {
        let [b1] = take_array::<1>(&mut rest)?;
        usize::from(u16::from_be_bytes([b0 & 0x7F, b1]))
    } else {
        usize::from(b0)
    };
    let runs = rest;
    let mut left = count;
    while left > 0 {
        let [control] = take_array::<1>(&mut rest)?;
        let run = usize::from(control & 0x7F) + 1;
        let size = if control & POINTS_ARE_WORDS != 0 {
            2
        } else {
            1
        };
        rest = rest.get(run * size..)?;
        left = left.saturating_sub(run);
    }
    let listed = PointNumbers {
        bytes: runs,
        count,
        left: count,
        run: 0,
        words: false,
        last: 0,
    };
    Some((Points::Listed(listed), rest))
}

/// Value width of a delta run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Width {
    Zero,
    I8,
    I16,
    I32,
}

impl Width {
    /// Bytes per value.
    fn size(self) -> usize {
        match self {
            Self::Zero => 0,
            Self::I8 => 1,
            Self::I16 => 2,
            Self::I32 => 4,
        }
    }
}

/// Width of the values in a delta run with this control byte.
fn delta_width(control: u8) -> Width {
    match (
        control & DELTAS_ARE_ZERO != 0,
        control & DELTAS_ARE_WORDS != 0,
    ) {
        (true, true) => Width::I32,
        (true, false) => Width::Zero,
        (false, true) => Width::I16,
        (false, false) => Width::I8,
    }
}

/// Packed deltas, read as they are needed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Deltas<'a> {
    bytes: &'a [u8],
    run: usize,
    width: Width,
}

impl<'a> Deltas<'a> {
    /// Deltas in `bytes`, from its first run.
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            run: 0,
            width: Width::I8,
        }
    }
}

impl Iterator for Deltas<'_> {
    type Item = i32;

    fn next(&mut self) -> Option<i32> {
        if self.run == 0 {
            let [control] = take_array::<1>(&mut self.bytes)?;
            self.run = usize::from(control & 0x3F) + 1;
            self.width = delta_width(control);
        }
        self.run -= 1;
        match self.width {
            Width::Zero => Some(0),
            Width::I8 => Some(i32::from(i8::from_be_bytes(take_array(&mut self.bytes)?))),
            Width::I16 => Some(i32::from(i16::from_be_bytes(take_array(&mut self.bytes)?))),
            Width::I32 => Some(i32::from_be_bytes(take_array(&mut self.bytes)?)),
        }
    }
}

/// Splits off the packed deltas holding `n` values.
/// Returns the deltas and the bytes after them, or `None` when cut short.
/// A run that crosses `n` is kept whole, so the split falls at its end.
pub(crate) fn split_deltas(bytes: &[u8], n: usize) -> Option<(&[u8], &[u8])> {
    let mut rest = bytes;
    let mut seen = 0usize;
    while seen < n {
        let [control] = take_array::<1>(&mut rest)?;
        let run = usize::from(control & 0x3F) + 1;
        let size = delta_width(control).size();
        rest = rest.get(run * size..)?;
        seen = seen.saturating_add(run);
    }
    let consumed = bytes.len().saturating_sub(rest.len());
    Some((bytes.get(..consumed)?, rest))
}

/// Adds the first `out.len()` packed deltas of `bytes`, times `scalar`, to the x of each of
/// `out` (the y with `Y`). Gives the bytes after them, or `None` when cut short.
pub(crate) fn add_scaled<'b, const Y: bool>(
    bytes: &'b [u8],
    out: &mut [(f32, f32)],
    scalar: f32,
) -> Option<&'b [u8]> {
    let mut rest = bytes;
    let mut at = 0;
    while at < out.len() {
        let [control] = take_array::<1>(&mut rest)?;
        let run = usize::from(control & 0x3F) + 1;
        let width = delta_width(control);
        let size = width.size();
        let values = rest.get(..run * size)?;
        rest = rest.get(run * size..)?;
        // a run past the last point is cut off; its values belong to no point
        let end = (at + run).min(out.len());
        let slots = &mut out[at..end];
        at = end;
        let put = |slot: &mut (f32, f32), v: f32| {
            if Y {
                slot.1 += v * scalar;
            } else {
                slot.0 += v * scalar;
            }
        };
        match width {
            Width::Zero => {}
            Width::I8 => {
                for (slot, &b) in slots.iter_mut().zip(values) {
                    put(slot, f32::from(i8::from_be_bytes([b])));
                }
            }
            Width::I16 => {
                for (slot, w) in slots.iter_mut().zip(values.as_chunks::<2>().0) {
                    put(slot, f32::from(i16::from_be_bytes(*w)));
                }
            }
            Width::I32 => {
                for (slot, w) in slots.iter_mut().zip(values.as_chunks::<4>().0) {
                    let v = i32::from_be_bytes(*w);
                    // deltas this large don't occur; f32 keeps their top bits
                    #[allow(clippy::cast_precision_loss)]
                    put(slot, v as f32);
                }
            }
        }
    }
    Some(rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    fn listed(bytes: &[u8]) -> (Vec<u16>, usize, Vec<u8>) {
        match points(bytes) {
            Some((Points::Listed(pn), rest)) => {
                let len = pn.len();
                (pn.collect(), len, rest.to_vec())
            }
            _ => panic!("expected listed points"),
        }
    }

    #[test]
    fn points_all() {
        let (p, rest) = points(&[0, 9]).unwrap();
        assert!(matches!(p, Points::All));
        assert_eq!(rest, &[9]);
    }

    #[test]
    fn points_byte_run() {
        let (values, len, rest) = listed(&[3, 0x02, 1, 2, 3]);
        assert_eq!(values, [1, 3, 6]);
        assert_eq!(len, 3);
        assert!(rest.is_empty());
    }

    #[test]
    fn points_word_run() {
        let (values, len, rest) = listed(&[2, 0x81, 0x00, 0x05, 0x00, 0x01, 0xEE]);
        assert_eq!(values, [5, 6]);
        assert_eq!(len, 2);
        assert_eq!(rest, [0xEE]);
    }

    #[test]
    fn points_two_byte_count() {
        let mut bytes = Vec::new();
        bytes.extend([0x80, 0x82, 0x7F]);
        bytes.extend([1u8; 128]);
        bytes.extend([0x01, 1, 1]);
        let (values, len, rest) = listed(&bytes);
        assert_eq!(len, 130);
        assert_eq!(values.len(), 130);
        assert_eq!(values.last(), Some(&130));
        assert!(rest.is_empty());
    }

    #[test]
    fn points_cut_short() {
        assert!(points(&[]).is_none());
        assert!(points(&[0x81]).is_none());
        assert!(points(&[3, 0x02, 1, 2]).is_none());
        assert!(points(&[2, 0x81, 0, 5]).is_none());
    }

    #[test]
    fn deltas_i8() {
        let values: Vec<i32> = Deltas::new(&[0x02, 1, 0xFF, 127]).collect();
        assert_eq!(values, [1, -1, 127]);
    }

    #[test]
    fn deltas_i16() {
        let values: Vec<i32> = Deltas::new(&[0x41, 0x01, 0x00, 0xFF, 0xFE]).collect();
        assert_eq!(values, [256, -2]);
    }

    #[test]
    fn deltas_zero() {
        let values: Vec<i32> = Deltas::new(&[0x83, 0x00, 5]).collect();
        assert_eq!(values, [0, 0, 0, 0, 5]);
    }

    #[test]
    fn deltas_i32() {
        let values: Vec<i32> = Deltas::new(&[0xC1, 0, 0, 1, 0, 0xFF, 0xFF, 0xFF, 0xFE]).collect();
        assert_eq!(values, [256, -2]);
    }

    #[test]
    fn deltas_across_runs() {
        let values: Vec<i32> = Deltas::new(&[0x00, 1, 0x00, 0xFF]).collect();
        assert_eq!(values, [1, -1]);
    }

    #[test]
    fn deltas_cut_short() {
        let mut d = Deltas::new(&[0x01, 1]);
        assert_eq!(d.next(), Some(1));
        assert_eq!(d.next(), None);
        assert_eq!(d.next(), None);
    }

    #[test]
    fn split_deltas_mix() {
        let data = [0x01, 1, 2, 0x81, 0x40, 0, 7, 0xAA];
        assert_eq!(split_deltas(&data, 0), Some((&data[..0], &data[..])));
        assert_eq!(split_deltas(&data, 2), Some((&data[..3], &data[3..])));
        // Run of 2 zeros overshoots n = 3, so the split falls after it.
        assert_eq!(split_deltas(&data, 3), Some((&data[..4], &data[4..])));
        assert_eq!(split_deltas(&data, 5), Some((&data[..7], &data[7..])));
    }

    #[test]
    fn add_scaled_sums_x_then_y() {
        // x: 2 bytes then a zero; y: one word
        let data = [0x01, 2, 0xFE, 0x80, 0x42, 0, 10, 0xFF, 0xFF, 0, 4];
        let mut out = [(1.0, 1.0); 3];
        let rest = add_scaled::<false>(&data, &mut out, 0.5).expect("x");
        let rest = add_scaled::<true>(rest, &mut out, 2.0).expect("y");
        assert!(rest.is_empty());
        assert_eq!(out, [(2.0, 21.0), (0.0, -1.0), (1.0, 9.0)]);
        assert!(add_scaled::<false>(&[0x02, 1], &mut out, 1.0).is_none());
    }

    #[test]
    fn split_deltas_cut_short() {
        assert!(split_deltas(&[0x02, 1], 3).is_none());
        assert!(split_deltas(&[], 1).is_none());
    }
}
