//! The planes of a frame to RGBA8: chroma is spread to every pixel, then turned to colours.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use super::{Component, Frame};
use crate::{Error, filled};
use alloc::vec::Vec;

/// Bits samples have after the point here.
const POINT: u32 = 4;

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
struct Spread<'a> {
    component: &'a Component,
    across: Ratio,
    down: Ratio,
    /// Samples that show something. The rest only fills up blocks.
    size: (usize, usize),
    /// Both rows around the pixels, by how near they are.
    narrow: Vec<u16>,
    row: Vec<u16>,
}

impl<'a> Spread<'a> {
    fn new(frame: &Frame, component: &'a Component) -> Result<Self, Error> {
        let across = Ratio(component.h, frame.h_max);
        let down = Ratio(component.v, frame.v_max);
        let size = (
            (frame.width * component.h).div_ceil(frame.h_max),
            (frame.height * component.v).div_ceil(frame.v_max),
        );
        Ok(Self {
            component,
            across,
            down,
            size,
            narrow: filled(size.0, 0)?,
            // twice the samples can be one more than the pixels
            row: filled(frame.width + 1, 0)?,
        })
    }

    fn fill(&mut self, y: usize) {
        let (width, height) = self.size;
        let stride = self.component.stride();
        let line = |row: usize| &self.component.plane[row * stride..][..width];
        let (near, far, by) = self.down.around(y, height);
        if self.across.0 == self.across.1 && by == 0 {
            for (out, &sample) in self.row.iter_mut().zip(line(near)) {
                *out = u16::from(sample) << POINT;
            }
            return;
        }
        let parts = self.down.parts();
        let rows = line(near).iter().zip(line(far));
        for (out, (&near, &far)) in self.narrow.iter_mut().zip(rows) {
            *out = u16::from(near) * (parts - by) + u16::from(far) * by;
        }
        if self.across.1 == 2 * self.across.0 && parts <= 4 {
            self.double(4 / parts);
        } else {
            self.stretch();
        }
    }

    /// Two pixels for each sample, 3 to 1 between it and the next. `more` makes up for rows that
    /// were not weighed the same way.
    fn double(&mut self, more: u16) {
        let narrow = &self.narrow[..];
        let last = narrow.len() - 1;
        let row = &mut self.row[..];
        row[0] = narrow[0] * 4 * more;
        if let Some(end) = row.get_mut(2 * last + 1) {
            *end = narrow[last] * 4 * more;
        }
        let inner = row[1..].as_chunks_mut::<2>().0;
        for (out, near) in inner.iter_mut().zip(narrow.windows(2)) {
            let [a, b] = [near[0] * more, near[1] * more];
            *out = [3 * a + b, a + 3 * b];
        }
    }

    fn stretch(&mut self) {
        let parts = self.across.parts();
        let whole = u32::from(parts) * u32::from(self.down.parts());
        for (x, out) in self.row.iter_mut().enumerate() {
            let (first, second, by) = self.across.around(x, self.narrow.len());
            let [first, second] = [first, second].map(|at| u32::from(self.narrow[at]));
            let sum = first * u32::from(parts - by) + second * u32::from(by);
            *out = (((sum << POINT) + whole / 2) / whole) as u16;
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

/// Writes the picture of `frame` to `rgba`, `len` bytes. `adobe` is the transform an Adobe
/// segment names.
pub(super) fn output(
    frame: &Frame,
    adobe: Option<u8>,
    len: usize,
    rgba: &mut Vec<u8>,
) -> Result<(), Error> {
    let colors = match (frame.components.len(), adobe) {
        (1 | 2, _) => Colors::Grey,
        (3, Some(0)) => Colors::Rgb,
        (3, _) => Colors::Ycc,
        (_, Some(2)) => Colors::Ycck,
        _ => Colors::Cmyk,
    };
    rgba.clear();
    rgba.try_reserve_exact(len).map_err(|_| Error::TooLarge)?;
    let used = if matches!(colors, Colors::Grey) {
        &frame.components[..1]
    } else {
        &frame.components[..]
    };
    let mut spread = Vec::new();
    for component in used {
        spread.push(Spread::new(frame, component)?);
    }
    let mut line = filled(frame.width, [0; 4])?;
    for y in 0..frame.height {
        for spread in &mut spread {
            spread.fill(y);
        }
        colors.paint(&mut line, &spread);
        rgba.extend_from_slice(line.as_flattened());
    }
    Ok(())
}

impl Colors {
    fn paint(self, pixels: &mut [[u8; 4]], spread: &[Spread<'_>]) {
        let row = |at: usize| spread.get(at).map_or(&[][..], |spread| &spread.row[..]);
        match self {
            Self::Grey => {
                for (pixel, &grey) in pixels.iter_mut().zip(row(0)) {
                    let grey = to_byte(grey.cast_signed());
                    *pixel = [grey, grey, grey, 255];
                }
            }
            Self::Rgb | Self::Cmyk => paint(pixels, [row(0), row(1), row(2)], |rgb| rgb),
            Self::Ycc | Self::Ycck => paint(pixels, [row(0), row(1), row(2)], ycc),
        }
        for (pixel, &black) in pixels.iter_mut().zip(row(3)) {
            let black = u32::from(to_byte(black.cast_signed()));
            for color in &mut pixel[..3] {
                *color = ((u32::from(*color) * black + 127) / 255) as u8;
            }
        }
    }
}

#[inline(always)]
fn paint(
    pixels: &mut [[u8; 4]],
    [first, second, third]: [&[u16]; 3],
    colors: impl Fn([i16; 3]) -> [i16; 3],
) {
    let rows = first.iter().zip(second).zip(third);
    for (pixel, ((&a, &b), &c)) in pixels.iter_mut().zip(rows) {
        let [red, green, blue] = colors([a, b, c].map(u16::cast_signed)).map(to_sample);
        // two halves, as a processor puts many together at once
        let halves = [red | green << 8, blue | 0xFF00].map(u32::from);
        *pixel = (halves[0] | halves[1] << 16).to_le_bytes();
    }
}

/// From 0 to 255.
#[inline(always)]
fn to_sample(value: i16) -> u16 {
    ((value + (1 << (POINT - 1))) >> POINT)
        .clamp(0, 255)
        .cast_unsigned()
}

#[inline(always)]
fn to_byte(value: i16) -> u8 {
    to_sample(value) as u8
}

/// The colours of JFIF.
#[inline(always)]
fn ycc([y, cb, cr]: [i16; 3]) -> [i16; 3] {
    /// Factors of 16384ths, times 4 times the chroma, are 65536ths. A processor has one step for
    /// those.
    const RED: i16 = 22970;
    const GREEN: [i16; 2] = [5638, 11700];
    const BLUE: i16 = 29032;
    let part = |chroma: i16, factor: i16| ((i32::from(chroma) * i32::from(factor)) >> 16) as i16;
    let [cb, cr] = [cb, cr].map(|chroma| (chroma - (128 << POINT)) << 2);
    [
        y + part(cr, RED),
        y - part(cb, GREEN[0]) - part(cr, GREEN[1]),
        y + part(cb, BLUE),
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
            for (got, want) in ycc([sample(y), cb, cr])
                .map(to_byte)
                .into_iter()
                .zip([r, g, b])
            {
                assert!(
                    (f32::from(got) - want).abs() <= 2.0,
                    "{bits:03b}: {got} for {want}"
                );
            }
        }
    }
}
