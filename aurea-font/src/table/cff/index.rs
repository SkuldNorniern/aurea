//! CFF INDEX: a count, an offset size, `count + 1` offsets (1 based), then the items.

use crate::data::Data;

/// An array of byte strings, such as a CFF's charstrings. Items are read when asked for.
#[derive(Clone, Copy, Debug, Default)]
pub struct Index<'a> {
    offsets: Data<'a>,
    items: Data<'a>,
    count: usize,
    size: usize,
}

impl<'a> Index<'a> {
    /// The INDEX at `at` in `data`, and where the bytes after it start.
    pub(crate) fn read(data: Data<'a>, at: usize) -> Option<(Self, usize)> {
        let count = data.u16_usize(at)?;
        if count == 0 {
            return Some((Self::default(), at + 2));
        }
        let size = usize::from(data.u8(at + 2)?);
        if !(1..=4).contains(&size) {
            return None;
        }
        let offsets = data.slice(at + 3, (count + 1) * size)?;
        let start = at + 3 + (count + 1) * size - 1;
        let index = Self {
            offsets,
            items: data.from(start)?,
            count,
            size,
        };
        let end = index.offset(count)?;
        Some((index, start + end))
    }

    /// How many items there are.
    pub fn len(&self) -> usize {
        self.count
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    fn offset(&self, i: usize) -> Option<usize> {
        let at = i * self.size;
        let value = (0..self.size).try_fold(0usize, |v, k| {
            Some(v << 8 | usize::from(self.offsets.u8(at + k)?))
        })?;
        (value >= 1).then_some(value)
    }

    /// Item `i`, or `None` past the end.
    pub fn get(&self, i: usize) -> Option<Data<'a>> {
        if i >= self.count {
            return None;
        }
        let (start, end) = (self.offset(i)?, self.offset(i + 1)?);
        self.items.slice(start, end.checked_sub(start)?)
    }
}
