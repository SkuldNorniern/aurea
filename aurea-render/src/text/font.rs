//! Fonts and what measuring text in one gives back.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// A font to draw or measure text in: family, size, weight, style, and any feature or axis
/// settings.
///
/// ```
/// use aurea_render::{Font, FontWeight};
///
/// let font = Font::new("Sans", 16.0)
///     .weight(FontWeight::Bold)
///     .feature("tnum", 1);
/// assert_eq!(font.weight, FontWeight::Bold);
/// assert_eq!((font.features[0].tag, font.features[0].value), (*b"tnum", 1));
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[must_use]
pub struct Font {
    /// Family name. Empty for the default family.
    pub family: String,
    /// Size in pixels.
    pub size: f32,
    /// Weight.
    pub weight: FontWeight,
    /// Upright or italic.
    pub style: FontStyle,
    /// OpenType features turned on or off, over the font's defaults.
    pub features: Vec<FontFeature>,
    /// Positions on a variable font's axes; axes left out stay at their defaults, and a font
    /// without the axis ignores it.
    pub variations: Vec<FontVariation>,
    /// Set top to bottom, glyphs upright, as CJK text is written in columns.
    pub vertical: bool,
    /// Whether a bold its family lacks may be made by widening the outlines. On by default.
    pub synthetic_bold: bool,
}

/// An OpenType feature setting, such as `liga` off or `ss01` on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FontFeature {
    /// Four-byte OpenType feature tag.
    pub tag: [u8; 4],
    /// 0 turns it off, 1 on; some features pick an alternate by number.
    pub value: u32,
}

/// A position on a variable font's axis, such as `wght` 650.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontVariation {
    /// Four-byte axis tag.
    pub tag: [u8; 4],
    /// In the axis's own units: weight 100 to 900, width in percent.
    pub value: f32,
}

fn tag(name: &str) -> [u8; 4] {
    let mut out = *b"    ";
    for (o, b) in out.iter_mut().zip(name.bytes()) {
        *o = b;
    }
    out
}

impl Font {
    /// An upright, normal-weight font of `family` at `size` pixels. An empty `family` draws in
    /// the default one, see [`fonts::set_default_family`](super::fonts::set_default_family).
    pub fn new(family: &str, size: f32) -> Self {
        Self {
            family: family.to_string(),
            size,
            weight: FontWeight::Normal,
            style: FontStyle::Normal,
            features: Vec::new(),
            variations: Vec::new(),
            vertical: false,
            synthetic_bold: true,
        }
    }

    /// Monospace at `size` pixels, for logs and terminals: Consolas on Windows, Menlo on Apple
    /// systems, Droid Sans Mono on Android, DejaVu Sans Mono elsewhere.
    ///
    /// ```
    /// use aurea_render::{Font, FontWeight};
    ///
    /// let font = Font::monospace(13.0);
    /// assert_eq!(font.size, 13.0);
    /// assert_eq!(font.weight, FontWeight::Normal);
    /// ```
    pub fn monospace(size: f32) -> Self {
        let family = if cfg!(windows) {
            "Consolas"
        } else if cfg!(any(target_os = "macos", target_os = "ios")) {
            "Menlo"
        } else if cfg!(target_os = "android") {
            "Droid Sans Mono"
        } else {
            "DejaVu Sans Mono"
        };
        Self::new(family, size)
    }

    /// With OpenType feature `name` set to `value`, e.g. `("liga", 0)` for no ligatures or
    /// `("tnum", 1)` for figures of equal width. Setting a feature again replaces its value.
    pub fn feature(mut self, name: &str, value: u32) -> Self {
        let tag = tag(name);
        self.features.retain(|f| f.tag != tag);
        self.features.push(FontFeature { tag, value });
        self
    }

    /// Old name of [`feature`](Self::feature).
    #[deprecated(since = "0.2.0", note = "use `feature`")]
    pub fn with_feature(self, name: &str, value: u32) -> Self {
        self.feature(name, value)
    }

    /// With variable axis `name` at `value`, e.g. `("wght", 650.0)`. Setting an axis again
    /// replaces its value. Fonts without the axis ignore it. A font that sets its own `wght` is
    /// never made bold by widening its outlines; see
    /// [`synthetic_bold(false)`](Self::synthetic_bold).
    ///
    /// ```
    /// use aurea_render::Font;
    ///
    /// let font = Font::new("Tuffy", 14.0)
    ///     .variation("wght", 650.0)
    ///     .variation("wght", 300.0);
    /// assert_eq!(font.variations.len(), 1);
    /// assert_eq!(font.variations[0].value, 300.0);
    /// ```
    pub fn variation(mut self, name: &str, value: f32) -> Self {
        let tag = tag(name);
        self.variations.retain(|v| v.tag != tag);
        self.variations.push(FontVariation { tag, value });
        self
    }

    /// Old name of [`variation`](Self::variation).
    #[deprecated(since = "0.2.0", note = "use `variation`")]
    pub fn with_variation(self, name: &str, value: f32) -> Self {
        self.variation(name, value)
    }

    /// Whether a bold the family lacks may be made by widening the outlines. `false` draws the
    /// regular face at bold weight, as a pixel font or a face drawn for one weight wants. Not
    /// for the family at large, see [`fonts::set_synthetic_bold`](super::fonts::set_synthetic_bold).
    ///
    /// ```
    /// use aurea_render::{Font, FontWeight};
    ///
    /// let font = Font::new("My Pixel Font", 16.0)
    ///     .weight(FontWeight::Bold)
    ///     .synthetic_bold(false);
    /// assert_eq!(font.weight, FontWeight::Bold);
    /// assert!(!font.synthetic_bold);
    /// ```
    pub fn synthetic_bold(mut self, allowed: bool) -> Self {
        self.synthetic_bold = allowed;
        self
    }

    /// Old name of `synthetic_bold(false)`.
    #[deprecated(since = "0.2.0", note = "use `synthetic_bold(false)`")]
    pub fn without_synthetic_bold(self) -> Self {
        self.synthetic_bold(false)
    }

    /// Old name of [`synthetic_bold`](Self::synthetic_bold).
    #[deprecated(since = "0.2.0", note = "use `synthetic_bold`")]
    pub fn with_synthetic_bold(self, allowed: bool) -> Self {
        self.synthetic_bold(allowed)
    }

    /// Sets the family name; empty draws in the default family.
    pub fn family(mut self, family: &str) -> Self {
        self.family = family.to_string();
        self
    }

    /// Old name of [`family`](Self::family).
    #[deprecated(since = "0.2.0", note = "use `family`")]
    pub fn with_family(self, family: &str) -> Self {
        self.family(family)
    }

    /// Sets the size in pixels.
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// Old name of [`size`](Self::size).
    #[deprecated(since = "0.2.0", note = "use `size`")]
    pub fn with_size(self, size: f32) -> Self {
        self.size(size)
    }

    /// Sets whether text runs down columns, top to bottom, instead of along lines.
    pub fn vertical(mut self, vertical: bool) -> Self {
        self.vertical = vertical;
        self
    }

    /// Old name of [`vertical`](Self::vertical).
    #[deprecated(since = "0.2.0", note = "use `vertical`")]
    pub fn with_vertical(self, vertical: bool) -> Self {
        self.vertical(vertical)
    }

    /// Sets the weight.
    pub fn weight(mut self, weight: FontWeight) -> Self {
        self.weight = weight;
        self
    }

    /// Old name of [`weight`](Self::weight).
    #[deprecated(since = "0.2.0", note = "use `weight`")]
    pub fn with_weight(self, weight: FontWeight) -> Self {
        self.weight(weight)
    }

    /// Sets the style.
    pub fn style(mut self, style: FontStyle) -> Self {
        self.style = style;
        self
    }

    /// Old name of [`style`](Self::style).
    #[deprecated(since = "0.2.0", note = "use `style`")]
    pub fn with_style(self, style: FontStyle) -> Self {
        self.style(style)
    }
}

/// Font weight.
///
/// ```
/// use aurea_render::FontWeight;
///
/// assert_eq!(FontWeight::from_number(400), FontWeight::Normal);
/// assert_eq!(FontWeight::from_number(600).number(), 600);
/// assert_eq!(FontWeight::from_number(0).number(), 1);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FontWeight {
    /// Weight 400.
    Normal,
    /// Weight 700.
    Bold,
    /// Any other CSS weight. Build it with [`from_number`](Self::from_number), which keeps 400
    /// and 700 as `Normal` and `Bold`.
    Number(u16),
}

impl FontWeight {
    /// A CSS weight. 400 is `Normal` and 700 is `Bold`. Other values stay `Number`, with 0 read
    /// as 1 and anything past 1000 as 1000.
    pub const fn from_number(value: u16) -> Self {
        match value {
            400 => Self::Normal,
            700 => Self::Bold,
            0 => Self::Number(1),
            1001.. => Self::Number(1000),
            n => Self::Number(n),
        }
    }

    /// The CSS weight, 1 to 1000: 400 for `Normal`, 700 for `Bold`.
    pub const fn number(self) -> u16 {
        match self {
            Self::Normal => 400,
            Self::Bold => 700,
            Self::Number(0) => 1,
            Self::Number(1001..) => 1000,
            Self::Number(n) => n,
        }
    }
}

/// Font style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FontStyle {
    /// Upright.
    Normal,
    /// Slanted.
    Italic,
}

/// Size of a run of text, from
/// [`measure_text`](crate::measure_text).
/// For vertical text, `width` is the column's width (the font size) and `height` its length.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextMetrics {
    /// Width of the text.
    pub width: f32,
    /// Line height: ascent plus descent.
    pub height: f32,
    /// Distance above the baseline.
    pub ascent: f32,
    /// Distance below the baseline.
    pub descent: f32,
    /// Advance along the line, the same as `width` for horizontal text.
    pub advance: f32,
}

impl TextMetrics {
    /// Metrics of `width` by `height` with the given `ascent` and `descent`, and an advance of
    /// `width`.
    pub const fn new(width: f32, height: f32, ascent: f32, descent: f32) -> Self {
        Self {
            width,
            height,
            ascent,
            descent,
            advance: width,
        }
    }

    /// Sets the width.
    #[must_use]
    pub const fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// Sets the line height.
    #[must_use]
    pub const fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    /// Sets the advance along the line.
    #[must_use]
    pub const fn advance(mut self, advance: f32) -> Self {
        self.advance = advance;
        self
    }
}

/// A font's own metrics at its size, in pixels, as terminals and editors size rows and draw
/// underlines by.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FontMetrics {
    /// Distance above the baseline, as text is measured with.
    pub ascent: f32,
    /// Distance below the baseline, positive.
    pub descent: f32,
    /// Extra room the face asks for between lines.
    pub line_gap: f32,
    /// Height of capital letters, when the face says.
    pub cap_height: Option<f32>,
    /// Height of lowercase x, when the face says.
    pub x_height: Option<f32>,
    /// Where an underline's top sits below the baseline.
    pub underline_offset: f32,
    /// How thick an underline is.
    pub underline_thickness: f32,
    /// Whether every glyph has the same advance.
    pub monospace: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_weights_keep_aliases_and_bound_native_values() {
        assert_eq!(FontWeight::from_number(400), FontWeight::Normal);
        assert_eq!(FontWeight::from_number(700), FontWeight::Bold);
        assert_eq!(FontWeight::from_number(350).number(), 350);
        assert_eq!(FontWeight::Number(0).number(), 1);
        assert_eq!(FontWeight::Number(u16::MAX).number(), 1000);
        assert_eq!(
            Font::new("Sans", 16.0)
                .weight(FontWeight::from_number(600))
                .weight
                .number(),
            600
        );
    }
}
