//! What is left of a spectrum without its shape.

use alloc::vec::Vec;

use super::bits::Bits;
use super::book::Book;
use crate::Error;

/// How often the parts are gone through.
const PASSES: usize = 8;

pub(super) struct Residue {
    /// How the amplitudes of an entry lie: 0 apart, 1 side by side, 2 side by side over all
    /// channels.
    kind: u32,
    from: usize,
    to: usize,
    part: usize,
    main: usize,
    /// For each kind of part, its book in each pass.
    classes: Vec<[Option<usize>; PASSES]>,
}

impl Residue {
    pub(super) fn read(bits: &mut Bits<'_>, books: &[Book]) -> Result<Self, Error> {
        let kind = bits.take(16);
        let (from, to) = (bits.index(24), bits.index(24));
        let part = bits.index(24) + 1;
        let count = bits.index(6) + 1;
        let main = bits.index(8);
        let mut used = Vec::new();
        for _ in 0..count {
            let low = bits.take(3);
            let high = if bits.flag() { bits.take(5) } else { 0 };
            used.push(high << 3 | low);
        }
        let mut classes = Vec::new();
        for used in used {
            let mut class = [None; PASSES];
            for (pass, book) in class.iter_mut().enumerate() {
                if used >> pass & 1 == 1 {
                    *book = Some(bits.index(8));
                }
            }
            let fits = |book: &usize| {
                let book = books.get(*book).filter(|book| book.has_values());
                book.is_some_and(|book| part.is_multiple_of(book.dims))
            };
            if !class.iter().flatten().all(fits) {
                return Err(Error::Damaged);
            }
            classes.push(class);
        }
        bits.check()?;
        if kind > 2 || from > to || books.get(main).is_none_or(|book| book.dims == 0) {
            return Err(Error::Damaged);
        }
        Ok(Self {
            kind,
            from,
            to,
            part,
            main,
            classes,
        })
    }

    /// Adds to the `count` spectra of `half` amplitudes in `spectra`. `is_used` tells which have
    /// any. A packet may end early, and the rest is left as it is.
    pub(super) fn add(
        &self,
        bits: &mut Bits<'_>,
        books: &[Book],
        spectra: &mut Spectra<'_>,
        kinds: &mut Vec<usize>,
    ) {
        if !spectra.is_used.contains(&true) {
            return;
        }
        let count = spectra.is_used.len();
        let (lanes, len) = if self.kind == 2 {
            (1, spectra.half * count)
        } else {
            (count, spectra.half)
        };
        let (from, to) = (self.from.min(len), self.to.min(len));
        let parts = (to - from) / self.part;
        let main = &books[self.main];
        kinds.clear();
        kinds.resize((parts + main.dims) * lanes, 0);
        for pass in 0..PASSES {
            for at in 0..parts {
                for lane in 0..lanes {
                    if self.kind != 2 && !spectra.is_used[lane] {
                        continue;
                    }
                    let kinds = &mut kinds[lane * (parts + main.dims)..];
                    if pass == 0 && at % main.dims == 0 {
                        self.read_kinds(main.entry(bits), &mut kinds[at..at + main.dims]);
                    }
                    let Some(book) = self.classes[kinds[at]][pass] else {
                        continue;
                    };
                    self.add_part(bits, &books[book], spectra, lane, from + at * self.part);
                    if bits.is_past_end() {
                        return;
                    }
                }
            }
        }
    }

    /// The kinds of some parts from one number, the last in its lowest digit.
    fn read_kinds(&self, mut number: usize, kinds: &mut [usize]) {
        for kind in kinds.iter_mut().rev() {
            *kind = number % self.classes.len();
            number /= self.classes.len();
        }
    }

    fn add_part(
        &self,
        bits: &mut Bits<'_>,
        book: &Book,
        spectra: &mut Spectra<'_>,
        lane: usize,
        from: usize,
    ) {
        match self.kind {
            0 => {
                let step = self.part / book.dims;
                let place = &mut spectra.data[lane * spectra.stride + from..][..self.part];
                for at in 0..step {
                    let places = place.iter_mut().skip(at).step_by(step);
                    for (out, x) in places.zip(book.values(bits)) {
                        *out += x;
                    }
                }
            }
            1 => {
                let place = &mut spectra.data[lane * spectra.stride + from..][..self.part];
                add_all(bits, book, place.chunks_exact_mut(book.dims));
            }
            _ => spectra.add_turns(bits, book, from, self.part),
        }
    }
}

fn add_all<'a>(bits: &mut Bits<'_>, book: &Book, places: impl Iterator<Item = &'a mut [f32]>) {
    for place in places {
        for (out, x) in place.iter_mut().zip(book.values(bits)) {
            *out += x;
        }
    }
}

/// The spectra that share a residue.
pub(super) struct Spectra<'a> {
    /// One after the other, `stride` apart.
    pub(super) data: &'a mut [f32],
    pub(super) stride: usize,
    /// How many amplitudes each has.
    pub(super) half: usize,
    pub(super) is_used: &'a [bool],
}

impl Spectra<'_> {
    /// Adds `len` amplitudes from the `from`th on, one of each channel in turn.
    fn add_turns(&mut self, bits: &mut Bits<'_>, book: &Book, from: usize, len: usize) {
        let count = self.is_used.len();
        if count == 2 && from.is_multiple_of(2) && book.dims.is_multiple_of(2) {
            let (left, right) = self.data.split_at_mut(self.stride);
            let places = left[from / 2..][..len / 2]
                .chunks_exact_mut(book.dims / 2)
                .zip(right[from / 2..].chunks_exact_mut(book.dims / 2));
            for (left, right) in places {
                let pairs = book.values(bits).as_chunks::<2>().0;
                for ((left, right), pair) in left.iter_mut().zip(right).zip(pairs) {
                    *left += pair[0];
                    *right += pair[1];
                }
            }
            return;
        }
        let (mut lane, mut at) = (from % count, from / count);
        for _ in 0..len / book.dims {
            for x in book.values(bits) {
                self.data[lane * self.stride + at] += x;
                lane += 1;
                if lane == count {
                    (lane, at) = (0, at + 1);
                }
            }
        }
    }
}
