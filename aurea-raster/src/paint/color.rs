use core::fmt;

use crate::math::{rem_euclid, round};
use crate::numeric::f32_to_u8_clamped;

/// An 8-bit RGBA colour. Alpha is not premultiplied.
///
/// ```
/// use aurea_raster::paint::color::Color;
///
/// let orange = Color::from_hex("#ff8000").unwrap();
/// assert_eq!(orange, Color::rgb(255, 128, 0));
/// assert_eq!(orange.with_alpha(128).hex().to_string(), "#ff800080");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Color {
    /// Red channel.
    pub r: u8,
    /// Green channel.
    pub g: u8,
    /// Blue channel.
    pub b: u8,
    /// Alpha channel.
    pub a: u8,
}

impl Color {
    /// An opaque colour from `r`, `g` and `b`.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// A colour from `r`, `g`, `b` and `a`.
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// From `[r, g, b, a]`.
    pub const fn from_rgba8([r, g, b, a]: [u8; 4]) -> Self {
        Self { r, g, b, a }
    }

    /// As `[r, g, b, a]`.
    pub const fn to_rgba8(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }

    /// As `(r, g, b, a)` floats in `0.0..=1.0`.
    ///
    /// ```
    /// use aurea_raster::paint::color::Color;
    ///
    /// assert_eq!(Color::rgb(255, 0, 0).to_f32(), (1.0, 0.0, 0.0, 1.0));
    /// ```
    pub fn to_f32(self) -> (f32, f32, f32, f32) {
        (
            f32::from(self.r) / 255.0,
            f32::from(self.g) / 255.0,
            f32::from(self.b) / 255.0,
            f32::from(self.a) / 255.0,
        )
    }

    /// This colour with alpha `a`.
    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    /// This colour with its alpha scaled by `factor`, kept to `0..=1`.
    ///
    /// ```
    /// use aurea_raster::paint::color::Color;
    ///
    /// let faded = Color::rgb(1, 2, 3).fade(0.2);
    /// assert_eq!(faded, Color::rgba(1, 2, 3, 51));
    /// ```
    pub fn fade(self, factor: f32) -> Self {
        Self {
            a: lerp_u8(0, self.a, factor),
            ..self
        }
    }

    /// The colour `t` of the way from this one to `other`, `t` kept to `0..=1`, alpha included.
    ///
    /// ```
    /// use aurea_raster::paint::color::Color;
    ///
    /// let mid = Color::rgb(0, 0, 0).mix(Color::rgb(200, 100, 0), 0.5);
    /// assert_eq!(mid, Color::rgb(100, 50, 0));
    /// ```
    pub fn mix(self, other: Self, t: f32) -> Self {
        Self {
            r: lerp_u8(self.r, other.r, t),
            g: lerp_u8(self.g, other.g, t),
            b: lerp_u8(self.b, other.b, t),
            a: lerp_u8(self.a, other.a, t),
        }
    }

    /// Hue, saturation, value and alpha. Hue is in degrees, `0..360`.
    ///
    /// ```
    /// use aurea_raster::paint::color::Color;
    ///
    /// let hsv = Color::rgb(0, 255, 255).to_hsv();
    /// assert_eq!(hsv.h, 180.0);
    /// assert_eq!((hsv.s, hsv.v), (1.0, 1.0));
    /// ```
    pub fn to_hsv(self) -> Hsv {
        let (r, g, b, a) = self.to_f32();
        let max = r.max(g).max(b);
        let span = max - r.min(g).min(b);
        let h = if span <= 0.0 {
            0.0
        } else if max == r {
            60.0 * rem_euclid((g - b) / span, 6.0)
        } else if max == g {
            60.0 * ((b - r) / span + 2.0)
        } else {
            60.0 * ((r - g) / span + 4.0)
        };
        let s = if max <= 0.0 { 0.0 } else { span / max };
        Hsv { h, s, v: max, a }
    }

    /// Reads `#rgb`, `#rrggbb` or `#rrggbbaa`, the `#` optional. Spaces around it are ignored.
    /// `None` for anything else.
    pub fn from_hex(text: &str) -> Option<Self> {
        let digits = text.trim().strip_prefix('#').unwrap_or(text.trim());
        if !digits.is_ascii() {
            return None;
        }
        let byte = |at: usize| u8::from_str_radix(digits.get(at..at + 2)?, 16).ok();
        let short = |at: usize| {
            let nibble = u8::from_str_radix(digits.get(at..=at)?, 16).ok()?;
            Some(nibble * 17)
        };
        match digits.len() {
            3 => Some(Self::rgb(short(0)?, short(1)?, short(2)?)),
            6 => Some(Self::rgb(byte(0)?, byte(2)?, byte(4)?)),
            8 => Some(Self::rgba(byte(0)?, byte(2)?, byte(4)?, byte(6)?)),
            _ => None,
        }
    }

    /// Shows as `#rrggbb`, or `#rrggbbaa` when not opaque. Format it with `Display` or
    /// `to_string`.
    pub fn hex(self) -> Hex {
        Hex(self)
    }
}

/// A colour by hue (degrees, `0..360`), saturation and value (`0..=1`) and alpha (`0..=1`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hsv {
    /// Hue in degrees, `0..360`.
    pub h: f32,
    /// Saturation, `0..=1`.
    pub s: f32,
    /// Value, `0..=1`.
    pub v: f32,
    /// Alpha, `0..=1`.
    pub a: f32,
}

impl Hsv {
    /// Creates a colour from hue, saturation, value and alpha.
    pub const fn new(h: f32, s: f32, v: f32, a: f32) -> Self {
        Self { h, s, v, a }
    }

    /// The colour, rounded to 8 bits a channel.
    ///
    /// ```
    /// use aurea_raster::paint::color::{Color, Hsv};
    ///
    /// let green = Hsv::new(120.0, 1.0, 1.0, 1.0).to_color();
    /// assert_eq!(green, Color::rgb(0, 255, 0));
    /// ```
    pub fn to_color(self) -> Color {
        let h = rem_euclid(self.h, 360.0) / 60.0;
        let s = self.s.clamp(0.0, 1.0);
        let v = self.v.clamp(0.0, 1.0);
        let c = v * s;
        let x = c * (1.0 - (rem_euclid(h, 2.0) - 1.0).abs());
        let (r, g, b) = match h {
            h if h < 1.0 => (c, x, 0.0),
            h if h < 2.0 => (x, c, 0.0),
            h if h < 3.0 => (0.0, c, x),
            h if h < 4.0 => (0.0, x, c),
            h if h < 5.0 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = v - c;
        let unit = |t: f32| f32_to_u8_clamped(round((t + m) * 255.0));
        Color::rgba(
            unit(r),
            unit(g),
            unit(b),
            f32_to_u8_clamped(round(self.a.clamp(0.0, 1.0) * 255.0)),
        )
    }
}

/// A colour written as hex, from [`Color::hex`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hex(Color);

impl fmt::Display for Hex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Color { r, g, b, a } = self.0;
        write!(f, "#{r:02x}{g:02x}{b:02x}")?;
        if a < 255 {
            write!(f, "{a:02x}")?;
        }
        Ok(())
    }
}

fn lerp_u8(from: u8, to: u8, t: f32) -> u8 {
    let t = if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) };
    let v = f32::from(from) + (f32::from(to) - f32::from(from)) * t;
    f32_to_u8_clamped(round(v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn hsv_round_trips_every_primary_and_grey() {
        for color in [
            Color::rgb(255, 0, 0),
            Color::rgb(0, 255, 0),
            Color::rgb(0, 0, 255),
            Color::rgb(255, 255, 0),
            Color::rgb(12, 200, 99),
            Color::rgb(128, 128, 128),
            Color::rgba(0, 0, 0, 40),
        ] {
            assert_eq!(color.to_hsv().to_color(), color);
        }
    }

    #[test]
    fn hsv_reads_the_usual_way() {
        let hsv = Color::rgb(0, 255, 255).to_hsv();
        assert!((hsv.h - 180.0).abs() < 1e-3 && hsv.s == 1.0 && hsv.v == 1.0);
        assert_eq!(
            Hsv::new(360.0, 1.0, 1.0, 1.0).to_color(),
            Color::rgb(255, 0, 0)
        );
        assert_eq!(
            Hsv::new(-120.0, 1.0, 1.0, 1.0).to_color(),
            Color::rgb(0, 0, 255)
        );
    }

    #[test]
    fn hex_reads_and_writes() {
        assert_eq!(Color::from_hex("#ff8000"), Some(Color::rgb(255, 128, 0)));
        assert_eq!(Color::from_hex("f80"), Some(Color::rgb(255, 136, 0)));
        assert_eq!(
            Color::from_hex(" #11223344 "),
            Some(Color::rgba(17, 34, 51, 68))
        );
        assert_eq!(Color::from_hex("#12345"), None);
        assert_eq!(Color::from_hex("#gg0000"), None);
        assert_eq!(Color::from_hex("#\u{e9}e9e9"), None, "not ascii");
        assert_eq!(Color::rgb(255, 128, 0).hex().to_string(), "#ff8000");
        assert_eq!(Color::rgba(1, 2, 3, 4).hex().to_string(), "#01020304");
    }
}
