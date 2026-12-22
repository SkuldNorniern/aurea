//! Laying text out in lines: hard breaks, wrapping at Unicode line break opportunities, alignment,
//! and the carets, hit tests and selection highlights an editor needs.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::mem::size_of;
use core::ops::Range;

use aurea_unicode::bidi::{self, Bidi, Direction, base_direction};
use aurea_unicode::line::{Break, breaks, closing};

use crate::text::font::Font;
use crate::text::platform::{FontRef, TextRenderer};
use crate::text::shape::{ShapedGlyph, ShapedText};
use aurea_foundation::{AureaError, AureaResult};
use aurea_raster::geometry::point::Point;
use aurea_raster::geometry::rect::Rect;

/// Where lines may break inside a run of letters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum WordBreak {
    /// Wherever Unicode allows: between words, and between CJK characters and Hangul syllables.
    #[default]
    Normal,
    /// Only where there is a space or punctuation, so a Korean (or CJK) word stays whole, as Korean
    /// is usually set. A closing quote or bracket keeps the letters after it, as in `“안녕”이라고`.
    KeepAll,
}

/// Where lines sit across the layout's width (down a column, for vertical text, where `Left` is the
/// top and `Right` the bottom).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum TextAlign {
    /// Where the paragraph starts reading: left, or right for right-to-left text.
    #[default]
    Start,
    /// Where it ends reading.
    End,
    /// Left edge.
    Left,
    /// Centered.
    Center,
    /// Right edge.
    Right,
}

/// How [`TextLayout`] lays text out.
///
/// ```
/// use aurea_render::text::{LayoutOptions, TextAlign, TextRenderer, font::Font};
///
/// let renderer = TextRenderer::new();
/// let font = Font::new("", 16.0);
/// let options = LayoutOptions::default()
///     .max_width(Some(60.0))
///     .align(TextAlign::Center);
/// let layout = renderer.layout("one two three four", (&font).into(), options)?;
/// assert!(layout.lines.len() > 1);
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct LayoutOptions {
    /// Wrap lines longer than this (columns taller than this, for vertical text); `None` breaks
    /// only at newlines.
    pub max_width: Option<f32>,
    /// Where lines sit across the width.
    pub align: TextAlign,
    /// Line spacing as a positive, finite multiple of the font's ascent plus descent.
    pub line_height: f32,
    /// How words may break at the wrap width.
    pub word_break: WordBreak,
    /// Extra space after every cluster but a line's last, in the font's size units (pixels); may be
    /// negative. Finite.
    pub letter_spacing: f32,
}

impl Default for LayoutOptions {
    fn default() -> Self {
        Self {
            max_width: None,
            align: TextAlign::Start,
            line_height: 1.0,
            word_break: WordBreak::Normal,
            letter_spacing: 0.0,
        }
    }
}

impl LayoutOptions {
    /// Sets [`max_width`](Self::max_width).
    pub fn max_width(mut self, max_width: Option<f32>) -> Self {
        self.max_width = max_width;
        self
    }

    /// Sets [`align`](Self::align).
    pub fn align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }

    /// Sets [`line_height`](Self::line_height).
    pub fn line_height(mut self, line_height: f32) -> Self {
        self.line_height = line_height;
        self
    }

    /// Sets [`word_break`](Self::word_break).
    pub fn word_break(mut self, word_break: WordBreak) -> Self {
        self.word_break = word_break;
        self
    }

    /// Sets [`letter_spacing`](Self::letter_spacing).
    pub fn letter_spacing(mut self, letter_spacing: f32) -> Self {
        self.letter_spacing = letter_spacing;
        self
    }
}

/// One laid-out line, or column of vertical text. Get them from [`TextLayout::lines`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct LayoutLine {
    /// The bytes of the text it shows, without the newline ending it.
    pub range: Range<usize>,
    /// Its shaping, clusters counted from the line's start.
    pub shaped: Arc<ShapedText>,
    /// Left edge, from the layout's left edge. For a column, its left edge.
    pub x: f32,
    /// Top edge, from the layout's top. For a column, where its text starts going down.
    pub top: f32,
    /// Baseline, from the layout's top. For a column, the same as `top`.
    pub baseline: f32,
    /// How tall the line is: how wide, for a column.
    pub height: f32,
    /// Whether its paragraph reads right to left.
    pub rtl: bool,
    /// Where its fonts change, in visual order, when the layout has several fonts (see
    /// [`TextLayout::fonts`]); empty for a layout in one font.
    pub pieces: Vec<LinePiece>,
}

/// A stretch of a [`LayoutLine`] in one font, from a layout with several.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct LinePiece {
    /// The bytes of the layout's text it shows.
    pub range: Range<usize>,
    /// Its font, an index into [`TextLayout::fonts`].
    pub font: usize,
    /// Where it starts along the line, from the line's start: its left edge, or for a column its
    /// top.
    pub offset: f32,
    /// Whether it reads right to left.
    pub rtl: bool,
}

/// Text laid out in lines, or in columns from the right for vertical text. Get one from
/// [`TextRenderer::layout`](crate::text::TextRenderer::layout).
///
/// ```
/// use aurea_render::Point;
/// use aurea_render::text::{LayoutOptions, TextRenderer, font::Font};
///
/// let renderer = TextRenderer::new();
/// let font = Font::new("", 16.0);
/// let layout = renderer.layout("ab\ncd", (&font).into(), LayoutOptions::default())?;
/// assert_eq!(layout.lines.len(), 2);
/// assert_eq!(layout.caret(3).x, 0.0);
/// let second = layout.caret(3);
/// assert_eq!(layout.hit(Point::new(0.0, second.y + 1.0)), 3);
/// assert_eq!(layout.selection_rects(1..4).len(), 2);
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TextLayout {
    /// The laid-out text.
    pub text: Arc<str>,
    /// Laid-out lines, or columns.
    pub lines: Vec<LayoutLine>,
    /// The widest line, or the wrapping width when one is set; for vertical text, all the columns
    /// together.
    pub width: f32,
    /// Total height.
    pub height: f32,
    /// Set in columns, top to bottom, the first on the right.
    pub vertical: bool,
    /// The fonts of a layout from `layout_runs`: the lines' pieces index them, and a layout of one
    /// run has that one for its piece-less lines. Empty for a layout from `layout`, which is in
    /// the font it was made with.
    pub fonts: Arc<[Font]>,
    /// The `letter_spacing` it was laid out with, which drawing repeats.
    pub letter_spacing: f32,
}

impl TextLayout {
    fn line_of(&self, index: usize) -> Option<&LayoutLine> {
        self.lines
            .iter()
            .find(|l| index <= l.range.end)
            .or(self.lines.last())
    }

    /// The caret before byte `index`, as a zero-width rect a line tall (a zero-height one a column
    /// wide, for vertical text). Zero at the origin when there are no lines.
    pub fn caret(&self, index: usize) -> Rect {
        let Some(line) = self.line_of(index) else {
            return Rect::new(0.0, 0.0, 0.0, 0.0);
        };
        let at = index.clamp(line.range.start, line.range.end) - line.range.start;
        let along = line.shaped.caret_x(at);
        if self.vertical {
            Rect::new(line.x, line.top + along, line.height, 0.0)
        } else {
            Rect::new(line.x + along, line.top, 0.0, line.height)
        }
    }

    /// The byte index whose caret is nearest `point`, in the layout's space. Points below the
    /// last line use that line, and points past a line's end give its end.
    pub fn hit(&self, point: Point) -> usize {
        let line = if self.vertical {
            self.lines
                .iter()
                .find(|l| point.x >= l.x)
                .or(self.lines.last())
        } else {
            self.lines
                .iter()
                .find(|l| point.y < l.top + l.height)
                .or(self.lines.last())
        };
        let Some(line) = line else {
            return 0;
        };
        let along = if self.vertical {
            point.y - line.top
        } else {
            point.x - line.x
        };
        line.range.start + line.shaped.hit(along)
    }

    /// Rects covering the text in `range`, one or more per line it spans: right-to-left runs inside
    /// a line can split it.
    pub fn selection_rects(&self, range: Range<usize>) -> Vec<Rect> {
        let mut rects: Vec<Rect> = Vec::new();
        for line in &self.lines {
            let (a, b) = (
                range.start.max(line.range.start),
                range.end.min(line.range.end),
            );
            if a >= b {
                continue;
            }
            let spans = line
                .shaped
                .selection_spans(a - line.range.start..b - line.range.start);
            rects.extend(spans.into_iter().map(|(l, r)| {
                if self.vertical {
                    Rect::new(line.x, line.top + l, line.height, r - l)
                } else {
                    Rect::new(line.x + l, line.top, r - l, line.height)
                }
            }));
        }
        rects
    }
}

fn span_width(text: &str, clusters: &[(usize, f32)], range: Range<usize>, spacing: f32) -> f32 {
    let end = range.start + text[range.clone()].trim_end().len();
    let (count, sum) = clusters
        .iter()
        .filter(|(c, _)| (range.start..end).contains(c))
        .fold((0usize, 0.0f32), |(n, s), (_, w)| (n + 1, s + w));
    sum + spacing * count.saturating_sub(1) as f32
}

fn cluster_widths(shaped: &ShapedText) -> Vec<(usize, f32)> {
    let mut clusters: Vec<(usize, f32)> = Vec::new();
    for g in &shaped.glyphs {
        match clusters.iter_mut().find(|(c, _)| *c == g.cluster) {
            Some((_, w)) => *w += g.advance,
            None => clusters.push((g.cluster, g.advance)),
        }
    }
    clusters.sort_by_key(|(c, _)| *c);
    clusters
}

fn break_inside(
    paragraph: &str,
    clusters: &[(usize, f32)],
    start: usize,
    max_width: f32,
    spacing: f32,
) -> usize {
    let after = clusters.iter().map(|(c, _)| *c).filter(|&c| c > start);
    after
        .clone()
        .take_while(|&c| span_width(paragraph, clusters, start..c, spacing) <= max_width)
        .last()
        .or_else(|| after.clone().next())
        .unwrap_or(paragraph.len())
}

fn may_break(text: &str, at: usize, word_break: WordBreak) -> bool {
    if word_break == WordBreak::Normal || at == text.len() {
        return true;
    }
    let before = text[..at].chars().next_back();
    let after = text[at..].chars().next();
    !matches!((before, after), (Some(b), Some(a))
        if (b.is_alphanumeric() || closing(b)) && a.is_alphanumeric())
}

fn wrap(
    paragraph: &str,
    shaped: &ShapedText,
    max_width: f32,
    word_break: WordBreak,
    spacing: f32,
) -> Vec<Range<usize>> {
    let clusters = cluster_widths(shaped);
    let mut lines = Vec::new();
    let mut start = 0;
    let mut fits = None;
    let mut breaks = breaks(paragraph)
        .filter(|&(i, op)| op == Break::Allowed || i == paragraph.len())
        .map(|(i, _)| i)
        .filter(|&i| may_break(paragraph, i, word_break))
        .peekable();
    while let Some(&at) = breaks.peek() {
        if at <= start {
            breaks.next();
            continue;
        }
        if span_width(paragraph, &clusters, start..at, spacing) <= max_width {
            fits = Some(at);
            breaks.next();
            continue;
        }
        let end = match fits.take() {
            Some(end) if end > start => end,
            _ => break_inside(paragraph, &clusters, start, max_width, spacing),
        };
        lines.push(start..end);
        start = end;
    }
    if start < paragraph.len() || lines.is_empty() {
        lines.push(start..paragraph.len());
    }
    lines
}

fn paragraphs(text: &str) -> Vec<Range<usize>> {
    const ENDS: [char; 4] = ['\n', '\r', '\u{2028}', '\u{2029}'];
    let mut paragraphs = Vec::new();
    let mut start = 0;
    for (at, op) in breaks(text) {
        if op == Break::Mandatory {
            let body = text[start..at].trim_end_matches(ENDS);
            paragraphs.push(start..start + body.len());
            start = at;
        }
    }
    if text.is_empty() || text.ends_with(ENDS) {
        paragraphs.push(text.len()..text.len());
    }
    paragraphs
}

fn align(lines: &mut [LayoutLine], text: &str, options: LayoutOptions) -> f32 {
    let content = |l: &LayoutLine| {
        let body = &text[l.range.clone()];
        let trailing = body.len() - body.trim_end().len();
        let hang: f32 = l
            .shaped
            .glyphs
            .iter()
            .filter(|g| g.cluster >= body.len() - trailing)
            .map(|g| g.advance)
            .sum();
        // in a left-to-right line the spacing after the last visible cluster hangs with the blanks
        let tracked = if trailing > 0 && !l.rtl && hang > 0.0 {
            options.letter_spacing
        } else {
            0.0
        };
        (l.shaped.width - hang - tracked, hang + tracked)
    };
    let width = options
        .max_width
        .unwrap_or_else(|| lines.iter().map(|l| content(l).0).fold(0.0, f32::max));
    for line in lines.iter_mut() {
        let (w, hang) = content(line);
        let right = match (options.align, line.rtl) {
            (TextAlign::Left, _) | (TextAlign::Start, false) | (TextAlign::End, true) => false,
            (TextAlign::Center, _) => {
                line.x = (width - w) / 2.0;
                continue;
            }
            _ => true,
        };
        let left = if right { width - w } else { 0.0 };
        line.x = if line.rtl { left - hang } else { left };
    }

    width
}

/// What a cached layout counts as: its text and lines, plus the glyphs its lines hold.
pub(crate) fn layout_bytes(layout: &TextLayout) -> usize {
    layout.text.len()
        + layout
            .lines
            .iter()
            .map(|l| {
                size_of::<LayoutLine>()
                    + l.shaped.glyphs.len() * size_of::<ShapedGlyph>()
                    + l.pieces.len() * size_of::<LinePiece>()
            })
            .sum::<usize>()
        + layout.fonts.len() * size_of::<Font>()
}

fn same_font(a: FontRef, b: FontRef) -> bool {
    a.family == b.family
        && a.size.to_bits() == b.size.to_bits()
        && a.weight == b.weight
        && a.style == b.style
        && a.features == b.features
        && a.variations == b.variations
        && a.vertical == b.vertical
}

/// Checks that `runs` cover `text` in order, from byte 0, on character boundaries, and joins
/// neighbours in one font. Empty runs are dropped, except when nothing else is left.
pub(crate) fn normalize_runs<'a>(
    text: &str,
    runs: &[(Range<usize>, FontRef<'a>)],
) -> AureaResult<Vec<(Range<usize>, FontRef<'a>)>> {
    let mut out: Vec<(Range<usize>, FontRef<'a>)> = Vec::with_capacity(runs.len());
    let mut at = 0;
    for (range, font) in runs {
        if range.start != at
            || range.end < range.start
            || !text.is_char_boundary(range.start)
            || !text.is_char_boundary(range.end)
        {
            return Err(AureaError::RenderingFailed);
        }
        at = range.end;
        if range.is_empty() {
            if text.is_empty() && out.is_empty() {
                out.push((range.clone(), *font));
            }
            continue;
        }
        match out.last_mut() {
            Some((last, prev)) if same_font(*prev, *font) => last.end = range.end,
            _ => out.push((range.clone(), *font)),
        }
    }
    if at != text.len() || out.is_empty() {
        return Err(AureaError::RenderingFailed);
    }
    Ok(out)
}

pub(crate) fn owned(font: FontRef) -> Font {
    Font {
        family: font.family.into(),
        size: font.size,
        weight: font.weight,
        style: font.style,
        features: font.features.to_vec(),
        variations: font.variations.to_vec(),
        vertical: font.vertical,
        synthetic_bold: font.synthetic_bold,
    }
}

/// The parts of `range` in each run, as byte ranges with the run's index; an empty range is
/// taken by the run it starts in.
fn segments(runs: &[(Range<usize>, FontRef)], range: &Range<usize>) -> Vec<(Range<usize>, usize)> {
    if range.is_empty() {
        let at = runs.iter().position(|(r, _)| range.start < r.end);
        return Vec::from([(range.clone(), at.unwrap_or(runs.len() - 1))]);
    }
    runs.iter()
        .enumerate()
        .filter_map(|(i, (r, _))| {
            let (start, end) = (r.start.max(range.start), r.end.min(range.end));
            (start < end).then_some((start..end, i))
        })
        .collect()
}

/// `segs` cut at the bidi runs of `body` (which starts at byte `start`), as line-relative ranges
/// with their run and direction, in visual order.
fn visual_order(
    body: &str,
    segs: &[(Range<usize>, usize)],
    start: usize,
    rtl: bool,
    vertical: bool,
) -> Vec<(Range<usize>, usize, bool)> {
    let mut order: Vec<(Range<usize>, usize, bool)> = Vec::new();
    if vertical {
        order.extend(
            segs.iter()
                .map(|(r, i)| (r.start - start..r.end - start, *i, false)),
        );
        return order;
    }
    let base = if rtl {
        bidi::Direction::Rtl
    } else {
        bidi::Direction::Ltr
    };
    let levels = Bidi::new(body, Some(base));
    for paragraph in levels.paragraphs() {
        for run in levels.visual_runs(body, paragraph.range.clone()) {
            let from = order.len();
            for (r, i) in segs {
                let (a, b) = (
                    r.start.max(start + run.range.start),
                    r.end.min(start + run.range.end),
                );
                if a < b {
                    order.push((a - start..b - start, *i, run.rtl()));
                }
            }
            if run.rtl() {
                order[from..].reverse();
            }
        }
    }
    order
}

/// `line` of `text` shaped across `runs`: its glyphs in visual order, each piece in its run's
/// font, and where the pieces start. Clusters count from the line's start.
fn shape_runs(
    renderer: &TextRenderer,
    text: &str,
    runs: &[(Range<usize>, FontRef)],
    line: Range<usize>,
    rtl: bool,
    spacing: f32,
) -> AureaResult<(Arc<ShapedText>, Vec<LinePiece>)> {
    let segs = segments(runs, &line);
    let body = &text[line.clone()];
    if let [(_, run)] = segs[..] {
        let shaped = renderer.shape_directed(body, runs[run].1, Some(rtl))?;
        let shaped = if spacing != 0.0 {
            Arc::new(shaped.tracked(spacing))
        } else {
            shaped
        };
        let piece = LinePiece {
            range: line,
            font: run,
            offset: 0.0,
            rtl,
        };
        return Ok((shaped, Vec::from([piece])));
    }
    let order = visual_order(body, &segs, line.start, rtl, runs[0].1.vertical);
    let mut glyphs = Vec::new();
    let mut spans = Vec::with_capacity(order.len());
    let (mut ascent, mut descent, mut ink_ascent, mut ink_descent, mut size) =
        (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for (range, run, rtl) in order {
        let shaped = renderer.shape_directed(&body[range.clone()], runs[run].1, Some(rtl))?;
        ascent = ascent.max(shaped.ascent);
        descent = descent.max(shaped.descent);
        ink_ascent = ink_ascent.max(shaped.ink_ascent);
        ink_descent = ink_descent.max(shaped.ink_descent);
        size = size.max(shaped.size);
        let first = glyphs.len();
        glyphs.extend(shaped.glyphs.iter().map(|g| ShapedGlyph {
            cluster: g.cluster + range.start,
            ..*g
        }));
        spans.push((first, range, run, rtl));
    }
    let mut shaped = ShapedText {
        width: glyphs.iter().map(|g| g.advance).sum(),
        glyphs,
        ascent,
        descent,
        ink_ascent,
        ink_descent,
        size,
        len: body.len(),
        vertical: runs[0].1.vertical,
    };
    if spacing != 0.0 {
        shaped = shaped.tracked(spacing);
    }
    let mut pieces = Vec::with_capacity(spans.len());
    let mut offset = 0.0;
    for (i, (first, range, run, rtl)) in spans.iter().enumerate() {
        let end = spans.get(i + 1).map_or(shaped.glyphs.len(), |s| s.0);
        pieces.push(LinePiece {
            range: line.start + range.start..line.start + range.end,
            font: *run,
            offset,
            rtl: *rtl,
        });
        offset += shaped.glyphs[*first..end]
            .iter()
            .map(|g| g.advance)
            .sum::<f32>();
    }
    Ok((Arc::new(shaped), pieces))
}

pub(crate) fn layout_text(
    text: &str,
    font: FontRef,
    options: LayoutOptions,
    renderer: &TextRenderer,
) -> AureaResult<TextLayout> {
    layout_runs(text, &[(0..text.len(), font)], options, renderer)
}

/// Lays `text` out with `runs`, which [`normalize_runs`] has checked; one run is the plain case.
pub(crate) fn layout_runs(
    text: &str,
    runs: &[(Range<usize>, FontRef)],
    options: LayoutOptions,
    renderer: &TextRenderer,
) -> AureaResult<TextLayout> {
    let Some(&(_, font)) = runs.first() else {
        return Err(AureaError::RenderingFailed);
    };
    if options.max_width.is_some_and(|w| !w.is_finite() || w < 0.0)
        || !options.letter_spacing.is_finite()
        || !options.line_height.is_finite()
        || options.line_height <= 0.0
        || runs
            .iter()
            .any(|(_, f)| !f.size.is_finite() || f.size < 0.0 || f.vertical != font.vertical)
    {
        return Err(AureaError::RenderingFailed);
    }
    let mixed = runs.len() > 1;
    let mut lines = Vec::new();
    let mut top = 0.0;
    for para in paragraphs(text) {
        let body = &text[para.clone()];
        let rtl = base_direction(body) == Some(Direction::Rtl);
        let ranges = match options.max_width {
            Some(max) if !body.is_empty() => {
                let shaped = if mixed {
                    shape_runs(renderer, text, runs, para.clone(), rtl, 0.0)?.0
                } else {
                    renderer.shape_directed(body, font, Some(rtl))?
                };
                wrap(
                    body,
                    &shaped,
                    max,
                    options.word_break,
                    options.letter_spacing,
                )
            }
            _ => Vec::from([Range {
                start: 0,
                end: body.len(),
            }]),
        };
        for range in ranges {
            let line = para.start + range.start..para.start + range.end;
            let (shaped, pieces) = if mixed {
                shape_runs(
                    renderer,
                    text,
                    runs,
                    line.clone(),
                    rtl,
                    options.letter_spacing,
                )?
            } else {
                let mut shaped = renderer.shape_directed(&body[range], font, Some(rtl))?;
                if options.letter_spacing != 0.0 {
                    shaped = Arc::new(shaped.tracked(options.letter_spacing));
                }
                (shaped, Vec::new())
            };
            let natural = shaped.ascent + shaped.descent;
            let height = natural * options.line_height;
            let baseline = top + shaped.ascent + (height - natural) / 2.0;
            lines.push(LayoutLine {
                range: line,
                shaped,
                x: 0.0,
                top,
                baseline,
                height,
                rtl,
                pieces,
            });
            top += height;
        }
    }

    let length = align(&mut lines, text, options);
    let fonts: Arc<[Font]> = if mixed {
        runs.iter().map(|(_, f)| owned(*f)).collect()
    } else {
        Arc::default()
    };
    if !font.vertical {
        return Ok(TextLayout {
            text: text.into(),
            lines,
            width: length,
            height: top,
            vertical: false,
            fonts,
            letter_spacing: options.letter_spacing,
        });
    }
    for line in &mut lines {
        let (along, across) = (line.x, line.top);
        line.x = top - across - line.height;
        line.top = along;
        line.baseline = along;
    }
    Ok(TextLayout {
        text: text.into(),
        lines,
        width: top,
        height: length,
        vertical: true,
        fonts,
        letter_spacing: options.letter_spacing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::cache_stats;
    use crate::text::fonts::TEST_GUARD;
    use crate::types::Font;
    use core::slice::from_ref;

    fn lay(text: &str, options: LayoutOptions) -> TextLayout {
        let r = TextRenderer::new();
        let font = Font::new("", 16.0);
        layout_text(text, (&font).into(), options, &r).expect("layout")
    }

    fn lines(l: &TextLayout) -> Vec<&str> {
        l.lines
            .iter()
            .map(|line| &l.text[line.range.clone()])
            .collect()
    }

    #[test]
    fn invalid_layout_dimensions_are_rejected() {
        let renderer = TextRenderer::new();
        let font = Font::new("", 16.0);
        for width in [-1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let options = LayoutOptions {
                max_width: Some(width),
                ..LayoutOptions::default()
            };
            assert!(layout_text("word", (&font).into(), options, &renderer).is_err());
        }
        for height in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            let options = LayoutOptions {
                line_height: height,
                ..LayoutOptions::default()
            };
            assert!(layout_text("word", (&font).into(), options, &renderer).is_err());
        }
        for size in [-1.0, f32::NAN, f32::INFINITY] {
            let font = Font::new("", size);
            assert!(
                layout_text("word", (&font).into(), LayoutOptions::default(), &renderer).is_err()
            );
        }
    }

    #[test]
    fn wrapping_skips_opportunities_crossed_by_a_cluster() {
        let text = "aa aa";
        let layout = lay(text, LayoutOptions::default());
        let mut shaped = (*layout.lines[0].shaped).clone();
        for glyph in &mut shaped.glyphs {
            if glyph.cluster < 4 {
                glyph.cluster = 0;
            }
        }
        let ranges = wrap(text, &shaped, 0.0, WordBreak::Normal, 0.0);
        assert_eq!(ranges, [0..4, 4..5]);
    }

    #[test]
    fn zero_width_wrapping_makes_progress() {
        let layout = lay(
            "abc",
            LayoutOptions {
                max_width: Some(0.0),
                ..LayoutOptions::default()
            },
        );
        assert_eq!(lines(&layout).concat(), "abc");
        assert!(layout.lines.iter().all(|line| !line.range.is_empty()));
    }

    #[test]
    fn newlines_end_lines() {
        let l = lay("one\ntwo\r\n\nthree", LayoutOptions::default());
        assert_eq!(lines(&l), ["one", "two", "", "three"]);
        assert_eq!(lines(&lay("a\n", LayoutOptions::default())), ["a", ""]);
        assert!(l.lines.windows(2).all(|w| w[1].top > w[0].top));
    }

    #[test]
    fn long_lines_wrap_between_words() {
        let one = lay("word", LayoutOptions::default()).width;
        let wrapped = lay(
            "word word word word",
            LayoutOptions {
                max_width: Some(one * 2.6),
                ..LayoutOptions::default()
            },
        );
        assert_eq!(lines(&wrapped), ["word word ", "word word"]);
    }

    #[test]
    fn a_word_too_long_breaks_inside() {
        let l = lay(
            "abcdefghij",
            LayoutOptions {
                max_width: Some(30.0),
                ..LayoutOptions::default()
            },
        );
        assert!(l.lines.len() > 1);
        assert_eq!(lines(&l).concat(), "abcdefghij");
        assert!(l.lines.iter().all(|line| line.shaped.width <= 30.5));
    }

    #[test]
    fn alignment_places_lines() {
        let opts = |align| LayoutOptions {
            max_width: Some(200.0),
            align,
            ..LayoutOptions::default()
        };
        let left = lay("hi", opts(TextAlign::Left));
        let centre = lay("hi", opts(TextAlign::Center));
        let right = lay("hi", opts(TextAlign::Right));
        let w = left.lines[0].shaped.width;
        assert_eq!(left.lines[0].x, 0.0);
        assert!((centre.lines[0].x - (200.0 - w) / 2.0).abs() < 0.01);
        assert!((right.lines[0].x - (200.0 - w)).abs() < 0.01);
        let hebrew = lay("\u{05D0}\u{05D1}", opts(TextAlign::Start));
        assert!(hebrew.lines[0].x > 100.0);
    }

    #[test]
    fn keep_all_keeps_korean_words_whole() {
        let text = "줄바꿈도 됩니다 한국어 문장";
        let word = lay("줄바꿈도", LayoutOptions::default()).width;
        let opts = |word_break| LayoutOptions {
            max_width: Some(word * 1.5),
            word_break,
            ..LayoutOptions::default()
        };
        let normal = lay(text, opts(WordBreak::Normal));
        let whole = lay(text, opts(WordBreak::KeepAll));
        let ends_in_word = |l: &TextLayout| {
            l.lines
                .iter()
                .take(l.lines.len() - 1)
                .any(|line| !l.text[line.range.clone()].ends_with(' '))
        };
        assert!(ends_in_word(&normal), "{:?}", lines(&normal));
        assert!(!ends_in_word(&whole), "{:?}", lines(&whole));
        assert_eq!(lines(&whole).concat(), text);
    }

    #[test]
    fn keep_all_keeps_a_particle_after_a_closing_mark() {
        for (head, text) in [
            ("그는 “안녕하세요”", "그는 “안녕하세요”라고 말했다."),
            ("그는 「안녕하세요」", "그는 「안녕하세요」라고 말했다."),
            ("그는 (안녕하세요)", "그는 (안녕하세요)라고 말했다."),
        ] {
            // room for the head, so only the word's own closing mark could end the line
            let width = lay(head, LayoutOptions::default()).width + 1.0;
            let options = LayoutOptions {
                max_width: Some(width),
                word_break: WordBreak::KeepAll,
                ..LayoutOptions::default()
            };
            let laid = lay(text, options);
            let found = lines(&laid);
            assert!(
                found[..found.len() - 1]
                    .iter()
                    .all(|line| line.ends_with(' ')),
                "{found:?}"
            );
        }
    }

    #[test]
    fn keep_all_breaks_after_a_full_stop() {
        let (head, text) = (
            "日本語の文章です。",
            "日本語の文章です。次の文章も続きます。",
        );
        let options = LayoutOptions {
            max_width: Some(lay(head, LayoutOptions::default()).width + 1.0),
            word_break: WordBreak::KeepAll,
            ..LayoutOptions::default()
        };
        assert_eq!(lines(&lay(text, options))[0], head);
    }

    #[test]
    fn vertical_text_lays_out_in_columns_from_the_right() {
        let r = TextRenderer::new();
        let font = Font::new("", 16.0).vertical(true);
        let l = layout_text(
            "縦書き\n二行目",
            (&font).into(),
            LayoutOptions::default(),
            &r,
        )
        .expect("layout");
        assert!(l.vertical);
        assert_eq!(l.lines.len(), 2);
        let (first, second) = (&l.lines[0], &l.lines[1]);
        assert!(first.x > second.x, "the first column is on the right");
        assert!(l.height > l.width / 2.0);
        let caret = l.caret(3);
        assert_eq!((caret.x, caret.height), (first.x, 0.0));
        assert!(caret.y > 0.0 && caret.width > 0.0);
        let index = second.range.start + 3;
        let below = l.caret(index);
        assert_eq!(l.hit(Point::new(second.x + 1.0, below.y + 0.1)), index);
        let sel = l.selection_rects(0..l.text.len());
        assert_eq!(sel.len(), 2);
        assert!(sel.iter().all(|r| r.height > r.width));
    }

    #[test]
    fn vertical_columns_wrap() {
        let r = TextRenderer::new();
        let font = Font::new("", 16.0).vertical(true);
        let options = LayoutOptions {
            max_width: Some(40.0),
            ..LayoutOptions::default()
        };
        let l = layout_text("縦書きの文字", (&font).into(), options, &r).expect("layout");
        assert!(l.lines.len() > 1);
        assert!(l.lines.windows(2).all(|w| w[1].x < w[0].x));
        assert!(l.lines.iter().all(|line| line.shaped.width <= 40.5));
    }

    #[test]
    fn a_repeated_layout_is_served_from_the_cache() {
        let text = "lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor";
        let r = TextRenderer::new();
        let font = Font::new("", 16.0);
        let font: FontRef = (&font).into();
        let options = LayoutOptions {
            max_width: Some(120.0),
            ..LayoutOptions::default()
        };
        let _still = TEST_GUARD.read();
        let first = r.layout(text, font, options).expect("layout");
        let before = cache_stats().layout;
        let second = r.layout(text, font, options).expect("layout");
        let after = cache_stats().layout;
        assert_eq!(first, second);
        assert_eq!(
            second,
            layout_text(text, font, options, &r).expect("layout")
        );
        assert!(after.hits > before.hits, "{before:?} then {after:?}");
    }

    #[test]
    fn letter_spacing_goes_between_clusters() {
        let spaced = LayoutOptions::default().letter_spacing(3.0);
        let (plain, wide) = (lay("abcd", LayoutOptions::default()), lay("abcd", spaced));
        assert!((wide.width - (plain.width + 3.0 * 3.0)).abs() < 0.01);
        assert!((wide.lines[0].shaped.width - wide.width).abs() < 0.01);
        for i in 0..=4 {
            let shift = wide.caret(i).x - plain.caret(i).x;
            // the end caret sits at the width, past no trailing spacing
            let gaps = i.min(3) as f32;
            assert!((shift - 3.0 * gaps).abs() < 0.01, "{i}: {shift}");
            let x = wide.caret(i).x;
            assert_eq!(wide.hit(Point::new(x + 0.1, 1.0)), i);
        }
        let sel = wide.selection_rects(0..4);
        assert!((sel[0].width - wide.width).abs() < 0.01, "{sel:?}");
    }

    #[test]
    fn letter_spacing_wraps_earlier_and_keeps_alignment() {
        let one = lay("word", LayoutOptions::default()).width;
        let text = "word word word";
        let base = LayoutOptions::default().max_width(Some(one * 2.2));
        assert_eq!(lines(&lay(text, base)), ["word word ", "word"]);
        let spaced = lay(text, base.letter_spacing(4.0));
        assert!(spaced.lines.len() > 2, "{:?}", lines(&spaced));
        let right = lay(
            "hi",
            LayoutOptions::default()
                .max_width(Some(200.0))
                .align(TextAlign::Right)
                .letter_spacing(5.0),
        );
        let l = &right.lines[0];
        assert!((l.x + l.shaped.width - 200.0).abs() < 0.01);
    }

    #[test]
    fn letter_spacing_applies_in_right_to_left_runs() {
        let text = "\u{05D0}\u{05D1}\u{05D2}";
        let plain = lay(text, LayoutOptions::default());
        let wide = lay(text, LayoutOptions::default().letter_spacing(2.0));
        assert!((wide.width - (plain.width + 4.0)).abs() < 0.01);
    }

    #[test]
    fn drawing_places_glyphs_where_the_layout_does() {
        let r = TextRenderer::new();
        let spacing = 3.0;
        let options = LayoutOptions::default().letter_spacing(spacing);
        for (text, vertical) in [
            ("abcd", false),
            ("\u{05D0}\u{05D1}\u{05D2}", false),
            ("縦書き", true),
        ] {
            let font = Font::new("", 16.0).vertical(vertical);
            let layout = layout_text(text, (&font).into(), options, &r).expect("layout");
            assert_eq!(layout.letter_spacing, spacing);
            for line in &layout.lines {
                let body = &layout.text[line.range.clone()];
                let drawn = r
                    .shape_tracked(body, (&font).into(), Some(line.rtl), layout.letter_spacing)
                    .expect("shape");
                let (a, b): (Vec<f32>, Vec<f32>) = (
                    drawn.pen_positions().map(|(p, _)| p).collect(),
                    line.shaped.pen_positions().map(|(p, _)| p).collect(),
                );
                assert_eq!(a, b, "{text}");
            }
        }
    }

    #[test]
    fn zero_letter_spacing_changes_nothing() {
        let _still = TEST_GUARD.read();
        let text = "ab cd\nef";
        assert_eq!(
            lay(text, LayoutOptions::default()),
            lay(text, LayoutOptions::default().letter_spacing(0.0))
        );
        let bad = LayoutOptions::default().letter_spacing(f32::NAN);
        let r = TextRenderer::new();
        let font = Font::new("", 16.0);
        assert!(layout_text("a", (&font).into(), bad, &r).is_err());
    }

    fn lay_runs(text: &str, runs: &[(Range<usize>, Font)], options: LayoutOptions) -> TextLayout {
        let r = TextRenderer::new();
        let refs: Vec<_> = runs.iter().map(|(r, f)| (r.clone(), f.into())).collect();
        r.layout_runs(text, &refs, options).expect("layout")
    }

    fn small_big() -> [Font; 2] {
        [Font::new("", 12.0), Font::new("", 32.0)]
    }

    #[test]
    fn a_line_is_as_tall_as_its_tallest_run() {
        let [small, big] = small_big();
        let text = "abcdef";
        let mixed = lay_runs(
            text,
            &[(0..3, small.clone()), (3..6, big.clone())],
            LayoutOptions::default().line_height(1.5),
        );
        let only_big = lay_runs(
            text,
            &[(0..6, big.clone())],
            LayoutOptions::default().line_height(1.5),
        );
        let line = &mixed.lines[0];
        assert_eq!(line.height, only_big.lines[0].height);
        assert_eq!(line.baseline, only_big.lines[0].baseline);
        assert_eq!(line.pieces.len(), 2);
        assert_eq!(mixed.fonts.len(), 2);
        // a line of the small run alone is shorter
        let wrapped = lay_runs(
            "ab\ncd",
            &[(0..2, small), (2..5, big)],
            LayoutOptions::default(),
        );
        assert!(wrapped.lines[0].height < wrapped.lines[1].height);
    }

    #[test]
    fn one_run_is_the_plain_layout() {
        let _still = TEST_GUARD.read();
        let r = TextRenderer::new();
        let font = Font::new("", 16.0);
        let text = "one two\nthree four five";
        let options = LayoutOptions::default().max_width(Some(70.0));
        let plain = r.layout(text, (&font).into(), options).expect("layout");
        let runs = [(0..text.len(), (&font).into())];
        // it keeps its font, which the plain layout does not
        let mut one = r.layout_runs(text, &runs, options).expect("runs");
        assert_eq!(&one.fonts[..], from_ref(&font));
        one.fonts = Arc::default();
        assert_eq!(one, plain);
        // two neighbours in one font join
        let split = [(0..4, (&font).into()), (4..text.len(), (&font).into())];
        let mut joined = r.layout_runs(text, &split, options).expect("runs");
        joined.fonts = Arc::default();
        assert_eq!(joined, plain);
    }

    #[test]
    fn lines_wrap_across_a_run_boundary() {
        let [small, big] = small_big();
        let text = "aaa bbb ccc ddd";
        let runs = [(0..6, small), (6..text.len(), big)];
        let whole = lay_runs(text, &runs, LayoutOptions::default());
        let max = whole.width * 0.6;
        let l = lay_runs(text, &runs, LayoutOptions::default().max_width(Some(max)));
        assert!(l.lines.len() > 1);
        assert_eq!(lines(&l).concat(), text);
        assert!(l.lines.iter().all(|line| line.shaped.width <= max + 0.01));
        let across = l.lines.iter().find(|line| line.pieces.len() == 2);
        let across = across.expect("a line holds both runs");
        assert_eq!(across.pieces[0].range.end, across.pieces[1].range.start);
        assert!(across.pieces[1].offset > 0.0);
        let first = across.pieces[0].range.clone();
        assert!(l.fonts[across.pieces[1].font].size > l.fonts[across.pieces[0].font].size);
        assert!(first.start >= across.range.start);
    }

    #[test]
    fn carets_and_hits_cross_runs() {
        let [small, big] = small_big();
        let text = "abcdef";
        let l = lay_runs(
            text,
            &[(0..3, small), (3..6, big)],
            LayoutOptions::default().letter_spacing(2.0),
        );
        let xs: Vec<f32> = (0..=6).map(|i| l.caret(i).x).collect();
        assert!(xs.windows(2).all(|w| w[1] > w[0]), "{xs:?}");
        for (i, x) in xs.iter().enumerate().take(6) {
            assert_eq!(l.hit(Point::new(x + 0.1, 1.0)), i);
        }
        let sel = l.selection_rects(1..5);
        assert_eq!(sel.len(), 1);
        assert!((sel[0].x - xs[1]).abs() < 0.01 && (sel[0].right() - xs[5]).abs() < 0.01);
        // spacing sits between clusters of both runs and across their boundary
        let plain = lay_runs(
            text,
            &[(0..3, Font::new("", 12.0)), (3..6, Font::new("", 32.0))],
            LayoutOptions::default(),
        );
        assert!((l.width - (plain.width + 2.0 * 5.0)).abs() < 0.01);
        let offset = l.lines[0].pieces[1].offset;
        assert!((offset - (plain.lines[0].pieces[1].offset + 2.0 * 3.0)).abs() < 0.01);
    }

    #[test]
    fn right_to_left_pieces_read_from_the_right() {
        let [small, big] = small_big();
        let text = "\u{05D0}\u{05D1}\u{05D2}\u{05D3}";
        let l = lay_runs(
            text,
            &[(0..4, small), (4..8, big)],
            LayoutOptions::default(),
        );
        let pieces = &l.lines[0].pieces;
        assert_eq!(pieces.len(), 2);
        assert!(pieces.iter().all(|p| p.rtl));
        assert_eq!(
            (pieces[0].range.clone(), pieces[1].range.clone()),
            (4..8, 0..4)
        );
        assert!(pieces[1].offset > pieces[0].offset);
        // the caret before the first letter is at the right edge
        assert!((l.caret(0).x - l.lines[0].shaped.width).abs() < 0.01);
    }

    #[test]
    fn runs_must_cover_the_text_in_order() {
        let r = TextRenderer::new();
        let font = Font::new("", 16.0);
        let f: FontRef = (&font).into();
        let options = LayoutOptions::default();
        let cases: [(&str, &[(usize, usize)]); 7] = [
            ("abcd", &[(0, 2), (3, 4)]),
            ("abcd", &[(0, 3), (2, 4)]),
            ("abcd", &[(0, 2)]),
            ("abcd", &[(0, 2), (2, 5)]),
            ("abcd", &[(1, 4)]),
            ("é", &[(0, 1), (1, 2)]),
            ("abcd", &[]),
        ];
        for (text, ranges) in cases {
            let runs: Vec<_> = ranges.iter().map(|&(a, b)| (a..b, f)).collect();
            assert!(r.layout_runs(text, &runs, options).is_err(), "{ranges:?}");
        }
        #[allow(clippy::reversed_empty_ranges)]
        let backwards = [(0..4, f), (4..2, f)];
        assert!(r.layout_runs("abcd", &backwards, options).is_err());
        assert!(r.layout_runs("", &[(0..0, f)], options).is_ok());
    }

    #[test]
    fn carets_hits_and_selections_cross_lines() {
        let l = lay("ab\ncd", LayoutOptions::default());
        let second = l.caret(3);
        assert_eq!(second.x, 0.0);
        assert!(second.y > 0.0);
        assert_eq!(l.hit(Point::new(0.0, second.y + 1.0)), 3);
        assert_eq!(l.hit(Point::new(1000.0, 1.0)), 2);
        let sel = l.selection_rects(1..4);
        assert_eq!(sel.len(), 2, "one rect on each line: {sel:?}");
    }
}
