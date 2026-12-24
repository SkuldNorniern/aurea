//! The planes of a frame to RGBA8: chroma is spread to every pixel, then turned to colours.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use super::lane::Lane;
use super::{Component, Frame};
use crate::{Error, Limits, filled};
use alloc::vec::Vec;

/// Bits samples have after the point here.
const POINT: u32 = 4;
/// Half a sample.
const HALF: i16 = 1 << (POINT - 1);

/// How a side of a component is spread: `0` of its samples lie over `1` pixels.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Ratio(usize, usize);

impl Ratio {
    /// The two samples around the middle of a pixel, and how far it is to the second, in parts of
    /// twice the pixels.
    fn around(self, pixel: usize, samples: usize) -> (usize, usize, u16) {
        let parts = 2 * self.1;
        let place = ((2 * pixel + 1) * self.0).saturating_sub(self.1);
        let first = (place / parts).min(samples - 1);
        let far = place - first * parts;
        (first, (first + 1).min(samples - 1), far.min(parts) as u16)
    }

    /// What the weights of both samples sum up to.
    const fn parts(self) -> u16 {
        2 * self.1 as u16
    }
}

/// A row of a component with a value for each pixel.
struct Spread {
    /// Which one.
    component: usize,
    across: Ratio,
    down: Ratio,
    /// Samples that show something. The rest only fills up blocks.
    size: (usize, usize),
    /// Both rows around the pixels, by how near they are.
    narrow: Vec<i16>,
    row: Vec<i16>,
}

impl Spread {
    fn new(frame: &Frame, at: usize) -> Result<Self, Error> {
        let component = &frame.components[at];
        let across = Ratio(component.h, frame.h_max);
        let down = Ratio(component.v, frame.v_max);
        let size = (
            (frame.width * component.h).div_ceil(frame.h_max),
            (frame.height * component.v).div_ceil(frame.v_max),
        );
        Ok(Self {
            component: at,
            across,
            down,
            size,
            // whole eights, and the one after them
            narrow: filled(size.0.next_multiple_of(8) + 1, 0)?,
            // the first one, and two for each of those
            row: filled(frame.width.next_multiple_of(16) + 1, 0)?,
        })
    }

    fn fill(&mut self, component: &Component, y: usize) {
        let (width, height) = self.size;
        let line = |row: usize| &component.line(row)[..width];
        let (near, far, by) = self.down.around(y, height);
        if self.across.0 == self.across.1 && by == 0 {
            for (out, &sample) in self.row.iter_mut().zip(line(near)) {
                *out = i16::from(sample) << POINT;
            }
            return;
        }
        let parts = self.down.parts();
        let rows = line(near).iter().zip(line(far));
        for (out, (&near, &far)) in self.narrow.iter_mut().zip(rows) {
            *out = (u16::from(near) * (parts - by) + u16::from(far) * by).cast_signed();
        }
        // the last one goes on
        let last = self.narrow[width - 1];
        self.narrow[width..].fill(last);
        if self.across.1 == 2 * self.across.0 && parts <= 4 {
            self.double(if parts == 2 { 2 } else { 1 });
        } else {
            self.stretch();
        }
    }

    /// Two pixels for each sample, 3 to 1 between it and the next. `more`, a power of two, makes up
    /// for rows that were not weighed the same way.
    fn double(&mut self, more: i16) {
        let narrow = &self.narrow[..];
        let row = &mut self.row[..];
        row[0] = narrow[0] * 4 * more;
        let near = narrow.as_chunks::<8>().0.iter();
        let next = narrow[1..].as_chunks::<8>().0;
        let out = row[1..].as_chunks_mut::<16>().0.iter_mut();
        for (out, (near, next)) in out.zip(near.zip(next)) {
            let mut lanes = [near, next].map(Lane::load);
            if more == 2 {
                lanes = lanes.map(|lane| lane.plus(lane));
            }
            let [near, next] = lanes;
            let sum = near.plus(next);
            let (first, second) = (near.plus(near), next.plus(next));
            let pairs = Lane::pairs(sum.plus(first), sum.plus(second));
            for (out, lane) in out.as_chunks_mut().0.iter_mut().zip(pairs) {
                lane.store(out);
            }
        }
    }

    fn stretch(&mut self) {
        let parts = self.across.parts();
        let whole = u32::from(parts) * u32::from(self.down.parts());
        for (x, out) in self.row.iter_mut().enumerate() {
            let (first, second, by) = self.across.around(x, self.size.0);
            let [first, second] =
                [first, second].map(|at| u32::from(self.narrow[at].cast_unsigned()));
            let sum = first * u32::from(parts - by) + second * u32::from(by);
            *out = (((sum << POINT) + whole / 2) / whole) as i16;
        }
    }
}

/// What the components stand for.
#[derive(Clone, Copy)]
enum Colors {
    Grey,
    Rgb,
    Ycc,
    /// Ink taken away, and black.
    Cmyk,
    Ycck,
}

/// Writes the pixels of a frame, as far as there are samples for them.
pub(super) struct Painter<'a> {
    rgba: &'a mut Vec<u8>,
    colors: Colors,
    spread: Vec<Spread>,
    line: Vec<[u8; 4]>,
    /// The next row.
    y: usize,
}

impl<'a> Painter<'a> {
    /// `adobe` is the transform an Adobe segment names.
    pub(super) fn new(
        frame: &Frame,
        adobe: Option<u8>,
        limits: &Limits,
        rgba: &'a mut Vec<u8>,
    ) -> Result<Self, Error> {
        let (colors, used) = match (frame.components.len(), adobe) {
            (1 | 2, _) => (Colors::Grey, 1),
            (3, Some(0)) => (Colors::Rgb, 3),
            (3, _) => (Colors::Ycc, 3),
            (_, Some(2)) => (Colors::Ycck, 4),
            _ => (Colors::Cmyk, 4),
        };
        let (width, height) = frame.size();
        let len = limits.rgba_len(width, height)?;
        rgba.clear();
        rgba.try_reserve_exact(len).map_err(|_| Error::TooLarge)?;
        let spread = (0..used).map(|at| Spread::new(frame, at));
        Ok(Self {
            rgba,
            colors,
            spread: spread.collect::<Result<_, _>>()?,
            line: filled(frame.width.next_multiple_of(8), [0; 4])?,
            y: 0,
        })
    }

    /// Paints the rows that all samples are there for.
    pub(super) fn paint(&mut self, frame: &Frame) {
        let is_there = |spread: &Spread, y| {
            let (_, far, _) = spread.down.around(y, spread.size.1);
            far < frame.components[spread.component].done
        };
        while self.y < frame.height && self.spread.iter().all(|spread| is_there(spread, self.y)) {
            for spread in &mut self.spread {
                spread.fill(&frame.components[spread.component], self.y);
            }
            self.colors.paint(&mut self.line, &self.spread);
            let line = self.line[..frame.width].as_flattened();
            self.rgba.extend_from_slice(line);
            self.y += 1;
        }
    }
}

impl Colors {
    fn paint(self, pixels: &mut [[u8; 4]], spread: &[Spread]) {
        let row = |at: usize| spread.get(at).map_or(&[][..], |spread| &spread.row[..]);
        match self {
            Self::Grey => paint(pixels, [row(0); 3], |grey| grey),
            Self::Rgb | Self::Cmyk => paint(pixels, [row(0), row(1), row(2)], |rgb| rgb),
            Self::Ycc | Self::Ycck => paint(pixels, [row(0), row(1), row(2)], ycc),
        }
        for (pixel, &black) in pixels.iter_mut().zip(row(3)) {
            let black = ((black + HALF) >> POINT).clamp(0, 255) as u32;
            for color in &mut pixel[..3] {
                *color = ((u32::from(*color) * black + 127) / 255) as u8;
            }
        }
    }
}

/// Paints whole eights of pixels.
#[inline(always)]
fn paint(pixels: &mut [[u8; 4]], rows: [&[i16]; 3], colors: impl Fn([Lane; 3]) -> [Lane; 3]) {
    let [first, second, third] = rows.map(|row| row.as_chunks().0);
    let rows = first.iter().zip(second).zip(third);
    for (pixels, ((a, b), c)) in pixels.as_chunks_mut().0.iter_mut().zip(rows) {
        let colors = colors([a, b, c].map(Lane::load));
        let colors = colors.map(|color| color.plus(Lane::all(HALF)).sixteenth());
        Lane::rgba(colors, pixels);
    }
}

/// The colours of JFIF.
#[inline(always)]
fn ycc([y, cb, cr]: [Lane; 3]) -> [Lane; 3] {
    /// Factors of 16384ths, times 4 times the chroma, are 65536ths. A processor has one step for
    /// those.
    const RED: i16 = 22970;
    const GREEN: [i16; 2] = [5638, 11700];
    const BLUE: i16 = 29032;
    let [cb, cr] = [cb, cr].map(|chroma| chroma.minus(Lane::all(128 << POINT)).times_4());
    [
        y.plus(cr.part(RED)),
        y.minus(cb.part(GREEN[0])).minus(cr.part(GREEN[1])),
        y.plus(cb.part(BLUE)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_lie_between_the_samples_around_their_middle() {
        // the same place as (pixel + 1/2) * samples / pixels - 1/2, kept inside
        for (samples, pixels) in [(1, 1), (1, 2), (1, 3), (1, 4), (2, 3), (3, 4), (2, 4)] {
            for pixel in 0..40 {
                let ratio = Ratio(samples, pixels);
                let (first, second, by) = ratio.around(pixel, 8);
                let got = first as f32
                    + (second - first) as f32 * f32::from(by) / f32::from(ratio.parts());
                let want = (pixel as f32 + 0.5) * samples as f32 / pixels as f32 - 0.5;
                assert!(
                    (got - want.clamp(0.0, 7.0)).abs() < 1e-4,
                    "{samples}/{pixels} {pixel}"
                );
            }
        }
    }

    #[test]
    fn primaries_come_back_from_the_samples_jfif_gives_them() {
        for bits in 0..8 {
            let on = |bit: i32| f32::from(u8::from(bits >> bit & 1 == 1)) * 255.0;
            let [r, g, b] = [on(0), on(1), on(2)];
            let y = 0.299 * r + 0.587 * g + 0.114 * b;
            let sample = |value: f32| ((value + 0.5).min(255.0) as i16) << POINT;
            let [cb, cr] = [(b - y) / 1.772, (r - y) / 1.402].map(|chroma| sample(chroma + 128.0));
            let mut pixels = [[0; 4]; 8];
            paint(&mut pixels, [&[sample(y); 8], &[cb; 8], &[cr; 8]], ycc);
            for (got, want) in pixels[7].into_iter().zip([r, g, b]) {
                assert!(
                    (f32::from(got) - want).abs() <= 2.0,
                    "{bits:03b}: {got} for {want}"
                );
            }
        }
    }
}
