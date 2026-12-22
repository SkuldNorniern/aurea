//! Line and decoration metrics of the default instance, scaled to a pixel size.

use crate::font::Font;

/// A face's metrics at one size. Distances are in pixels, y up from the baseline.
///
/// Made by [`Font::metrics`](crate::Font::metrics).
///
/// ```
/// use aurea_font::Font;
///
/// fn line_height(font: &Font) -> f32 {
///     let m = font.metrics(16.0);
///     // descent is negative, so subtracting it adds the space below the baseline
///     m.ascent - m.descent + m.leading
/// }
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Metrics {
    /// Design units per em.
    pub units_per_em: u16,
    /// Distance from the baseline to the top of the line.
    pub ascent: f32,
    /// Distance from the baseline to the bottom of the line, negative below it.
    pub descent: f32,
    /// Extra space between lines.
    pub leading: f32,
    /// Height of flat capitals, when the face says.
    pub cap_height: Option<f32>,
    /// Height of flat lowercase letters, when the face says.
    pub x_height: Option<f32>,
    /// Underline offset (top of the stroke) and thickness, when the face says.
    pub underline: Option<Decoration>,
    /// Strikeout offset and thickness, when the face says.
    pub strikeout: Option<Decoration>,
    /// Whether every glyph has the same advance.
    pub is_monospace: bool,
}

/// A line drawn across text.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Decoration {
    /// Distance from the baseline, negative below it.
    pub offset: f32,
    /// Thickness.
    pub thickness: f32,
}

impl Font<'_> {
    /// The metrics at `size` pixels per em. Line metrics come from `OS/2` or `hhea`, see the
    /// fields. A face without a usable `head` gives zero distances.
    pub fn metrics(&self, size: f32) -> Metrics {
        let units_per_em = self.head().map_or(0, |head| head.units_per_em());
        let scale = if units_per_em == 0 {
            0.0
        } else {
            size / f32::from(units_per_em)
        };
        let px = |v: i16| f32::from(v) * scale;
        let os2 = self.os2();
        let hhea = self.hhea().map(|h| h.line());
        let [ascent, descent, leading] = match (os2, hhea) {
            (Some(os2), _) if os2.use_typo_metrics() => os2.typo(),
            (_, Some(line)) if line[0] != 0 || line[1] != 0 => line,
            (Some(os2), _) if os2.typo()[..2] != [0, 0] => os2.typo(),
            // the hhea line gap stays, as in FreeType
            (Some(os2), line) => {
                let [up, down] = os2.win().map(|v| i16::try_from(v).unwrap_or(i16::MAX));
                [up, -down, line.map_or(0, |l| l[2])]
            }
            (None, line) => line.unwrap_or_default(),
        };
        let post = self.post();
        let decoration = |[offset, thickness]: [i16; 2]| {
            (thickness != 0).then(|| Decoration {
                offset: px(offset),
                thickness: px(thickness),
            })
        };
        Metrics {
            units_per_em,
            ascent: px(ascent),
            descent: px(descent),
            leading: px(leading),
            cap_height: os2.and_then(|o| o.cap_height()).map(px),
            x_height: os2.and_then(|o| o.x_height()).map(px),
            underline: post.and_then(|p| decoration(p.underline())),
            strikeout: os2.and_then(|o| {
                let [thickness, offset] = o.strikeout();
                decoration([offset, thickness])
            }),
            is_monospace: post.is_some_and(|p| p.is_fixed_pitch()),
        }
    }

    /// The advance of `glyph` in pixels at `size`, for the default instance. `None` without `head`
    /// and `hmtx`, or when the font gives no units per em.
    ///
    /// ```
    /// use aurea_font::Font;
    ///
    /// fn width_of_a(font: &Font, glyph: u16) -> Option<f32> {
    ///     font.advance(glyph, 16.0)
    /// }
    /// ```
    pub fn advance(&self, glyph: u16, size: f32) -> Option<f32> {
        let units = self.head()?.units_per_em();
        let advance = self.hmtx()?.advance(glyph)?;
        (units != 0).then(|| f32::from(advance) * size / f32::from(units))
    }
}

#[cfg(test)]
mod tests {
    use crate::{Decoration, Font, samples};
    use skrifa::instance::{LocationRef, Size};
    use skrifa::metrics::Decoration as SkrifaDecoration;
    use skrifa::{FontRef, GlyphId, MetadataProvider};
    use std::format;

    const SIZES: [f32; 3] = [12.0, 16.0, 37.5];

    /// Equal up to rounding: skrifa scales CFF faces in 16.16 fixed point, ours in float.
    fn close(x: f32, y: f32, what: &str) {
        assert!((x - y).abs() <= 1e-3 + y.abs() * 1e-5, "{what}: {x} vs {y}");
    }

    fn lines_match(name: &str, ours: &Font, theirs: &FontRef, size: f32) {
        let a = ours.metrics(size);
        let b = theirs.metrics(Size::new(size), LocationRef::default());
        assert_eq!(a.units_per_em, b.units_per_em, "{name} units");
        close(a.ascent, b.ascent, &format!("{name} ascent"));
        close(a.descent, b.descent, &format!("{name} descent"));
        close(a.leading, b.leading, &format!("{name} leading"));
        assert_eq!(a.cap_height, b.cap_height, "{name} cap");
        assert_eq!(a.x_height, b.x_height, "{name} x");
        assert_eq!(a.is_monospace, b.is_monospace, "{name} mono");
        let ours = |d: Option<Decoration>| d.map(|d| (d.offset, d.thickness));
        // A zero-thickness line is no line: skrifa reports it, ours gives None.
        let theirs = |d: Option<SkrifaDecoration>| {
            d.filter(|d| d.thickness != 0.0)
                .map(|d| (d.offset, d.thickness))
        };
        assert_eq!(ours(a.underline), theirs(b.underline), "{name} underline");
        assert_eq!(ours(a.strikeout), theirs(b.strikeout), "{name} strikeout");
    }

    fn advances_match(name: &str, ours: &Font, theirs: &FontRef, size: f32) {
        let glyphs = theirs.glyph_metrics(Size::new(size), LocationRef::default());
        for g in 0..ours.maxp().expect("maxp").glyph_count() {
            let want = glyphs.advance_width(GlyphId::new(u32::from(g)));
            match (ours.advance(g, size), want) {
                (Some(got), Some(want)) => close(got, want, name),
                (got, want) => assert_eq!(got, want, "{name} glyph {g}"),
            }
        }
    }

    #[test]
    fn metrics_and_advances_match_skrifa() {
        samples::each_face(|name, bytes, index| {
            let ours = Font::from_index(bytes, index).expect("face");
            // skrifa doesn't read `bhed`, so a face without `head` has no scale there
            if !ours.has_table(*b"head") {
                assert!(
                    ours.head().is_some_and(|h| h.units_per_em() != 0),
                    "{name} bhed"
                );
                return;
            }
            let theirs = FontRef::from_index(bytes, index).expect("face");
            for size in SIZES {
                lines_match(name, &ours, &theirs, size);
                advances_match(name, &ours, &theirs, size);
            }
        });
    }
}
