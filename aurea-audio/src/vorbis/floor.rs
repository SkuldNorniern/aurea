//! The rough shape of a spectrum: lines between some points, on a scale of loudness.

use alloc::vec::Vec;

use aurea_math::double::powf;

use super::bits::Bits;
use super::book::{Book, width};
use crate::Error;

/// The most points.
const MOST: usize = 65;

#[derive(Default)]
struct Class {
    dims: usize,
    /// The bits that choose the book of each point.
    choice: u32,
    main: usize,
    books: Vec<Option<usize>>,
}

struct Point {
    x: usize,
    /// The nearest points before it in the packet, to the left and to the right.
    left: usize,
    right: usize,
}

pub(super) struct Floor {
    parts: Vec<usize>,
    classes: Vec<Class>,
    /// A step in height, in steps of loudness.
    step: usize,
    points: Vec<Point>,
    /// The points from left to right.
    order: Vec<usize>,
}

/// The heights of the points of a channel, `None` for those on the line between others.
pub(super) type Heights = [Option<u16>; MOST];

impl Floor {
    pub(super) fn read(bits: &mut Bits<'_>, books: &[Book]) -> Result<Self, Error> {
        match bits.take(16) {
            1 => {}
            // only encoders from before the first release used it
            0 => return Err(Error::Unsupported),
            _ => return Err(Error::Damaged),
        }
        let count = bits.index(5);
        let parts: Vec<usize> = (0..count).map(|_| bits.index(4)).collect();
        let count = parts.iter().max().map_or(0, |last| last + 1);
        let mut classes = Vec::new();
        for _ in 0..count {
            classes.push(Class::read(bits, books)?);
        }
        let step = bits.index(2) + 1;
        let range = bits.take(4);
        let mut places = Vec::from([0, 1 << range]);
        for part in &parts {
            places.extend((0..classes[*part].dims).map(|_| bits.index(range)));
        }
        bits.check()?;
        if places.len() > MOST {
            return Err(Error::Damaged);
        }
        let mut order: Vec<usize> = (0..places.len()).collect();
        order.sort_unstable_by_key(|at| places[*at]);
        if order
            .windows(2)
            .any(|pair| places[pair[0]] == places[pair[1]])
        {
            return Err(Error::Damaged);
        }
        let points = places.iter().enumerate().map(|(at, x)| {
            let before = || places[..at].iter().enumerate();
            let left = before().filter(|(_, other)| *other < x);
            let right = before().filter(|(_, other)| *other > x);
            Point {
                x: *x,
                left: left.max_by_key(|(_, x)| **x).map_or(0, |(at, _)| at),
                right: right.min_by_key(|(_, x)| **x).map_or(1, |(at, _)| at),
            }
        });
        Ok(Self {
            points: points.collect(),
            parts,
            classes,
            step,
            order,
        })
    }

    /// Reads the heights of a channel, `None` when it is silent.
    pub(super) fn heights(&self, bits: &mut Bits<'_>, books: &[Book]) -> Option<Heights> {
        if !bits.flag() {
            return None;
        }
        let range = [256, 128, 86, 64][self.step - 1];
        let bits_first = width(range - 1);
        let mut read = [0; MOST];
        for height in &mut read[..2] {
            *height = bits.index(bits_first);
        }
        let mut at = 2;
        for part in &self.parts {
            let class = &self.classes[*part];
            let mut choices = if class.choice > 0 {
                books[class.main].entry(bits)
            } else {
                0
            };
            for height in &mut read[at..at + class.dims] {
                let book = class.books[choices % (1 << class.choice)];
                choices >>= class.choice;
                *height = book.map_or(0, |book| books[book].entry(bits));
            }
            at += class.dims;
        }
        (!bits.is_past_end()).then(|| self.unwrap(&read, range))
    }

    /// From the distances to the lines before to heights.
    fn unwrap(&self, read: &[usize; MOST], range: usize) -> Heights {
        let mut heights = [0_usize; MOST];
        let mut is_set = [false; MOST];
        for (at, point) in self.points.iter().enumerate() {
            if at < 2 {
                (heights[at], is_set[at]) = (read[at].min(range - 1), true);
                continue;
            }
            let (left, right) = (&self.points[point.left], &self.points[point.right]);
            let line = Line::new(
                (left.x, heights[point.left]),
                (right.x, heights[point.right]),
            );
            let guess = line.at(point.x);
            let far = read[at];
            heights[at] = guess;
            if far == 0 {
                continue;
            }
            for at in [point.left, point.right, at] {
                is_set[at] = true;
            }
            // up and down in turn, until one side is used up
            let (up, down) = (range - guess, guess);
            heights[at] = if far >= 2 * up.min(down) {
                if up > down {
                    far
                } else {
                    (range - 1).saturating_sub(far)
                }
            } else if far % 2 == 1 {
                guess - far.div_ceil(2)
            } else {
                guess + far / 2
            }
            .min(range - 1);
        }
        let mut out = [None; MOST];
        for (at, out) in out.iter_mut().enumerate() {
            *out = is_set[at].then(|| u16::try_from(heights[at]).unwrap_or(0));
        }
        out
    }

    /// Multiplies `spectrum` by the shape.
    pub(super) fn apply(&self, heights: &Heights, loudness: &[f32; 256], spectrum: &mut [f32]) {
        let mut last = (0, 0);
        for (nth, at) in self.order.iter().enumerate() {
            let Some(height) = heights[*at] else {
                continue;
            };
            let next = (self.points[*at].x, usize::from(height) * self.step);
            if nth > 0 {
                Line::new(last, next).apply(loudness, spectrum);
            }
            last = next;
        }
        let level = loudness[last.1.min(255)];
        for x in spectrum.iter_mut().skip(last.0) {
            *x *= level;
        }
    }
}

impl Class {
    fn read(bits: &mut Bits<'_>, books: &[Book]) -> Result<Self, Error> {
        let dims = bits.index(3) + 1;
        let choice = bits.take(2);
        let main = if choice > 0 { bits.index(8) } else { 0 };
        let choices: Vec<Option<usize>> = (0..1 << choice)
            .map(|_| bits.index(8).checked_sub(1))
            .collect();
        let is_known = |book: &usize| *book < books.len();
        if !is_known(&main) || !choices.iter().flatten().all(is_known) {
            return Err(Error::Damaged);
        }
        Ok(Self {
            dims,
            choice,
            main,
            books: choices,
        })
    }
}

/// A line in whole steps.
struct Line {
    from: (usize, usize),
    width: usize,
    rise: usize,
    falls: bool,
}

impl Line {
    fn new(from: (usize, usize), to: (usize, usize)) -> Self {
        Self {
            from,
            // points have places of their own
            width: (to.0 - from.0).max(1),
            rise: to.1.abs_diff(from.1),
            falls: to.1 < from.1,
        }
    }

    fn at(&self, x: usize) -> usize {
        let off = self.rise * (x - self.from.0) / self.width;
        if self.falls {
            self.from.1 - off
        } else {
            self.from.1 + off
        }
    }

    fn apply(&self, loudness: &[f32; 256], spectrum: &mut [f32]) {
        let (whole, part) = (self.rise / self.width, self.rise % self.width);
        let (mut off, mut over) = (0, 0);
        let line = spectrum.iter_mut().skip(self.from.0).take(self.width);
        for x in line {
            let height = if self.falls {
                self.from.1 - off
            } else {
                self.from.1 + off
            };
            *x *= loudness[height.min(255)];
            off += whole;
            over += part;
            if over >= self.width {
                over -= self.width;
                off += 1;
            }
        }
    }
}

/// How loud each step is, 140 dB in 256 of them.
pub(super) fn loudness() -> [f32; 256] {
    let mut out = [0.0; 256];
    for (step, out) in (-255..=0).zip(&mut out) {
        #[allow(clippy::cast_possible_truncation)]
        let level = powf(10.0, f64::from(step) * (140.0 / 256.0 / 20.0)) as f32;
        *out = level;
    }
    out
}
