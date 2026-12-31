//! Values of a slice in arithmetic coding (9.3 of the specification).

use super::slice::{Header, Kind};
use super::tables::contexts::{COUNT, START};
use crate::common::nal::{Arithmetic, context};

/// What rows and slices after others start with.
#[derive(Clone, Copy)]
pub(super) struct State {
    pub(super) contexts: [u8; COUNT],
    /// How large levels were so far, for each kind of block.
    pub(super) sizes: [u8; 4],
}

impl State {
    pub(super) fn new(header: &Header) -> Self {
        let kind = match (header.kind, header.other_contexts) {
            (Kind::Intra, _) => 0,
            (Kind::One, false) | (Kind::Two, true) => 1,
            _ => 2,
        };
        let contexts = START[kind].map(|value| {
            let (slope, offset) = (i32::from(value >> 4), i32::from(value & 15));
            context(5 * slope - 45, 8 * offset - 16, header.quantizer)
        });
        Self {
            contexts,
            sizes: [0; 4],
        }
    }
}

pub(super) struct Coder<'a> {
    pub(super) reader: Arithmetic<'a>,
    pub(super) state: State,
}

impl<'a> Coder<'a> {
    pub(super) fn new(bytes: &'a [u8], state: State) -> Self {
        Self {
            reader: Arithmetic::new(bytes),
            state,
        }
    }

    /// Goes on `more` bytes after what was read, with a new reader.
    pub(super) fn skip(&mut self, more: usize) {
        let bytes = self.reader.bytes;
        let rest = bytes.get(self.reader.bytes() + more..);
        self.reader = Arithmetic::new(rest.unwrap_or_default());
    }

    /// The bytes that come next.
    pub(super) fn rest(&self) -> &'a [u8] {
        let bytes = self.reader.bytes;
        bytes.get(self.reader.bytes()..).unwrap_or_default()
    }

    #[inline(always)]
    pub(super) fn flag(&mut self, context: usize) -> bool {
        self.reader.read(&mut self.state.contexts[context])
    }

    #[inline(always)]
    pub(super) fn even(&mut self) -> bool {
        self.reader.even()
    }

    /// `count` bits.
    #[inline(always)]
    pub(super) fn evens(&mut self, count: u32) -> u32 {
        (0..count).fold(0, |value, _| value << 1 | u32::from(self.reader.even()))
    }

    /// How many times `true` comes, up to `most`, each time with its own context, of which the last goes on.
    #[inline(always)]
    pub(super) fn count(&mut self, first: usize, contexts: usize, most: usize) -> usize {
        let mut count = 0;
        while count < most && self.flag(first + count.min(contexts - 1)) {
            count += 1;
        }
        count
    }

    /// The same where both are as likely.
    #[inline(always)]
    pub(super) fn even_count(&mut self, most: usize) -> usize {
        let mut count = 0;
        while count < most && self.even() {
            count += 1;
        }
        count
    }
}
