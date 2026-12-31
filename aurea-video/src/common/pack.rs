//! Pictures as YUV 4:2:0, as players and GPUs take them.

use alloc::vec::Vec;

use super::picture::filled;
use crate::Error;

/// Writes samples of `depth` bits, `sums` of so many as a power of two, in one byte or two.
pub(crate) struct Packer {
    deep: bool,
    /// To the left in two bytes, or to the right in one.
    shift: u32,
}

impl Packer {
    pub(crate) fn new(depth: u8, sums: u8, deep: bool) -> Self {
        let bits = u32::from(depth + sums);
        Self {
            deep,
            shift: if deep { 16 - bits } else { bits - 8 },
        }
    }

    pub(crate) const fn is_deep(&self) -> bool {
        self.deep
    }

    pub(crate) const fn bytes(&self) -> usize {
        if self.deep { 2 } else { 1 }
    }

    #[inline(always)]
    fn put(&self, out: &mut [u8], sum: u32) {
        if self.deep {
            out.copy_from_slice(&((sum << self.shift) as u16).to_le_bytes());
        } else {
            out[0] = ((sum + ((1 << self.shift) >> 1)) >> self.shift).min(255) as u8;
        }
    }

    /// A plane as it is.
    pub(crate) fn plane<'a, S: Copy + Into<u32> + 'a>(
        &self,
        rows: impl Iterator<Item = &'a [S]>,
        (width, height): (usize, usize),
    ) -> Result<Vec<u8>, Error> {
        let stride = width * self.bytes();
        let mut plane = filled(stride * height, 0)?;
        for (out, row) in plane.chunks_exact_mut(stride).zip(rows) {
            if self.deep {
                for (out, &sample) in out.as_chunks_mut::<2>().0.iter_mut().zip(row) {
                    self.put(out, sample.into());
                }
            } else if self.shift == 0 {
                for (out, &sample) in out.iter_mut().zip(row) {
                    *out = sample.into().min(255) as u8;
                }
            } else {
                for (out, &sample) in out.as_chunks_mut::<1>().0.iter_mut().zip(row) {
                    self.put(out, sample.into());
                }
            }
        }
        Ok(plane)
    }

    /// A plane that is grey all over.
    pub(crate) fn grey(&self, (width, height): (usize, usize)) -> Result<Vec<u8>, Error> {
        let bytes = self.bytes();
        let mut plane = filled(width * height * bytes, 0x80)?;
        if self.deep {
            plane.iter_mut().step_by(2).for_each(|low| *low = 0);
        }
        Ok(plane)
    }
}

/// A plane of chroma with the mean of so many samples across and down, as powers of two up to 1.
/// `row` gives those of a plane of `from`, the result is of `size`. `packer` is for
/// that many sums.
pub(crate) fn halved<'a, S: Copy + Into<u32> + 'a>(
    row: impl Fn(usize) -> &'a [S],
    from: (usize, usize),
    size: (usize, usize),
    (across, down): (u8, u8),
    packer: &Packer,
) -> Result<Vec<u8>, Error> {
    if (across, down) == (0, 0) {
        return packer.plane((0..size.1).map(row), size);
    }
    let stride = size.0 * packer.bytes();
    let mut out = filled(stride * size.1, 0)?;
    for (y, out) in out.chunks_exact_mut(stride).enumerate() {
        let first = y << down;
        let second = (first + (1 << down) - 1).min(from.1 - 1);
        let rows = [first, second].map(&row);
        let rows = &rows[..1 << down];
        for (x, out) in out.chunks_exact_mut(packer.bytes()).enumerate() {
            let first = x << across;
            let second = (first + (1 << across) - 1).min(from.0 - 1);
            let mut sum = 0;
            for row in rows {
                sum += row[first].into();
                if across > 0 {
                    sum += row[second].into();
                }
            }
            packer.put(out, sum);
        }
    }
    Ok(out)
}
