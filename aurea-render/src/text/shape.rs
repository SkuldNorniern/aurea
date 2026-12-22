//! Shaping: text to positioned glyphs.

use alloc::vec::Vec;
use core::ops::Range;

use aurea_unicode::bidi::{self, Bidi, Class, class};
use aurea_unicode::emoji::pictographic;
use harfrust::{Buffer, Direction, Feature, ShapeOptions, ShaperFont, Tag, shape};

use crate::text::glyph::FaceId;
use crate::text::platform::{FontRef, PlatformTextRasterizer};
use aurea_foundation::{AureaError, AureaResult};

/// One positioned glyph of [`ShapedText`], in pixels at the text's size.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ShapedGlyph {
    /// The face that draws it.
    pub face: FaceId,
    /// The glyph id in that face.
    pub id: u16,
    /// Byte offset in the text of the first character the glyph draws.
    pub cluster: usize,
    /// How far the pen moves after it: right, or down in vertical text.
    pub advance: f32,
    /// Where it sits from the pen, right and down positive.
    pub offset_x: f32,
    /// Vertical offset from the pen.
    pub offset_y: f32,
    /// Whether it is in a right-to-left run.
    pub rtl: bool,
}

/// A line of text as glyphs in visual order, left to right (top to bottom when vertical), with its
/// metrics. Get one from [`TextRenderer::shape`](crate::text::TextRenderer::shape).
///
/// ```
/// use aurea_render::text::{TextRenderer, font::Font};
///
/// let renderer = TextRenderer::new();
/// let font = Font::new("", 16.0);
/// let shaped = renderer.shape("abc", (&font).into())?;
/// assert_eq!(shaped.pen_positions().count(), 3);
/// assert_eq!(shaped.caret_x(0), 0.0);
/// assert_eq!(shaped.hit(0.0), 0);
/// assert_eq!(shaped.selection_spans(0..3).len(), 1);
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ShapedText {
    /// Glyphs in visual order.
    pub glyphs: Vec<ShapedGlyph>,
    /// Total advance, along the line.
    pub width: f32,
    /// The requested face's ascent and descent, which set the line height.
    pub ascent: f32,
    /// Descent of the requested face.
    pub descent: f32,
    /// The tallest reach of any face drawn, so no glyph is cut off.
    pub ink_ascent: f32,
    /// Deepest reach of any face drawn, below the baseline.
    pub ink_descent: f32,
    /// Size of the text in pixels.
    pub size: f32,
    /// Length of the text in bytes.
    pub len: usize,
    /// Set top to bottom.
    pub vertical: bool,
}

impl ShapedText {
    /// Each glyph with its pen position along the line, in visual order.
    pub fn pen_positions(&self) -> impl Iterator<Item = (f32, &ShapedGlyph)> {
        self.glyphs.iter().scan(0.0, |pen, g| {
            let at = *pen;
            *pen += g.advance;
            Some((at, g))
        })
    }

    /// A copy with `spacing` added after each cluster but the last, so measuring, carets, hits and
    /// selections all see it.
    pub(crate) fn tracked(&self, spacing: f32) -> ShapedText {
        let mut out = self.clone();
        let n = out.glyphs.len();
        for i in 0..n.saturating_sub(1) {
            if out.glyphs[i].cluster != out.glyphs[i + 1].cluster {
                out.glyphs[i].advance += spacing;
            }
        }
        out.width = out.glyphs.iter().map(|g| g.advance).sum();
        out
    }

    /// Where the caret goes before the character at byte `index` (or at the end for `index ==
    /// len`), from the line's left edge.
    pub fn caret_x(&self, index: usize) -> f32 {
        let Some(cluster) = self
            .glyphs
            .iter()
            .map(|g| g.cluster)
            .filter(|&c| c <= index)
            .max()
        else {
            return if self.glyphs.first().is_some_and(|g| g.rtl) {
                self.width
            } else {
                0.0
            };
        };
        let next = self.next_cluster(cluster);
        let (left, right, rtl) = self.cluster_span(cluster);
        let fraction = if next > cluster {
            (index.min(next) - cluster) as f32 / (next - cluster) as f32
        } else {
            0.0
        };
        if rtl {
            right - (right - left) * fraction
        } else {
            left + (right - left) * fraction
        }
    }

    /// The byte index whose caret is nearest `x`, from the line's left edge: the start of the
    /// cluster under `x`, or of the one after it when `x` is past the cluster's middle (in its
    /// reading direction).
    pub fn hit(&self, x: f32) -> usize {
        for (at, g) in self.pen_positions() {
            if x < at + g.advance {
                let (left, right, rtl) = self.cluster_span(g.cluster);
                let before = (x < (left + right) / 2.0) != rtl;
                return if before {
                    g.cluster
                } else {
                    self.next_cluster(g.cluster)
                };
            }
        }
        match self.glyphs.last() {
            Some(g) if g.rtl => g.cluster,
            Some(_) => self.len,
            None => 0,
        }
    }

    /// Where the text in byte `range` shows, as left and right edges from the line's start: more
    /// than one span when right-to-left runs split it.
    pub fn selection_spans(&self, range: Range<usize>) -> Vec<(f32, f32)> {
        let mut spans: Vec<(f32, f32)> = Vec::new();
        for (pen, g) in self.pen_positions() {
            if !range.contains(&g.cluster) {
                continue;
            }
            let (l, r) = (pen, pen + g.advance);
            match spans.last_mut() {
                Some(last) if (last.1 - l).abs() < 0.01 => last.1 = r,
                _ => spans.push((l, r)),
            }
        }
        spans
    }

    fn next_cluster(&self, cluster: usize) -> usize {
        self.glyphs
            .iter()
            .map(|g| g.cluster)
            .filter(|&c| c > cluster)
            .min()
            .unwrap_or(self.len)
    }

    fn cluster_span(&self, cluster: usize) -> (f32, f32, bool) {
        let mut span: Option<(f32, f32, bool)> = None;
        for (at, g) in self.pen_positions().filter(|(_, g)| g.cluster == cluster) {
            let (l, r) = (at, at + g.advance);
            span = Some(match span {
                Some((sl, sr, rtl)) => (sl.min(l), sr.max(r), rtl),
                None => (l, r, g.rtl),
            });
        }
        span.unwrap_or((0.0, 0.0, false))
    }
}

fn joins_previous(ch: char) -> bool {
    matches!(ch, '\u{200C}' | '\u{200D}' | '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}')
        || class(ch) == Class::NonspacingMark
        // a Hangul vowel or final consonant goes with the syllable it spells
        || matches!(ch, '\u{1160}'..='\u{11FF}' | '\u{D7B0}'..='\u{D7FF}')
}

/// The syllable a leading consonant spells with the vowel and final consonant after it, as the
/// Unicode Standard composes them (section 3.12); `None` when they do not make a modern syllable.
fn syllable(lead: char, vowel: Option<char>, last: Option<char>) -> Option<char> {
    let l = u32::from(lead).checked_sub(0x1100).filter(|&l| l < 19)?;
    let v = u32::from(vowel?).checked_sub(0x1161).filter(|&v| v < 21)?;
    let t = last
        .and_then(|t| u32::from(t).checked_sub(0x11A7))
        .filter(|&t| (1..28).contains(&t))
        .unwrap_or(0);
    char::from_u32(0xAC00 + (l * 21 + v) * 28 + t)
}

/// Whether what is around `ch` asks for its picture: U+FE0F, as in ❤️, a keycap's U+20E3, as in
/// 1⃣, a skin tone, as in ☝🏽, or a joiner and another pictograph, as in ❤‍🔥. `joined` is whether
/// `ch` follows a joiner after a color emoji.
fn asks_for_emoji(ch: char, next: Option<char>, after: Option<char>, joined: bool) -> bool {
    match next {
        Some('\u{FE0F}' | '\u{20E3}') => true,
        Some('\u{FE0E}') => false,
        Some('\u{1F3FB}'..='\u{1F3FF}') => pictographic(ch),
        Some('\u{200D}') if after.is_some_and(pictographic) => pictographic(ch),
        _ => joined && pictographic(ch),
    }
}

fn face_pieces(
    text: &str,
    range: Range<usize>,
    font: FontRef,
    primary: FaceId,
    raster: &dyn PlatformTextRasterizer,
) -> Vec<(Range<usize>, FaceId)> {
    let mut pieces: Vec<(Range<usize>, FaceId)> = Vec::new();
    let mut chars = text[range.clone()].char_indices();
    let mut before = None;
    while let Some((i, ch)) = chars.next() {
        let at = range.start + i;
        let end = at + ch.len_utf8();
        let mut ahead = chars.clone().map(|(_, c)| c);
        let (next, after) = (ahead.next(), ahead.next());
        let whole = syllable(ch, next, after);
        // the sign in 🤷‍♂: after a joiner that follows a color emoji
        let joined = before.replace(ch) == Some('\u{200D}')
            && pieces
                .last()
                .is_some_and(|(_, face)| raster.draws_in_color(*face));
        let face = match pieces.last() {
            Some((_, face)) if joins_previous(ch) => *face,
            // a space after an emoji is the text's, not the emoji font's much wider one
            Some((_, face)) if ch.is_whitespace() && !raster.draws_in_color(*face) => *face,
            _ if asks_for_emoji(ch, next, after, joined) => {
                raster.face_for_emoji(font, primary, ch)
            }
            // U+FE0E asks for text, as in ⌚︎
            _ if next == Some('\u{FE0E}') => raster.face_for_text(font, primary, ch),
            // Hangul kept as letters, as a Mac file name: the face that has the whole syllable
            _ if whole.is_some() => raster.face_for_char(font, primary, whole.unwrap_or(ch)),
            _ => raster.face_for_char(font, primary, ch),
        };
        match pieces.last_mut() {
            Some((r, f)) if *f == face => r.end = end,
            _ => pieces.push((at..end, face)),
        }
    }
    pieces
}

/// The parts of `range` that are each in one script, in reading order. Characters that belong to
/// no script, such as spaces, digits and marks, go with the script before them.
fn script_runs(text: &str, range: Range<usize>) -> Vec<Range<usize>> {
    let mut runs: Vec<Range<usize>> = Vec::new();
    let mut current = None;
    let mut buffer = Buffer::new();
    for (i, ch) in text[range.clone()].char_indices() {
        let at = range.start + i;
        let script = script(ch, &mut buffer);
        match runs.last_mut() {
            Some(run) if script.is_none() || current.is_none() || script == current => {
                run.end = at + ch.len_utf8();
            }
            _ => runs.push(at..at + ch.len_utf8()),
        }
        current = script.or(current);
    }
    runs
}

/// The script of `ch`; `None` for a character several scripts share. Kana count as Han, as
/// Japanese words mix them.
fn script(ch: char, buffer: &mut Buffer) -> Option<Tag> {
    // the big blocks of letters, without asking the shaper
    match ch {
        'A'..='Z' | 'a'..='z' | '\u{C0}'..='\u{24F}' if ch != '×' && ch != '÷' => {
            return Some(Tag::new(b"Latn"));
        }
        '\0'..='\u{7F}' => return None,
        '\u{AC00}'..='\u{D7A3}' => return Some(Tag::new(b"Hang")),
        '\u{4E00}'..='\u{9FFF}' => return Some(Tag::new(b"Hani")),
        _ => {}
    }
    buffer.clear();
    buffer.push(ch.into(), 0);
    buffer.guess_segment_properties();
    let tag = buffer.script()?.tag();
    let kana = [Tag::new(b"Hira"), Tag::new(b"Kana")].contains(&tag);
    Some(if kana { Tag::new(b"Hani") } else { tag })
}

/// Shape `text` in `font` as one line, in the direction its first strong character reads.
/// [`TextRenderer::shape`](crate::text::TextRenderer::shape) does this and caches the result, so
/// use this only with a backend of your own, such as the one from
/// [`get_platform_rasterizer`](crate::text::get_platform_rasterizer).
///
/// ```no_run
/// use aurea_render::text::{font::Font, get_platform_rasterizer, shape_text};
///
/// let font = Font::new("Sans", 16.0);
/// let raster = get_platform_rasterizer();
/// let shaped = shape_text("Hello", (&font).into(), raster.as_ref())?;
/// assert!(!shaped.glyphs.is_empty());
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
pub fn shape_text(
    text: &str,
    font: FontRef,
    raster: &dyn PlatformTextRasterizer,
) -> AureaResult<ShapedText> {
    shape_line(text, font, None, raster)
}

pub(crate) fn shape_line(
    text: &str,
    font: FontRef,
    rtl: Option<bool>,
    raster: &dyn PlatformTextRasterizer,
) -> AureaResult<ShapedText> {
    let primary = raster.face(font)?;
    let (ascent, descent) = raster.face_metrics(primary, font.size);
    let mut shaped = ShapedText {
        glyphs: Vec::new(),
        width: 0.0,
        ascent,
        descent,
        ink_ascent: ascent,
        ink_descent: descent,
        size: font.size,
        len: text.len(),
        vertical: font.vertical,
    };
    let features: Vec<Feature> = font
        .features
        .iter()
        .map(|f| Feature::new(Tag::new(&f.tag), f.value, ..))
        .collect();
    let shaping = Shaping {
        size: font.size,
        features: &features,
        raster,
    };
    if font.vertical {
        for (range, face) in face_pieces(text, 0..text.len(), font, primary, raster) {
            shaping.piece(text, range, face, Direction::TopToBottom, &mut shaped)?;
        }
        shaped.width = shaped.glyphs.iter().map(|g| g.advance).sum();
        return Ok(shaped);
    }
    let base = rtl.map(|rtl| {
        if rtl {
            bidi::Direction::Rtl
        } else {
            bidi::Direction::Ltr
        }
    });
    let bidi = Bidi::new(text, base);
    for paragraph in bidi.paragraphs() {
        for run in bidi.visual_runs(text, paragraph.range.clone()) {
            let rtl = run.rtl();
            let run = run.range;
            let mut pieces = face_pieces(text, run, font, primary, raster);
            if rtl {
                pieces.reverse();
            }
            let direction = if rtl {
                Direction::RightToLeft
            } else {
                Direction::LeftToRight
            };
            for (range, face) in pieces {
                shaping.piece(text, range, face, direction, &mut shaped)?;
            }
        }
    }
    shaped.width = shaped.glyphs.iter().map(|g| g.advance).sum();
    Ok(shaped)
}

struct Shaping<'a> {
    size: f32,
    features: &'a [Feature],
    raster: &'a dyn PlatformTextRasterizer,
}

impl Shaping<'_> {
    /// Shapes each script of `range` by itself: the shaper takes the rules of the first script it
    /// finds for the whole buffer, and Latin's do not move Hindi vowel signs or join Hangul letters.
    fn piece(
        &self,
        text: &str,
        range: Range<usize>,
        face: FaceId,
        direction: Direction,
        shaped: &mut ShapedText,
    ) -> AureaResult<()> {
        if text[range.clone()].is_ascii() {
            return self.run(text, range, face, direction, shaped);
        }
        let mut runs = script_runs(text, range);
        if direction == Direction::RightToLeft {
            runs.reverse();
        }
        for run in runs {
            self.run(text, run, face, direction, shaped)?;
        }
        Ok(())
    }

    fn run(
        &self,
        text: &str,
        range: Range<usize>,
        face: FaceId,
        direction: Direction,
        shaped: &mut ShapedText,
    ) -> AureaResult<()> {
        let data = self.raster.face_data(face)?;
        let (a, d) = self.raster.face_metrics(face, self.size);
        shaped.ink_ascent = shaped.ink_ascent.max(a);
        shaped.ink_descent = shaped.ink_descent.max(d);
        let mut buffer = Buffer::new();
        buffer.push_str(&text[range.clone()]);
        buffer.set_direction(direction);
        buffer.guess_segment_properties();
        let shaper = ShaperFont::new(data.shaping_font());
        shape(
            &shaper,
            &mut buffer,
            ShapeOptions::new().features(self.features),
        )
        .map_err(|_| AureaError::RenderingFailed)?;
        let scale = self.size / data.units_per_em();
        // a made-bold glyph is wider by its strength, marks that advance nothing excepted
        let bold = data.synthetic().strength(self.size);
        let vertical = direction == Direction::TopToBottom;
        let deltas = if vertical {
            Vec::new()
        } else {
            let ids: Vec<u32> = buffer.glyph_infos().iter().map(|i| i.glyph_id).collect();
            data.advance_deltas(&ids)
        };
        for (i, (info, pos)) in buffer
            .glyph_infos()
            .iter()
            .zip(buffer.glyph_positions())
            .enumerate()
        {
            let advance = if vertical {
                -pos.y_advance as f32
            } else {
                pos.x_advance as f32 + deltas.get(i).copied().unwrap_or(0.0)
            };
            shaped.glyphs.push(ShapedGlyph {
                face,
                id: u16::try_from(info.glyph_id).unwrap_or(0),
                cluster: range.start + info.cluster as usize,
                advance: if advance == 0.0 {
                    0.0
                } else {
                    advance * scale + bold
                },
                offset_x: pos.x_offset as f32 * scale,
                offset_y: -(pos.y_offset as f32) * scale,
                rtl: direction == Direction::RightToLeft,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::sync::Arc;

    use super::*;
    use crate::text::font::Font;
    use crate::text::glyph::{FaceData, Synthetic};
    use crate::text::platform::SubpixelGlyph;

    fn glyph(cluster: usize, advance: f32, rtl: bool) -> ShapedGlyph {
        ShapedGlyph {
            face: FaceId(0),
            id: 1,
            cluster,
            advance,
            offset_x: 0.0,
            offset_y: 0.0,
            rtl,
        }
    }

    fn line(glyphs: Vec<ShapedGlyph>, len: usize) -> ShapedText {
        let width = glyphs.iter().map(|g| g.advance).sum();
        ShapedText {
            glyphs,
            width,
            ascent: 10.0,
            descent: 3.0,
            ink_ascent: 10.0,
            ink_descent: 3.0,
            size: 12.0,
            len,
            vertical: false,
        }
    }

    #[test]
    fn carets_and_hits_follow_clusters() {
        let t = line(
            vec![
                glyph(0, 10.0, false),
                glyph(1, 10.0, false),
                glyph(2, 10.0, false),
            ],
            3,
        );
        assert_eq!([0, 1, 2, 3].map(|i| t.caret_x(i)), [0.0, 10.0, 20.0, 30.0]);
        assert_eq!([2.0, 6.0, 25.0, 40.0].map(|x| t.hit(x)), [0, 1, 3, 3]);
    }

    #[test]
    fn hangul_letters_compose_into_their_syllable() {
        let (h, a, n) = ('\u{1112}', '\u{1161}', '\u{11AB}');
        assert_eq!(syllable(h, Some(a), Some(n)), Some('한'));
        assert_eq!(
            syllable(h, Some(a), Some('x')),
            Some('하'),
            "no final consonant"
        );
        assert_eq!(syllable(h, Some('x'), None), None, "no vowel");
        assert_eq!(syllable('a', Some(a), None), None);
    }

    #[test]
    fn a_skin_tone_or_a_joiner_asks_for_the_emoji() {
        let (zwj, tone) = ('\u{200D}', '\u{1F3FD}');
        assert!(asks_for_emoji('☝', Some(tone), None, false));
        assert!(asks_for_emoji('❤', Some(zwj), Some('🔥'), false));
        assert!(asks_for_emoji('♂', None, None, true));
        assert!(!asks_for_emoji('☝', None, None, false), "alone it is text");
        assert!(
            !asks_for_emoji('♂', None, None, false),
            "a joiner after a letter"
        );
        assert!(!asks_for_emoji('❤', Some(zwj), Some('a'), false));
        assert!(
            !asks_for_emoji('1', Some(tone), None, false),
            "not a pictograph"
        );
        assert!(
            !asks_for_emoji('☝', Some('\u{FE0E}'), None, true),
            "text asked for"
        );
    }

    #[test]
    fn a_line_is_split_where_its_script_changes() {
        let runs = |text: &str| -> Vec<String> {
            let runs = script_runs(text, 0..text.len());
            runs.into_iter().map(|run| text[run].into()).collect()
        };
        assert_eq!(runs("(1) a\u{301}, 한글 2"), ["(1) a\u{301}, ", "한글 2"]);
        assert_eq!(runs("hi हिन्दी"), ["hi ", "हिन्दी"]);
        assert_eq!(runs("日本のテスト"), ["日本のテスト"], "Japanese is one");
        assert!(runs("").is_empty());
    }

    /// One face for everything.
    struct OneFace(Arc<FaceData>);

    impl PlatformTextRasterizer for OneFace {
        fn face(&self, _: FontRef) -> AureaResult<FaceId> {
            Ok(FaceId(0))
        }

        fn face_for_char(&self, _: FontRef, primary: FaceId, _: char) -> FaceId {
            primary
        }

        fn face_data(&self, _: FaceId) -> AureaResult<Arc<FaceData>> {
            Ok(self.0.clone())
        }

        fn face_metrics(&self, _: FaceId, size: f32) -> (f32, f32) {
            (size, 0.0)
        }

        fn rasterize_subpixel(&self, _: FaceId, _: u16, _: f32) -> AureaResult<Arc<SubpixelGlyph>> {
            Err(AureaError::RenderingFailed)
        }

        fn system_families(&self) -> Vec<String> {
            Vec::new()
        }
    }

    /// Tuffy with `chars` alone, in order, as the glyphs from 1, and without its own shaping rules
    /// (`morx`), which would go before the script's.
    fn font_of(chars: &[char]) -> OneFace {
        font_made(chars, Synthetic::NONE)
    }

    fn font_made(chars: &[char], synthetic: Synthetic) -> OneFace {
        let mut font = include_bytes!("../../fonts/Tuffy.ttf").to_vec();
        // one full Unicode subtable, in format 12, with a group for each
        let count = u32::try_from(chars.len()).expect("few");
        let mut cmap = vec![1, 0x0003_000A, 12, 12 << 16, 16 + 12 * count, 0, count];
        for (glyph, &ch) in (1..).zip(chars) {
            cmap.extend([ch.into(), ch.into(), glyph]);
        }
        let (tags, _) = font.as_chunks::<4>();
        let table = |name| tags.iter().position(|tag| tag == name).expect("table") * 4;
        let (at, rules) = (table(b"cmap"), table(b"morx"));
        font[rules..rules + 4].copy_from_slice(b"mory");
        font.resize(font.len().next_multiple_of(4), 0);
        let start = u32::try_from(font.len()).expect("small");
        font.extend(cmap.into_iter().flat_map(u32::to_be_bytes));
        let len = u32::try_from(font.len()).expect("small") - start;
        font[at + 8..at + 12].copy_from_slice(&start.to_be_bytes());
        font[at + 12..at + 16].copy_from_slice(&len.to_be_bytes());
        OneFace(Arc::new(
            FaceData::new(Arc::new(font), 0, &[])
                .expect("a font")
                .with_synthetic(synthetic),
        ))
    }

    #[test]
    fn hangul_letters_join_after_latin_too() {
        let raster = font_of(&['a', '\u{1112}', '\u{1161}', '\u{11AB}', '한']);
        let font = Font::new("", 20.0);
        let glyphs = |text| -> Vec<(u16, usize)> {
            let shaped = shape_text(text, (&font).into(), &raster).expect("shaped");
            shaped.glyphs.iter().map(|g| (g.id, g.cluster)).collect()
        };
        assert_eq!(glyphs("\u{1112}\u{1161}\u{11AB}"), [(5, 0)]);
        assert_eq!(glyphs("a\u{1112}\u{1161}\u{11AB}"), [(1, 0), (5, 1)]);
    }

    #[test]
    fn a_ligature_splits_its_width_between_its_characters() {
        let t = line(vec![glyph(0, 30.0, false), glyph(3, 10.0, false)], 4);
        assert_eq!([0, 1, 2, 3].map(|i| t.caret_x(i)), [0.0, 10.0, 20.0, 30.0]);
    }

    #[test]
    fn right_to_left_runs_read_from_the_right() {
        let t = line(vec![glyph(2, 10.0, true), glyph(0, 10.0, true)], 4);
        assert_eq!(t.caret_x(0), 20.0);
        assert_eq!(t.caret_x(2), 10.0);
        assert_eq!(t.hit(2.0), 4);
        assert_eq!(t.hit(18.0), 0);
    }

    #[test]
    fn a_made_bold_glyph_is_a_24th_of_the_em_wider() {
        let font = Font::new("", 24.0);
        let width = |synthetic| {
            let raster = font_made(&['a', 'b'], synthetic);
            let shaped = shape_text("ab", (&font).into(), &raster).expect("shaped");
            let sum: f32 = shaped.glyphs.iter().map(|g| g.advance).sum();
            assert_eq!(shaped.width, sum, "the width is what the glyphs advance");
            shaped.width
        };
        let (plain, bold) = (width(Synthetic::NONE), width(Synthetic::new(true, false)));
        let raster = font_of(&['a', 'b']);
        let shaped = shape_text("ab", (&font).into(), &raster).expect("shaped");
        let advancing = shaped.glyphs.iter().filter(|g| g.advance > 0.0).count() as f32;
        assert!(advancing >= 1.0);
        assert!(
            (bold - plain - advancing).abs() < 1e-4,
            "{plain} then {bold}"
        );
        assert_eq!(
            width(Synthetic::new(false, true)),
            plain,
            "a slant is no wider"
        );
    }
}
