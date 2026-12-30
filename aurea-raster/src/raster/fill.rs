//! Path filling with exact area coverage.

use crate::clip::ClipBox;
use crate::geometry::path::FillRule;
use crate::geometry::path::Path;
use crate::geometry::path::PathCommand;
use crate::math::{ceil, floor, rem_euclid, round};
use crate::numeric::f32_to_u32_clamped;
use crate::paint::BlendMode;
use crate::paint::color::Color;
use crate::raster::band::Band;
use crate::raster::blend::{BlendSpace, ConstSrc, blend_pixel};
use crate::raster::circle::EdgeCache;
use crate::raster::path::{Edge, tessellate_path_into};
use crate::raster::stroke::StrokeScratch;
use alloc::vec::Vec;
use core::ops::Range;

const NO_COVERAGE: f32 = 0.5 / 255.0;

/// Work buffers for [`fill_path`] and [`cover_path`], reused from one path to the next.
#[derive(Debug, Default)]
pub struct PathScratch {
    edges: Vec<Edge>,
    active: Vec<usize>,
    coverage: Vec<f32>,
    /// Commands of a path moved to a new origin, kept for the next one.
    pub shifted: Vec<PathCommand>,
    /// A stroke's outline, reused from one stroke to the next.
    pub outline: Vec<PathCommand>,
    /// The buffers a stroke builds in, reused from one stroke to the next.
    pub stroke: StrokeScratch,
    /// Edge coverage of recent circles, reused when a circle shape repeats.
    pub circles: EdgeCache,
    /// A row's places on a gradient.
    pub(crate) places: Vec<u16>,
}

/// Fills `path` in `color` into `buf`, inside `clip`. The fill rule is `path.fill_rule`. Edges
/// are antialiased by exact area coverage.
///
/// `bw` is the width of the whole buffer's rows, which `buf` indexes. `s` holds the work
/// buffers. Keep one `PathScratch` and pass it on each call to avoid allocating.
///
/// ```
/// use aurea_raster::clip::ClipBox;
/// use aurea_raster::geometry::path::Path;
/// use aurea_raster::geometry::rect::Rect;
/// use aurea_raster::paint::BlendMode;
/// use aurea_raster::paint::color::Color;
/// use aurea_raster::raster::band::Band;
/// use aurea_raster::raster::fill::{PathScratch, fill_path};
///
/// let (w, h) = (4, 4);
/// let mut buf = vec![0u32; 16];
/// let square = Path::rounded_rect(Rect::new(0.0, 0.0, 4.0, 4.0), 0.0);
/// let mut scratch = PathScratch::default();
/// fill_path(
///     &square,
///     Color::rgb(255, 0, 0),
///     BlendMode::Normal,
///     &mut Band::whole(&mut buf),
///     w,
///     ClipBox::surface(w, h),
///     &mut scratch,
/// );
/// assert_eq!(buf[5], 0xffff_0000);
/// ```
pub fn fill_path(
    path: &Path,
    color: Color,
    mode: BlendMode,
    buf: &mut Band<'_>,
    bw: u32,
    clip: ClipBox,
    s: &mut PathScratch,
) {
    let space = buf.space();
    let clip = ClipBox {
        x1: clip.x1.min(bw),
        ..clip
    };
    let mut rows = Rows::new(path, clip, s);
    while let Some((y, columns)) = rows.advance() {
        let row = y as usize * bw as usize + columns.start;
        composite_row(
            &rows.coverage[columns],
            &mut buf[row..],
            path.fill_rule,
            color,
            mode,
            space,
        );
    }
}

/// The coverage of `path` inside `clip`, row by row from the top, with `path.fill_rule` applied.
/// For paint that [`fill_path`] doesn't have. A stroke is the fill of its
/// [`outline_path`](crate::raster::stroke::outline_path).
///
/// ```
/// use aurea_raster::clip::ClipBox;
/// use aurea_raster::geometry::path::Path;
/// use aurea_raster::geometry::rect::Rect;
/// use aurea_raster::raster::fill::{PathScratch, cover_path};
///
/// let half = Path::rounded_rect(Rect::new(1.0, 0.0, 1.5, 1.0), 0.0);
/// let mut scratch = PathScratch::default();
/// let mut rows = cover_path(&half, ClipBox::surface(4, 4), &mut scratch);
/// let row = rows.next_row().expect("one row");
/// assert_eq!((row.x, row.y), (1, 0));
/// assert_eq!(row.coverage[..2], [1.0, 0.5]);
/// ```
pub fn cover_path<'a>(path: &Path, clip: ClipBox, scratch: &'a mut PathScratch) -> CoverRows<'a> {
    CoverRows {
        rows: Rows::new(path, clip, scratch),
        rule: path.fill_rule,
    }
}

/// A path's rows of coverage, from [`cover_path`].
#[derive(Debug)]
#[must_use]
pub struct CoverRows<'a> {
    rows: Rows<'a>,
    rule: FillRule,
}

/// One row of a path's coverage.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct CoverRow<'a> {
    /// Where the first pixel of `coverage` is.
    pub x: u32,
    /// The row, from the top.
    pub y: u32,
    /// How much of each pixel the path covers, `0.0` to `1.0`. The rest of the row is not covered.
    pub coverage: &'a [f32],
}

impl CoverRows<'_> {
    /// The next row the path touches.
    pub fn next_row(&mut self) -> Option<CoverRow<'_>> {
        let (y, columns) = self.rows.advance()?;
        #[allow(clippy::cast_possible_truncation)] // inside the clip
        let x = columns.start as u32;
        let coverage = &mut self.rows.coverage[columns];
        let mut sum = 0.0;
        for c in &mut *coverage {
            sum += *c;
            *c = rule_coverage(sum, self.rule);
        }
        Some(CoverRow { x, y, coverage })
    }
}

/// Walks the rows a path touches, leaving in `coverage` what each pixel adds to the one before.
#[derive(Debug)]
struct Rows<'a> {
    edges: &'a [Edge],
    active: &'a mut Vec<usize>,
    coverage: &'a mut Vec<f32>,
    /// The first edge not reached yet.
    enter: usize,
    y: u32,
    y_end: u32,
    left: f32,
    /// The columns stop before it.
    right: u32,
    /// Columns written for the last row, both ends in.
    touched: (usize, usize),
}

const UNTOUCHED: (usize, usize) = (usize::MAX, 0);

impl<'a> Rows<'a> {
    fn new(path: &Path, clip: ClipBox, s: &'a mut PathScratch) -> Self {
        tessellate_path_into(path, &mut s.edges);
        s.edges.sort_unstable_by(|a, b| a.y_min.total_cmp(&b.y_min));
        let (mut y, mut y_end, mut right) = (0, 0, 0);
        if let Some(first) = s.edges.first()
            && !clip.is_empty()
        {
            let y_max = s.edges.iter().map(|e| e.y_max).fold(f32::MIN, f32::max);
            let x_max = s
                .edges
                .iter()
                .map(|e| e.x_at_y(e.y_min).max(e.x_at_y(e.y_max)))
                .fold(f32::MIN, f32::max);
            y = f32_to_u32_clamped(floor(first.y_min.max(clip.top()))).max(clip.y0);
            y_end = f32_to_u32_clamped(ceil(y_max.min(clip.bottom()))).min(clip.y1);
            // a wide clip takes no more columns than the path
            right = f32_to_u32_clamped(ceil(x_max))
                .saturating_add(1)
                .min(clip.x1);
            if right <= clip.x0 {
                y_end = y;
            }
        }
        s.coverage.clear();
        s.coverage.resize(right as usize + 2, 0.0);
        s.active.clear();
        Self {
            edges: &s.edges,
            active: &mut s.active,
            coverage: &mut s.coverage,
            enter: 0,
            y,
            y_end,
            left: clip.left().max(0.0),
            right,
            touched: UNTOUCHED,
        }
    }

    /// The next row with anything on it, and its columns in `coverage`.
    fn advance(&mut self) -> Option<(u32, Range<usize>)> {
        while self.y < self.y_end {
            let y = self.y;
            self.y += 1;
            self.add_edges(y as f32);
            let (first, last) = self.touched;
            let end = (last + 1).min(self.right as usize);
            if first < end {
                return Some((y, first..end));
            }
        }
        None
    }

    fn add_edges(&mut self, top: f32) {
        if self.touched.0 <= self.touched.1 {
            self.coverage[self.touched.0..=self.touched.1].fill(0.0);
        }
        self.touched = UNTOUCHED;
        let bottom = top + 1.0;
        let edges = self.edges;
        while edges.get(self.enter).is_some_and(|e| e.y_min < bottom) {
            self.active.push(self.enter);
            self.enter += 1;
        }
        self.active.retain(|&i| edges[i].y_max > top);
        let sides = (self.left, self.right as f32);
        for &i in self.active.iter() {
            let e = &edges[i];
            let (y0, y1) = (e.y_min.max(top), e.y_max.min(bottom));
            if y1 <= y0 {
                continue;
            }
            let (x0, x1) = (e.x_at_y(y0), e.x_at_y(y1));
            let area = (y1 - y0) * e.dir as f32;
            add_clipped_edge(x0, x1, area, sides, self.coverage, &mut self.touched);
        }
    }
}

/// [`add_edge`] with what lies outside `left..right` moved to that side at its own area, so the
/// part inside keeps its slope.
fn add_clipped_edge(
    x0: f32,
    x1: f32,
    area: f32,
    (left, right): (f32, f32),
    coverage: &mut [f32],
    touched: &mut (usize, usize),
) {
    let (lo, hi) = if x0 < x1 { (x0, x1) } else { (x1, x0) };
    if lo >= left && hi <= right {
        return add_edge(lo, hi, area, coverage, touched);
    }
    if hi <= left || lo >= right {
        let side = if hi <= left { left } else { right };
        return add_edge(side, side, area, coverage, touched);
    }
    let per_x = area / (hi - lo);
    let (before, after) = ((left - lo).max(0.0) * per_x, (hi - right).max(0.0) * per_x);
    add_edge(left, left, before, coverage, touched);
    add_edge(right, right, after, coverage, touched);
    add_edge(
        lo.max(left),
        hi.min(right),
        area - before - after,
        coverage,
        touched,
    );
}

/// Adds an edge that crosses a row from `lo` to `hi`, neither below 0, over `area` of its height.
/// What is right of it is covered, so each pixel gets the change from the one before it.
#[inline]
fn add_edge(lo: f32, hi: f32, area: f32, coverage: &mut [f32], touched: &mut (usize, usize)) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // the pixel it is in
    let first = lo as usize;
    let start = first as f32;
    let mut add = |column: usize, share: f32, middle: f32| {
        if let Some([here, next]) = coverage.get_mut(column..column + 2) {
            *here += share * (1.0 - middle);
            *next += share * middle;
        }
    };
    if hi <= start + 1.0 {
        add(first, area, (lo + hi) * 0.5 - start);
        *touched = (touched.0.min(first), touched.1.max(first + 1));
        return;
    }
    let per_x = area / (hi - lo);
    let (mut column, mut left) = (first, start);
    while left < hi {
        let (a, b) = (left.max(lo), (left + 1.0).min(hi));
        add(column, (b - a) * per_x, (a + b) * 0.5 - left);
        column += 1;
        left = column as f32;
    }
    *touched = (touched.0.min(first), touched.1.max(column));
}

fn rule_coverage(sum: f32, rule: FillRule) -> f32 {
    match rule {
        FillRule::NonZero => sum.abs().min(1.0),
        FillRule::EvenOdd => 1.0 - (rem_euclid(sum.abs(), 2.0) - 1.0).abs(),
    }
}

/// Runs shorter than this are shaded one pixel at a time.
const SHORT_RUN: usize = 8;

/// One colour and blend mode, prepared for compositing rows.
struct Paint {
    source: ConstSrc,
    opaque: u32,
    alpha: f32,
    solid: bool,
    mode: BlendMode,
    space: BlendSpace,
}

impl Paint {
    fn new(color: Color, mode: BlendMode, space: BlendSpace) -> Self {
        let opaque = (u32::from(color.a) << 24)
            | (u32::from(color.r) << 16)
            | (u32::from(color.g) << 8)
            | u32::from(color.b);
        Self {
            source: ConstSrc::new(opaque, space),
            opaque,
            alpha: f32::from(color.a),
            solid: mode == BlendMode::Normal && color.a == 255,
            mode,
            space,
        }
    }

    fn alpha_at(&self, cov: f32) -> u32 {
        f32_to_u32_clamped(round(self.alpha * cov))
    }

    /// One pixel at coverage `cov` (at least [`NO_COVERAGE`]).
    fn pixel(&self, dst: u32, cov: f32) -> u32 {
        if self.solid && cov >= 0.999 {
            return self.opaque;
        }
        let a = self.alpha_at(cov);
        if self.mode == BlendMode::Normal {
            self.source.over_at_alpha(dst, a)
        } else {
            blend_pixel(
                (a << 24) | (self.opaque & 0x00FF_FFFF),
                dst,
                self.mode,
                self.space,
            )
        }
    }

    /// A run of pixels that all share coverage `cov` (at least [`NO_COVERAGE`]).
    fn run(&self, px: &mut [u32], cov: f32) {
        if self.solid && cov >= 0.999 {
            px.fill(self.opaque);
            return;
        }
        let a = self.alpha_at(cov);
        if self.mode == BlendMode::Normal {
            self.source.over_span_at_alpha(px, a);
        } else {
            let src = (a << 24) | (self.opaque & 0x00FF_FFFF);
            for p in px {
                *p = blend_pixel(src, *p, self.mode, self.space);
            }
        }
    }
}

fn composite_row(
    area: &[f32],
    row: &mut [u32],
    rule: FillRule,
    color: Color,
    mode: BlendMode,
    space: BlendSpace,
) {
    let paint = Paint::new(color, mode, space);
    let n = area.len().min(row.len());
    let (area, row) = (&area[..n], &mut row[..n]);
    let mut sum = 0.0;
    let mut i = 0;
    while i < n {
        sum += area[i];
        // A zero adds nothing to `sum`, so the run `i..end` shares one coverage value.
        let end = i + 1 + area[i + 1..].iter().take_while(|&&c| c == 0.0).count();
        let cov = rule_coverage(sum, rule);
        if cov >= NO_COVERAGE {
            if end - i < SHORT_RUN {
                for px in &mut row[i..end] {
                    *px = paint.pixel(*px, cov);
                }
            } else {
                paint.run(&mut row[i..end], cov);
            }
        }
        i = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::path::PathCommand;
    use crate::geometry::point::Point;
    use crate::math::{cos, sin};
    use alloc::vec;
    use core::f32::consts::{FRAC_PI_2, TAU};

    fn square(path: &mut Path, x: f32, y: f32, size: f32, clockwise: bool) {
        let mut corners = [
            Point::new(x, y),
            Point::new(x + size, y),
            Point::new(x + size, y + size),
            Point::new(x, y + size),
        ];
        if !clockwise {
            corners.reverse();
        }
        path.commands.push(PathCommand::MoveTo(corners[0]));
        for &p in &corners[1..] {
            path.commands.push(PathCommand::LineTo(p));
        }
        path.commands.push(PathCommand::Close);
    }

    fn fill(path: &Path) -> Vec<u32> {
        fill_sized(path, 16, 16)
    }

    #[test]
    fn covered_rows_sum_to_the_area_and_keep_the_rule() {
        let clip = ClipBox::unbounded();
        for (rule, area) in [(FillRule::NonZero, 64.0), (FillRule::EvenOdd, 48.0)] {
            let mut path = Path::new();
            path.fill_rule = rule;
            square(&mut path, 2.25, 1.5, 8.0, true);
            square(&mut path, 4.25, 3.5, 4.0, true);
            let mut s = PathScratch::default();
            let mut rows = cover_path(&path, clip, &mut s);
            let mut sum = 0.0;
            while let Some(row) = rows.next_row() {
                assert!(row.coverage.iter().all(|c| (0.0..=1.0).contains(c)));
                sum += row.coverage.iter().sum::<f32>();
            }
            assert!((sum - area).abs() < 0.01, "{sum}");
        }
    }

    #[test]
    fn covered_rows_stay_in_the_clip() {
        let mut path = Path::new();
        square(&mut path, -5.0, -5.0, 40.0, true);
        let clip = ClipBox {
            x0: 3,
            y0: 2,
            x1: 9,
            y1: 6,
        };
        let mut s = PathScratch::default();
        let mut rows = cover_path(&path, clip, &mut s);
        for y in 2..6 {
            let row = rows.next_row().expect("a row");
            assert_eq!((row.x, row.y), (3, y));
            assert_eq!(row.coverage, [1.0; 6]);
        }
        assert_eq!(rows.next_row(), None);
        let beside = ClipBox {
            x0: 50,
            x1: 60,
            ..clip
        };
        assert_eq!(cover_path(&path, beside, &mut s).next_row(), None);
    }

    fn fill_sized(path: &Path, w: u32, h: u32) -> Vec<u32> {
        let mut buf = vec![0u32; (w * h) as usize];
        let mut s = PathScratch::default();
        fill_path(
            path,
            Color::rgb(255, 255, 255),
            BlendMode::Normal,
            &mut Band::whole(&mut buf),
            w,
            ClipBox::surface(w, h),
            &mut s,
        );
        buf
    }

    #[test]
    fn a_path_with_nan_points_fills_the_rest() {
        // Enough edges that the sort would notice a NaN breaking its order.
        let zigzag: Vec<(f32, f32)> = (0..64)
            .map(|i| match i % 3 {
                0 => (f32::NAN, f32::NAN),
                1 => (i as f32 % 16.0, (64 - i) as f32 % 16.0),
                _ => ((64 - i) as f32 % 16.0, i as f32 % 16.0),
            })
            .collect();
        fill(&polygon(&zigzag));
    }

    fn polygon(points: &[(f32, f32)]) -> Path {
        let mut path = Path::new();
        path.commands
            .push(PathCommand::MoveTo(Point::new(points[0].0, points[0].1)));
        for &(x, y) in &points[1..] {
            path.commands.push(PathCommand::LineTo(Point::new(x, y)));
        }
        path.commands.push(PathCommand::Close);
        path
    }

    #[test]
    fn fill_rules_differ_on_overlap() {
        let mut path = Path::new();
        square(&mut path, 2.0, 2.0, 8.0, true);
        square(&mut path, 6.0, 6.0, 8.0, true);
        assert_eq!(fill(&path)[8 * 16 + 8] >> 24, 255);
        path.fill_rule = FillRule::EvenOdd;
        assert_eq!(fill(&path)[8 * 16 + 8] >> 24, 0);
    }

    #[test]
    fn an_open_contour_fills_as_a_closed_one() {
        let mut closed = polygon(&[(3.0, 2.0), (13.0, 4.0), (6.0, 14.0)]);
        square(&mut closed, 9.0, 9.0, 4.0, true);
        let mut open = closed.clone();
        open.commands.retain(|c| *c != PathCommand::Close);
        assert_eq!(fill(&open), fill(&closed));
    }

    #[test]
    fn reversed_inner_contour_is_a_hole() {
        let mut path = Path::new();
        square(&mut path, 1.0, 1.0, 14.0, true);
        square(&mut path, 5.0, 5.0, 6.0, false);
        let buf = fill(&path);
        assert_eq!(buf[2 * 16 + 2] >> 24, 255);
        assert_eq!(buf[8 * 16 + 8] >> 24, 0);
    }

    #[test]
    fn edges_are_antialiased_on_both_axes() {
        let mut path = Path::new();
        square(&mut path, 4.5, 4.5, 6.0, true);
        let buf = fill(&path);
        let top = buf[4 * 16 + 7] >> 24;
        let side = buf[7 * 16 + 4] >> 24;
        assert!((120..=135).contains(&top), "top edge {top}");
        assert!((120..=135).contains(&side), "left edge {side}");
        assert_eq!(buf[7 * 16 + 7] >> 24, 255);
    }

    #[test]
    fn shallow_edges_change_every_pixel() {
        let path = polygon(&[(0.0, 4.0), (64.0, 8.0), (64.0, 16.0), (0.0, 16.0)]);
        let buf = fill_sized(&path, 64, 16);
        for y in 4..8 {
            let row: Vec<u32> = (0..64).map(|x| buf[y * 64 + x] >> 24).collect();
            let partial: Vec<u32> = row.iter().copied().filter(|&a| a > 0 && a < 255).collect();
            assert!(partial.len() >= 14, "row {y}: {row:?}");
            for pair in partial.windows(2) {
                assert_ne!(pair[0], pair[1], "row {y} plateaus: {row:?}");
            }
        }
    }

    #[test]
    fn coverage_sums_to_the_area() {
        let path = polygon(&[(1.3, 1.7), (14.2, 3.1), (5.6, 13.4)]);
        let buf = fill(&path);
        let sum: f32 = buf.iter().map(|p| (p >> 24) as f32 / 255.0).sum();
        let area = ((14.2 - 1.3) * (13.4 - 1.7) - (5.6 - 1.3) * (3.1 - 1.7)) / 2.0f32;
        assert!((sum - area).abs() < 0.3, "{sum} vs {area}");
    }

    #[test]
    fn clipping_keeps_coverage_from_outside() {
        let path = polygon(&[(-20.0, 2.0), (12.5, 2.0), (12.5, 6.0), (-20.0, 6.0)]);
        let mut buf = vec![0u32; 16 * 16];
        let clip = ClipBox {
            x0: 4,
            y0: 0,
            x1: 10,
            y1: 16,
        };
        fill_path(
            &path,
            Color::rgb(255, 255, 255),
            BlendMode::Normal,
            &mut Band::whole(&mut buf),
            16,
            clip,
            &mut PathScratch::default(),
        );
        assert_eq!(buf[3 * 16 + 3] >> 24, 0);
        assert_eq!(buf[3 * 16 + 4] >> 24, 255);
        assert_eq!(buf[3 * 16 + 9] >> 24, 255);
        assert_eq!(buf[3 * 16 + 10] >> 24, 0);
    }

    #[test]
    fn a_shallow_edge_keeps_its_coverage_when_the_clip_cuts_it() {
        let path = polygon(&[(1.0, 2.0), (61.0, 4.0), (61.0, 12.0), (1.0, 12.0)]);
        let draw = |clip: ClipBox| {
            let mut px = vec![0_u32; 64 * 16];
            fill_path(
                &path,
                Color::rgb(255, 255, 255),
                BlendMode::Normal,
                &mut Band::whole(&mut px),
                64,
                clip,
                &mut PathScratch::default(),
            );
            px
        };
        let whole = draw(ClipBox::surface(64, 16));
        let cut = draw(ClipBox {
            x0: 20,
            y0: 0,
            x1: 40,
            y1: 16,
        });
        for y in 0..16 {
            for x in 20..40 {
                let at = y * 64 + x;
                let (a, b) = (whole[at] >> 24, cut[at] >> 24);
                assert!(a.abs_diff(b) <= 1, "({x}, {y}): {a} and {b}");
            }
        }
    }

    /// [`fill_path`] one pixel at a time, from [`cover_path`].
    fn fill_by_pixel(
        path: &Path,
        color: Color,
        mode: BlendMode,
        buf: &mut [u32],
        (w, h): (u32, u32),
    ) {
        let opaque = u32::from_be_bytes([color.a, color.r, color.g, color.b]);
        let solid = mode == BlendMode::Normal && color.a == 255;
        let mut s = PathScratch::default();
        let mut rows = cover_path(path, ClipBox::surface(w, h), &mut s);
        while let Some(row) = rows.next_row() {
            let start = (row.y * w + row.x) as usize;
            for (&cov, px) in row.coverage.iter().zip(&mut buf[start..]) {
                if cov < NO_COVERAGE {
                    continue;
                }
                if solid && cov >= 0.999 {
                    *px = opaque;
                    continue;
                }
                let a = f32_to_u32_clamped(round(f32::from(color.a) * cov));
                let src = (a << 24) | (opaque & 0x00FF_FFFF);
                *px = blend_pixel(src, *px, mode, BlendSpace::Srgb);
            }
        }
    }

    fn star_points(cx: f32, cy: f32, points: usize, outer: f32, inner: f32) -> Vec<(f32, f32)> {
        (0..points * 2)
            .map(|i| {
                let t = i as f32 / (points * 2) as f32 * TAU - FRAC_PI_2;
                let r = if i % 2 == 0 { outer } else { inner };
                (cx + r * cos(t), cy + r * sin(t))
            })
            .collect()
    }

    fn circle_points(cx: f32, cy: f32, r: f32, n: usize, clockwise: bool) -> Vec<(f32, f32)> {
        let mut pts: Vec<(f32, f32)> = (0..n)
            .map(|i| {
                let t = i as f32 / n as f32 * TAU;
                (cx + r * cos(t), cy + r * sin(t))
            })
            .collect();
        if !clockwise {
            pts.reverse();
        }
        pts
    }

    #[test]
    fn composite_matches_per_pixel_blend() {
        let colors = [
            Color::rgba(200, 80, 40, 160),
            Color::rgba(20, 140, 230, 255),
            Color::rgba(255, 255, 0, 7),
        ];
        let mut small_star = polygon(&star_points(24.0, 20.0, 5, 18.0, 8.0));
        small_star.fill_rule = FillRule::EvenOdd;
        let small = [
            polygon(&[(3.3, 4.1), (41.7, 9.6), (17.2, 36.4)]),
            small_star,
            polygon(&circle_points(24.3, 20.1, 15.2, 64, true)),
        ];

        // Large shapes give long zero-area interiors, which the run fast path skips over.
        let mut big_star = polygon(&star_points(240.0, 180.0, 13, 170.0, 60.0));
        big_star.fill_rule = FillRule::EvenOdd;
        let mut ring = polygon(&circle_points(240.0, 180.0, 165.0, 128, true));
        ring.commands
            .extend(polygon(&circle_points(240.0, 180.0, 90.0, 96, false)).commands);
        let big = [big_star, ring];

        let cases = [(48u32, 40u32, small.as_slice()), (480, 360, big.as_slice())];
        for (w, h, paths) in cases {
            let backdrop: Vec<u32> = (0..w * h)
                .map(|i| {
                    let v = i.wrapping_mul(2_654_435_761);
                    ((v >> 24) << 24) | (v & 0x00ff_ffff)
                })
                .collect();
            for path in paths {
                for color in colors {
                    for mode in [BlendMode::Normal, BlendMode::Multiply] {
                        let mut actual = backdrop.clone();
                        fill_path(
                            path,
                            color,
                            mode,
                            &mut Band::whole(&mut actual),
                            w,
                            ClipBox::surface(w, h),
                            &mut PathScratch::default(),
                        );
                        let mut expected = backdrop.clone();
                        fill_by_pixel(path, color, mode, &mut expected, (w, h));
                        assert_ne!(
                            actual, backdrop,
                            "{w}x{h} {color:?} {mode:?} painted nothing"
                        );
                        assert_eq!(actual, expected, "{w}x{h} {color:?} {mode:?}");
                    }
                }
            }
        }
    }
}
