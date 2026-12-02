//! A face's weight, width and style, from `OS/2`, else the `head` style bits.

use crate::font::Font;

/// Upright, italic or oblique.
///
/// ```
/// use aurea_font::{Font, Style};
///
/// fn is_slanted(font: &Font) -> bool {
///     match font.attributes().style {
///         Style::Normal => false,
///         Style::Italic | Style::Oblique => true,
///     }
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// Upright.
    Normal,
    /// Drawn italic.
    Italic,
    /// A slanted upright.
    Oblique,
}

/// Weight, width and style, from [`Font::attributes`](crate::Font::attributes).
///
/// ```
/// use aurea_font::Font;
///
/// fn is_bold(font: &Font) -> bool {
///     font.attributes().weight >= 600.0
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Attributes {
    /// 1 to 1000: 400 regular, 700 bold.
    pub weight: f32,
    /// Width as a ratio of normal: 0.5 ultra condensed to 2.0 ultra expanded.
    pub width: f32,
    /// Upright, italic or oblique.
    pub style: Style,
}

/// Width class 1 to 9 as a ratio of normal.
const WIDTHS: [f32; 9] = [0.5, 0.625, 0.75, 0.875, 1.0, 1.125, 1.25, 1.5, 2.0];

/// `head` style bits.
const BOLD: u16 = 1;
const ITALIC: u16 = 2;

impl Font<'_> {
    /// The face's weight, width and style. Reads `OS/2`, and the `head` style bits when there is
    /// no `OS/2`.
    pub fn attributes(&self) -> Attributes {
        if let Some(os2) = self.os2() {
            let class = usize::from(os2.width_class());
            return Attributes {
                weight: f32::from(os2.weight_class()),
                width: class
                    .checked_sub(1)
                    .and_then(|i| WIDTHS.get(i))
                    .copied()
                    .unwrap_or(1.0),
                style: if os2.is_italic() {
                    Style::Italic
                } else if os2.is_oblique() {
                    Style::Oblique
                } else {
                    Style::Normal
                },
            };
        }
        let bits = self.head().map_or(0, |head| head.mac_style());
        Attributes {
            weight: if bits & BOLD != 0 { 700.0 } else { 400.0 },
            width: 1.0,
            style: if bits & ITALIC != 0 {
                Style::Italic
            } else {
                Style::Normal
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Style;
    use crate::{Font, samples};
    use skrifa::MetadataProvider;
    use skrifa::attribute::Style as SkrifaStyle;
    use skrifa::raw::TableProvider;
    use std::vec::Vec;

    #[test]
    fn attributes_axes_and_pitch_match_skrifa() {
        samples::each_face(|name, bytes, index| {
            let ours = Font::from_index(bytes, index).expect("face");
            let theirs = skrifa::FontRef::from_index(bytes, index).expect("face");
            let a = ours.attributes();
            let b = theirs.attributes();
            assert_eq!(a.weight, b.weight.value(), "{name} weight");
            assert_eq!(a.width, b.stretch.ratio(), "{name} width");
            let style = match b.style {
                SkrifaStyle::Normal => Style::Normal,
                SkrifaStyle::Italic => Style::Italic,
                SkrifaStyle::Oblique(_) => Style::Oblique,
            };
            assert_eq!(a.style, style, "{name} style");
            let axes: Vec<_> = ours
                .fvar()
                .map(|f| f.axes().map(|a| (a.tag, a.min, a.default, a.max)).collect())
                .unwrap_or_default();
            let want: Vec<_> = theirs
                .axes()
                .iter()
                .map(|a| {
                    (
                        a.tag().to_be_bytes(),
                        a.min_value(),
                        a.default_value(),
                        a.max_value(),
                    )
                })
                .collect();
            assert_eq!(axes, want, "{name} axes");
            assert_eq!(
                ours.post().is_some_and(|p| p.is_fixed_pitch()),
                theirs.post().is_ok_and(|p| p.is_fixed_pitch() != 0),
                "{name} pitch"
            );
            assert_eq!(
                ours.os2().map(|o| o.panose()),
                theirs
                    .os2()
                    .ok()
                    .and_then(|o| o.panose_10().try_into().ok()),
                "{name} panose"
            );
        });
    }
}
