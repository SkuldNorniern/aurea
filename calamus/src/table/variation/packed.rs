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

    #[test]
    fn points_cut_short() {
        assert!(points(&[]).is_none());
        assert!(points(&[0x81]).is_none());
        assert!(points(&[3, 0x02, 1, 2]).is_none());
        assert!(points(&[2, 0x81, 0, 5]).is_none());
    }

    #[test]
    fn deltas_cut_short() {
        let mut d = Deltas::new(&[0x01, 1]);
        assert_eq!(d.next(), Some(1));
        assert_eq!(d.next(), None);
        assert_eq!(d.next(), None);
    }

    #[test]
    fn split_deltas_cut_short() {
        assert!(split_deltas(&[0x02, 1], 3).is_none());
        assert!(split_deltas(&[], 1).is_none());
    }
}
