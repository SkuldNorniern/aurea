//! Code books: what each code stands for, a number or some amplitudes.

use alloc::vec;
use alloc::vec::Vec;

use aurea_math::double::powi;

use super::bits::Bits;
use crate::Error;

/// Codes up to this many bits are looked up at once.
const FAST: u32 = 10;
/// The most amplitudes in a book. Encoders stay far below.
const MAX_VALUES: usize = 1 << 20;
const MAX_ENTRIES: usize = 1 << 18;
/// The largest amplitude taken, so that no sum of them overflows. Encoders stay far below.
const LOUDEST: f64 = 1e15;
const START: u32 = 0x56_4342;

/// The bits a number takes.
pub(super) fn width(number: usize) -> u32 {
    usize::BITS - number.leading_zeros()
}

pub(super) struct Book {
    /// For each end of `FAST` bits, the entry shifted by 6 and the length, 0 when longer.
    fast: Vec<u32>,
    /// The codes longer than that, their first bit at the top, with entry and length.
    long: Vec<(u32, u32, u32)>,
    /// How many amplitudes an entry stands for.
    pub(super) dims: usize,
    /// The amplitudes of all entries, empty when it has none.
    values: Vec<f32>,
}

impl Book {
    pub(super) fn read(bits: &mut Bits<'_>) -> Result<Self, Error> {
        if bits.take(24) != START {
            return Err(Error::Damaged);
        }
        let (dims, entries) = (bits.index(16), bits.index(24));
        if entries > MAX_ENTRIES {
            return Err(Error::Unsupported);
        }
        let lengths = read_lengths(bits, entries)?;
        let values = read_values(bits, dims, entries)?;
        bits.check()?;
        let mut book = Self {
            fast: vec![0; 1 << FAST],
            long: Vec::new(),
            dims,
            values,
        };
        book.give_codes(&lengths)?;
        Ok(book)
    }

    /// Gives each entry in turn the lowest code of its length that is left.
    fn give_codes(&mut self, lengths: &[u8]) -> Result<(), Error> {
        // for each length, the start of a part of all codes that is free, at most one
        let mut free = [None; 33];
        free[0] = Some(0_u32);
        let used = (0..).zip(lengths).filter(|(_, len)| **len > 0);
        for (entry, len) in used.clone() {
            let from = free[..=usize::from(*len)].iter().rposition(Option::is_some);
            let from = from.ok_or(Error::Damaged)?;
            let code = free[from].take().ok_or(Error::Damaged)?;
            for (longer, free) in (1_u32..).zip(&mut free[1..=usize::from(*len)]).skip(from) {
                *free = Some(code | 1 << (32 - longer));
            }
            self.add(entry, code, u32::from(*len));
        }
        // a single code of one bit is allowed to leave the other free
        if used.count() == 1 {
            let lone = self.fast[0];
            self.fast.fill(lone);
        } else if free.iter().any(Option::is_some) {
            return Err(Error::Damaged);
        }
        self.long.sort_unstable();
        Ok(())
    }

    fn add(&mut self, entry: u32, code: u32, len: u32) {
        if len > FAST {
            self.long.push((code, entry, len));
            return;
        }
        let first = code.reverse_bits() as usize;
        for place in self.fast.iter_mut().skip(first).step_by(1 << len) {
            *place = entry << 6 | len;
        }
    }

    #[inline(always)]
    pub(super) fn entry(&self, bits: &mut Bits<'_>) -> usize {
        let next = bits.peek();
        let found = self.fast[next as usize % (1 << FAST)];
        if found & 63 != 0 {
            bits.skip(found & 63);
            return (found >> 6) as usize;
        }
        self.long_entry(next, bits)
    }

    fn long_entry(&self, next: u32, bits: &mut Bits<'_>) -> usize {
        let next = next.reverse_bits();
        let after = self.long.partition_point(|(code, ..)| *code <= next);
        let Some((_, entry, len)) = after.checked_sub(1).and_then(|at| self.long.get(at)) else {
            // a book without codes: no packet can use it
            bits.skip(u32::MAX);
            return 0;
        };
        bits.skip(*len);
        *entry as usize
    }

    /// The amplitudes of the next entry, none in a book of numbers.
    #[inline(always)]
    pub(super) fn values(&self, bits: &mut Bits<'_>) -> &[f32] {
        let at = self.entry(bits) * self.dims;
        self.values.get(at..at + self.dims).unwrap_or(&[])
    }

    pub(super) fn has_values(&self) -> bool {
        !self.values.is_empty()
    }
}

/// The length of the code of each entry, 0 for one that is not used.
fn read_lengths(bits: &mut Bits<'_>, entries: usize) -> Result<Vec<u8>, Error> {
    let mut lengths = Vec::new();
    if bits.flag() {
        let mut len = bits.byte(5) + 1;
        while lengths.len() < entries {
            let left = entries - lengths.len();
            let count = bits.index(width(left));
            if count > left || len > 32 {
                return Err(Error::Damaged);
            }
            lengths.resize(lengths.len() + count, len);
            len += 1;
        }
    } else {
        let is_sparse = bits.flag();
        for _ in 0..entries {
            let is_used = !is_sparse || bits.flag();
            lengths.push(if is_used { bits.byte(5) + 1 } else { 0 });
        }
    }
    Ok(lengths)
}

fn read_values(bits: &mut Bits<'_>, dims: usize, entries: usize) -> Result<Vec<f32>, Error> {
    let kind = bits.take(4);
    if kind == 0 {
        return Ok(Vec::new());
    }
    if kind > 2 || dims == 0 {
        return Err(Error::Damaged);
    }
    let total = entries
        .checked_mul(dims)
        .filter(|total| *total <= MAX_VALUES);
    let total = total.ok_or(Error::Unsupported)?;
    let (least, step) = (read_float(bits), read_float(bits));
    let width = bits.take(4) + 1;
    let adds_up = bits.flag();
    let count = if kind == 1 {
        root(entries, dims)
    } else {
        total
    };
    bits.check()?;
    let steps: Vec<u32> = (0..count).map(|_| bits.take(width)).collect();
    let mut values = Vec::with_capacity(total);
    for entry in 0..entries {
        let (mut last, mut digits) = (0.0, entry);
        for dim in 0..dims {
            let place = if kind == 1 {
                let digit = digits % count;
                digits /= count;
                digit
            } else {
                entry * dims + dim
            };
            let value = f64::from(steps[place]) * step + least + last;
            if value.abs() > LOUDEST {
                return Err(Error::Damaged);
            }
            if adds_up {
                last = value;
            }
            #[allow(clippy::cast_possible_truncation)]
            values.push(value as f32);
        }
    }
    Ok(values)
}

/// The largest number that is `entries` at most when multiplied `dims` times.
fn root(entries: usize, dims: usize) -> usize {
    let fits = |root: usize| {
        let power = (0..dims).try_fold(1_usize, |power, _| {
            power.checked_mul(root).filter(|power| *power <= entries)
        });
        power.is_some()
    };
    // one always fits, and with more than one factor few numbers do
    if dims == 1 {
        return entries;
    }
    (1..)
        .take_while(|root| *root == 1 || fits(*root))
        .last()
        .unwrap_or(1)
}

fn read_float(bits: &mut Bits<'_>) -> f64 {
    let bits = bits.take(32);
    let size = f64::from(bits & 0x1F_FFFF);
    let power = (bits >> 21 & 0x3FF).cast_signed() - 788;
    let value = size * powi(2.0, power);
    if bits >> 31 == 0 { value } else { -value }
}
