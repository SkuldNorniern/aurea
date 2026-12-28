//! Turning a stroked path into something the filler can fill.

use crate::geometry::path::FillRule;
use crate::geometry::path::Path;
use crate::geometry::path::PathCommand;
use crate::geometry::point::Point;
use crate::math::acos;
use crate::math::{atan2, ceil, cos, hypot, rem_euclid, sin, sqrt};
use crate::paint::Dash;
use crate::paint::LineCap;
use crate::paint::LineJoin;
use crate::paint::Paint;
use crate::raster::path::{FAR, cubic_steps, near_part, quad_steps};
use alloc::vec::Vec;
use core::f32::consts::PI;
use core::mem::take;

/// How a path is stroked: half its width, its ends, corners and dashes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StrokeStyle {
    /// Half the stroke width.
    pub half: f32,
    /// End style of open strokes.
    pub cap: LineCap,
    /// Corner style.
    pub join: LineJoin,
    /// Miter limit.
    pub miter_limit: f32,
    /// Dash pattern, if any.
    pub dash: Option<Dash>,
}

impl StrokeStyle {
    /// The style for `paint`. The half width is at least 0.05 pixels.
    ///
    /// ```
    /// use aurea_raster::paint::Paint;
    /// use aurea_raster::raster::stroke::StrokeStyle;
    ///
    /// assert_eq!(StrokeStyle::of(&Paint::new().stroke_width(0.0)).half, 0.05);
    /// ```
    pub fn of(paint: &Paint) -> Self {
        Self {
            half: (paint.stroke_width / 2.0).max(0.05),
            cap: paint.line_cap,
            join: paint.line_join,
            miter_limit: paint.miter_limit.max(1.0),
            dash: paint.dash,
        }
    }

    /// How far the stroke of a line goes from it.
    fn reach(&self) -> f32 {
        self.half * self.miter_limit.max(2.0)
    }

    /// The most points one dash is outlined with, corners aside.
    fn dash_points(&self) -> f32 {
        match self.cap {
            LineCap::Butt | LineCap::Square => 4.0,
            LineCap::Round => 4.0 + 2.0 * (fan_steps(self.half, PI) + 2.0),
        }
    }

    #[cfg(test)]
    fn solid(width: f32) -> Self {
        Self::of(&Paint::new().stroke_width(width))
    }
}

/// Work buffers for [`outline_path`], reused from one stroke to the next.
#[derive(Debug, Default)]
pub struct StrokeScratch {
    /// The points of every run, back to back.
    points: Vec<Point>,
    runs: Vec<Run>,
    /// An open run with square caps added.
    extended: Vec<Point>,
    /// The run `append_pieces` is cutting.
    run: Vec<Point>,
    /// The ring being emitted.
    ring: Vec<Point>,
    dash: DashRuns,
}

/// A run of points from one `MoveTo` to the next, with whether it closed. Its points are
/// `StrokeScratch::points[start..end]`.
#[derive(Debug)]
struct Run {
    start: usize,
    end: usize,
    closed: bool,
}

/// Where a stroke's rings go, and the buffers they are built in.
struct Out<'a> {
    sink: &'a mut dyn FnMut(&[Point]),
    ring: &'a mut Vec<Point>,
    run: &'a mut Vec<Point>,
    extended: &'a mut Vec<Point>,
}

/// The outline of `path` stroked in `style`, as one path to fill with the non-zero rule.
/// `commands` is a buffer to reuse, cleared first. `scratch` holds the work buffers.
///
/// ```
/// use aurea_raster::geometry::path::{Path, PathCommand};
/// use aurea_raster::geometry::point::Point;
/// use aurea_raster::geometry::rect::Rect;
/// use aurea_raster::paint::Paint;
/// use aurea_raster::raster::stroke::{StrokeScratch, StrokeStyle, outline_path};
///
/// let mut line = Path::new();
/// line.commands.push(PathCommand::MoveTo(Point::new(0.0, 0.0)));
/// line.commands.push(PathCommand::LineTo(Point::new(10.0, 0.0)));
/// let style = StrokeStyle::of(&Paint::new().stroke_width(2.0));
/// let outline = outline_path(&line, &style, Vec::new(), &mut StrokeScratch::default());
/// assert_eq!(outline.bounds(), Some(Rect::new(0.0, -1.0, 10.0, 2.0)));
/// ```
pub fn outline_path(
    path: &Path,
    style: &StrokeStyle,
    mut commands: Vec<PathCommand>,
    scratch: &mut StrokeScratch,
) -> Path {
    commands.clear();
    let mut union = Path {
        commands,
        fill_rule: FillRule::NonZero,
    };
    stroke(path, style, scratch, &mut |ring: &[Point]| {
        join_ring(&mut union, ring)
    });
    union
}

/// The outline of `path` stroked in `style`, as convex pieces to fill.
#[cfg(test)]
fn outline(path: &Path, style: &StrokeStyle) -> Vec<Path> {
    let mut pieces = Vec::new();
    stroke(
        path,
        style,
        &mut StrokeScratch::default(),
        &mut |ring: &[Point]| pieces.push(polygon(ring)),
    );
    pieces
}

/// Calls `sink` with each closed ring of the stroke, in order.
fn stroke(path: &Path, style: &StrokeStyle, s: &mut StrokeScratch, sink: &mut dyn FnMut(&[Point])) {
    let StrokeScratch {
        points,
        runs,
        extended,
        run,
        ring,
        dash: dashed,
    } = s;
    flatten_into(path, points, runs);
    if style.dash.is_none() {
        cut_far(points, runs);
    }
    dedup_runs(points, runs);
    let mut out = Out {
        sink,
        ring,
        run,
        extended,
    };
    let dash = match style.cap {
        LineCap::Butt => style.dash,
        LineCap::Round | LineCap::Square => style.dash.map(Dash::with_dots),
    };
    let reach = style.reach();
    for r in runs.iter() {
        let run_points = &points[r.start..r.end];
        if run_points.len() < 2 {
            if let Some(&dot) = run_points.first() {
                push_dot(&mut out, dot, style);
            }
            continue;
        }
        match dash.filter(|d| dashes_fit(run_points, r.closed, d, style)) {
            Some(pattern) => {
                dashes(run_points, r.closed, &pattern, reach, dashed);
                for piece in dashed.iter() {
                    outline_open(&mut out, piece, style);
                }
            }
            None if r.closed => append_pieces(&mut out, run_points, style, true),
            None => outline_open(&mut out, run_points, style),
        }
    }
}

/// Splits a path into runs of straight points in `points`, subdividing any curves.
fn flatten_into(path: &Path, points: &mut Vec<Point>, runs: &mut Vec<Run>) {
    points.clear();
    runs.clear();
    let mut start = 0;
    // where the next command starts from, none before the first
    let mut cursor = None;

    for command in path.commands.iter().filter_map(|c| c.drawn()) {
        // drawing goes on from the start of a contour that was closed
        let from = |points: &mut Vec<Point>, first: Point| {
            let from = cursor.unwrap_or(first);
            if points.len() == start {
                points.push(from);
            }
            from
        };
        match command {
            PathCommand::MoveTo(p) => {
                push_run(points, runs, &mut start, false);
                cursor = Some(p);
                points.push(p);
            }
            PathCommand::LineTo(p) => {
                from(points, p);
                cursor = Some(p);
                points.push(p);
            }
            PathCommand::QuadTo(c, p) => {
                let from = from(points, c);
                let steps = quad_steps(from, c, p);
                for i in 1..=steps {
                    let t = f32::from(i) / f32::from(steps);
                    points.push(quadratic(from, c, p, t));
                }
                cursor = Some(p);
            }
            PathCommand::CubicTo(c1, c2, p) => {
                let from = from(points, c1);
                let steps = cubic_steps(from, c1, c2, p);
                for i in 1..=steps {
                    let t = f32::from(i) / f32::from(steps);
                    points.push(cubic(from, c1, c2, p, t));
                }
                cursor = Some(p);
            }
            PathCommand::Close => {
                cursor = points[start..].first().copied().or(cursor);
                push_run(points, runs, &mut start, true);
            }
        }
    }
    push_run(points, runs, &mut start, false);
}

/// Leaves out what is past [`FAR`], where a stroke cannot be placed well and is not seen. A run cut
/// so becomes open ones.
fn cut_far(points: &mut Vec<Point>, runs: &mut Vec<Run>) {
    let is_far = |p: &Point| p.x.abs() > FAR || p.y.abs() > FAR;
    if !points.iter().any(is_far) {
        return;
    }
    let (all, whole) = (take(points), take(runs));
    let mut start = 0;
    for run in whole {
        let old = &all[run.start..run.end];
        let Some(first) = old.iter().position(is_far) else {
            points.extend_from_slice(old);
            push_run(points, runs, &mut start, run.closed);
            continue;
        };
        // a closed one is cut open at a point that is not seen
        let (first, lines) = if run.closed {
            (first, old.len())
        } else {
            (0, old.len() - 1)
        };
        for i in first..first + lines {
            let (a, b) = (old[i % old.len()], old[(i + 1) % old.len()]);
            let part = near_part(a, b);
            if part.is_none_or(|(from, _)| from != a) {
                push_run(points, runs, &mut start, false);
            }
            let Some((from, to)) = part else {
                continue;
            };
            if points.len() == start {
                points.push(from);
            }
            points.push(to);
        }
        push_run(points, runs, &mut start, false);
    }
}

/// Keeps the run from `start` if it has two points, otherwise drops it.
fn push_run(points: &mut Vec<Point>, runs: &mut Vec<Run>, start: &mut usize, closed: bool) {
    if points.len() - *start >= 2 {
        runs.push(Run {
            start: *start,
            end: points.len(),
            closed,
        });
    } else {
        points.truncate(*start);
    }
    *start = points.len();
}

/// Drops each run's repeated points in place, and a closing point that repeats its start.
fn dedup_runs(points: &mut [Point], runs: &mut [Run]) {
    let mut w = 0;
    for run in runs.iter_mut() {
        let start = w;
        for i in run.start..run.end {
            let p = points[i];
            if w == start || !near(points[w - 1], p) {
                points[w] = p;
                w += 1;
            }
        }
        if run.closed && w - start > 2 && near(points[start], points[w - 1]) {
            w -= 1;
        }
        run.start = start;
        run.end = w;
    }
}

/// Joins one ring into `union`, wound the same way as every other.
fn join_ring(union: &mut Path, ring: &[Point]) {
    if ring.is_empty() {
        return;
    }
    let n = ring.len();
    let forward = signed_area(ring) >= 0.0;
    let at = |i: usize| if forward { ring[i] } else { ring[n - 1 - i] };
    union.commands.push(PathCommand::MoveTo(at(0)));
    union
        .commands
        .extend((1..n).map(|i| PathCommand::LineTo(at(i))));
    union.commands.push(PathCommand::Close);
}

fn signed_area(points: &[Point]) -> f32 {
    let n = points.len();
    (0..n)
        .map(|i| {
            let (a, b) = (points[i], points[(i + 1) % n]);
            a.x * b.y - b.x * a.y
        })
        .sum()
}

fn send(out: &mut Out<'_>, ring: &[Point]) {
    (out.sink)(ring);
}

fn outline_open(out: &mut Out<'_>, points: &[Point], style: &StrokeStyle) {
    if points.len() < 2 {
        return;
    }
    if style.cap == LineCap::Square {
        let mut extended = take(&mut *out.extended);
        extended.clear();
        extended.extend_from_slice(points);
        extend_end(&mut extended, style.half, true);
        extend_end(&mut extended, style.half, false);
        append_pieces(out, &extended, style, false);
        *out.extended = extended;
        return;
    }
    append_pieces(out, points, style, false);
    if style.cap == LineCap::Round {
        let last = points.len() - 1;
        push_round_cap(out, points[1], points[0], style.half);
        push_round_cap(out, points[last - 1], points[last], style.half);
    }
}

fn extend_end(points: &mut [Point], by: f32, first: bool) {
    let last = points.len() - 1;
    let (from, end) = if first { (1, 0) } else { (last - 1, last) };
    if let Some((dx, dy)) = unit(points[from], points[end]) {
        points[end] = Point::new(points[end].x + dx * by, points[end].y + dy * by);
    }
}

fn push_round_cap(out: &mut Out<'_>, from: Point, end: Point, half: f32) {
    let Some((dx, dy)) = unit(from, end) else {
        return;
    };
    let facing = atan2(dy, dx);
    fan(out, end, half, facing - PI / 2.0, PI);
}

fn push_dot(out: &mut Out<'_>, at: Point, style: &StrokeStyle) {
    let h = style.half;
    match style.cap {
        LineCap::Butt => {}
        LineCap::Round => fan(out, at, h, 0.0, 2.0 * PI),
        LineCap::Square => send(
            out,
            &[
                Point::new(at.x - h, at.y - h),
                Point::new(at.x + h, at.y - h),
                Point::new(at.x + h, at.y + h),
                Point::new(at.x - h, at.y + h),
            ],
        ),
    }
}

/// How many lines a fan of `radius` turns through `sweep` in.
fn fan_steps(radius: f32, sweep: f32) -> f32 {
    let step = 2.0 * acos(1.0 - (0.05 / radius.max(0.05)).min(1.0));
    ceil(sweep.abs() / step.max(1e-3)).clamp(4.0, 256.0)
}

fn fan(out: &mut Out<'_>, center: Point, radius: f32, from: f32, sweep: f32) {
    let steps = fan_steps(radius, sweep);
    let ring = &mut *out.ring;
    ring.clear();
    ring.push(center);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let count = steps as u32;
    for i in 0..=count {
        #[allow(clippy::cast_precision_loss)]
        let angle = from + sweep * (i as f32) / steps;
        ring.push(Point::new(
            center.x + radius * cos(angle),
            center.y + radius * sin(angle),
        ));
    }
    (out.sink)(ring.as_slice());
}

/// The dashed runs of one subpath: their points back to back, and where each run starts and ends
/// in `points`.
#[derive(Debug, Default)]
struct DashRuns {
    points: Vec<Point>,
    starts: Vec<usize>,
    ends: Vec<usize>,
}

impl DashRuns {
    fn clear(&mut self) {
        self.points.clear();
        self.starts.clear();
        self.ends.clear();
    }

    fn iter(&self) -> impl Iterator<Item = &[Point]> {
        self.starts
            .iter()
            .zip(&self.ends)
            .map(|(&start, &end)| &self.points[start..end])
    }
}

/// The most pattern repeats dashed along one subpath.
const MAX_DASH_REPEATS: f32 = 100_000.0;

/// The most points the dashes of one subpath are outlined with: wide round caps take hundreds each.
const MAX_DASH_POINTS: f32 = 4_000_000.0;

/// No picture is wider or taller, so nothing outside `0..SIDE` is seen. The same for each part of a
/// picture, so its parts agree.
const SIDE: f32 = 65_536.0;

/// How far along the line from `a` to `b`, of `length`, it comes within `reach` of a picture, and
/// how far along it leaves. Both `length` when it never does.
fn seen(a: Point, b: Point, length: f32, reach: f32) -> (f32, f32) {
    let inside = -reach..=SIDE + reach;
    if [a.x, a.y, b.x, b.y].iter().all(|v| inside.contains(v)) {
        return (0.0, length);
    }
    let (mut enter, mut leave) = (0.0_f32, 1.0_f32);
    for (from, to) in [(a.x, b.x), (a.y, b.y)] {
        let along = |edge: f32| (edge - from) / (to - from);
        let (near, far) = (-reach, SIDE + reach);
        if from == to {
            if from < near || from > far {
                return (length, length);
            }
            continue;
        }
        let (first, last) = if from < to { (near, far) } else { (far, near) };
        enter = enter.max(along(first));
        leave = leave.min(along(last));
    }
    if enter < leave {
        (enter * length, leave * length)
    } else {
        (length, length)
    }
}

/// Whether `points` is short enough to dash with `dash`; otherwise it strokes solid.
fn dashes_fit(points: &[Point], closed: bool, dash: &Dash, style: &StrokeStyle) -> bool {
    let reach = style.reach();
    let period: f32 = dash.lengths().iter().sum();
    let edge = |(a, b): (&Point, &Point)| {
        let (enter, leave) = seen(*a, *b, hypot(b.x - a.x, b.y - a.y), reach);
        leave - enter
    };
    let open: f32 = points.iter().zip(&points[1..]).map(edge).sum();
    let last = closed.then(|| edge((&points[points.len() - 1], &points[0])));
    let repeats = (open + last.unwrap_or(0.0)) / period;
    let dashes = dash.lengths().len().div_ceil(2) as f32;
    repeats <= MAX_DASH_REPEATS && repeats * dashes * style.dash_points() <= MAX_DASH_POINTS
}

/// Splits `points` into the on-runs of `dash` into `runs`, which is cleared first.
fn dashes(points: &[Point], closed: bool, dash: &Dash, reach: f32, runs: &mut DashRuns) {
    runs.clear();
    let mut dasher = Dasher::new(dash, points[0], runs);
    let count = if closed {
        points.len()
    } else {
        points.len() - 1
    };
    // Whether the anchored pattern is currently mirrored, on an edge going left or up.
    let mut mirrored = false;
    for i in 0..count {
        let (a, b) = (points[i], points[(i + 1) % points.len()]);
        if dash.along_edges {
            let backward = runs_backward(a, b);
            let along = if (b.x - a.x).abs() >= (b.y - a.y).abs() {
                a.x
            } else {
                a.y
            };
            dasher.restart(mirrored_phase(dash, along, backward), a);
        } else if dash.anchored && on_axis(a, b) {
            // The grid of `x + y` is the travelled length along an axis only; a slanted edge
            // carries the pattern on, so a restart never cuts a dash short.
            let backward = (b.x - a.x) + (b.y - a.y) < 0.0;
            if backward != mirrored {
                dasher.restart(mirrored_phase(dash, a.x + a.y, backward), a);
            }
            mirrored = backward;
        }
        dasher.segment(a, b, reach);
    }
    dasher.finish();
}

/// Whether the edge runs along an axis.
fn on_axis(a: Point, b: Point) -> bool {
    (b.x - a.x).abs() < 1e-3 || (b.y - a.y).abs() < 1e-3
}

/// Whether the edge runs left or up along its own axis.
fn runs_backward(a: Point, b: Point) -> bool {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    if dx.abs() >= dy.abs() {
        dx < 0.0
    } else {
        dy < 0.0
    }
}

/// Where the pattern stands at `along` on the grid. Going left or up it is mirrored about the
/// first dash, so that dash keeps its place and the rest still read forward along the edge.
fn mirrored_phase(dash: &Dash, along: f32, backward: bool) -> f32 {
    if backward {
        dash.lengths()[0] - dash.offset - along
    } else {
        dash.offset + along
    }
}

struct Dasher<'d> {
    lengths: &'d [f32],
    period: f32,
    index: usize,
    left: f32,
    /// Where the open run starts in `runs.points`.
    open: usize,
    runs: &'d mut DashRuns,
}

impl<'d> Dasher<'d> {
    fn new(dash: &'d Dash, start: Point, runs: &'d mut DashRuns) -> Self {
        let lengths = dash.lengths();
        let period: f32 = lengths.iter().sum();
        let mut dasher = Self {
            lengths,
            period,
            index: 0,
            left: lengths[0],
            open: 0,
            runs,
        };
        let phase = if dash.anchored {
            dash.offset + start.x + start.y
        } else {
            dash.offset
        };
        dasher.seat(phase, start);
        dasher
    }

    /// Ends the run in progress at `at` and stands the pattern at `phase` from there.
    fn restart(&mut self, phase: f32, at: Point) {
        if self.on() {
            self.close_run();
        }
        (self.index, self.left) = (0, self.lengths[0]);
        self.seat(phase, at);
    }

    /// Moves `phase` into the pattern from its start, opening a run at `at` when that is on.
    fn seat(&mut self, phase: f32, at: Point) {
        let mut skip = if phase.is_finite() {
            rem_euclid(phase, self.period)
        } else {
            0.0
        };
        while skip >= self.left {
            skip -= self.left;
            self.advance();
        }
        self.left -= skip;
        if self.on() {
            self.open_run(at);
        }
    }

    fn on(&self) -> bool {
        self.index.is_multiple_of(2)
    }

    fn advance(&mut self) {
        self.index = (self.index + 1) % self.lengths.len();
        self.left = self.lengths[self.index];
    }

    fn open_run(&mut self, at: Point) {
        self.open = self.runs.points.len();
        self.runs.points.push(at);
    }

    /// Dashes the line from `a` to `b` where it is seen, and only moves the pattern on elsewhere.
    fn segment(&mut self, a: Point, b: Point, reach: f32) {
        let length = hypot(b.x - a.x, b.y - a.y);
        let (enter, leave) = seen(a, b, length, reach);
        if enter == 0.0 && leave == length {
            self.walk(a, b, length);
            return;
        }
        let at = |along: f32| {
            let t = along / length;
            Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
        };
        let from = if enter > 0.0 { at(enter) } else { a };
        let to = if leave < length { at(leave) } else { b };
        if enter > 0.0 {
            self.skip(enter, from);
        }
        if enter < leave {
            self.walk(from, to, leave - enter);
        }
        if leave < length {
            self.skip(length - leave, b);
        }
    }

    /// Moves the pattern on by `distance`, to stand at `at`.
    fn skip(&mut self, distance: f32, at: Point) {
        let before: f32 = self.lengths[..=self.index].iter().sum();
        self.restart(before - self.left + distance, at);
    }

    fn walk(&mut self, mut a: Point, b: Point, mut remaining: f32) {
        while remaining > 0.0 {
            let step = self.left.min(remaining);
            let t = step / remaining;
            a = Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
            remaining -= step;
            self.left -= step;
            // two points this close have no direction between them
            let last = self.runs.points.last();
            if self.on() && !last.is_some_and(|&last| near(last, a)) {
                self.runs.points.push(a);
            }
            if self.left <= 1e-6 {
                self.boundary(a);
            }
        }
    }

    fn boundary(&mut self, at: Point) {
        if self.on() {
            self.close_run();
        }
        self.advance();
        if self.on() {
            self.open_run(at);
        }
    }

    /// Keeps the open run if it has two points, otherwise drops it.
    fn close_run(&mut self) {
        let end = self.runs.points.len();
        if end - self.open >= 2 {
            self.runs.starts.push(self.open);
            self.runs.ends.push(end);
        } else {
            self.runs.points.truncate(self.open);
        }
    }

    fn finish(mut self) {
        if self.on() {
            self.close_run();
        }
    }
}

fn near(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() < 1e-4 && (a.y - b.y).abs() < 1e-4
}

const MAX_RUN: usize = 48;

/// Cosine of the largest turn, about 26 degrees, still read as part of a smooth curve.
const SMOOTH_TURN: f32 = 0.9;

fn append_pieces(out: &mut Out<'_>, points: &[Point], style: &StrokeStyle, closed: bool) {
    let half = style.half;
    let segments = if closed {
        points.len()
    } else {
        points.len() - 1
    };
    if segments == 0 {
        return;
    }

    // A run carries on smoothly from the point before it, and into the point after it, so runs
    // side by side and the two ends of a closed path meet without a gap.
    let last = points.len() - 1;
    let mut before = (closed && wedge_side(points[last], points[0], points[1], half).is_none())
        .then_some(points[last]);
    let mut run = take(&mut *out.run);
    run.clear();
    run.push(points[0]);
    for i in 0..segments {
        let next = points[(i + 1) % points.len()];
        run.push(next);

        let is_last = i + 1 == segments;
        if is_last && !closed {
            continue;
        }

        let following = following_of(points, i);
        if let Some(outward) = wedge_side(points[i], next, following, half) {
            outline_run(out, &run, half, (before, None));
            push_join(out, (points[i], next, following), style, outward);
            run.clear();
            run.push(next);
            before = None;
        } else if run.len() >= MAX_RUN {
            outline_run(out, &run, half, (before, Some(following)));
            run.clear();
            run.push(next);
            before = Some(points[i]);
        }
    }
    outline_run(out, &run, half, (before, closed.then_some(points[1])));
    *out.run = run;
}

fn following_of(points: &[Point], i: usize) -> Point {
    points[(i + 2) % points.len()]
}

/// Emits one ring around `run`: its left side forward, then its right side back. `before` and
/// `after` are the points either side of the run, if any. Each point moves out once, along the
/// bisector of its two segments, so the sides of a curve don't cross themselves, which would
/// count their edges twice.
fn outline_run(
    out: &mut Out<'_>,
    run: &[Point],
    half: f32,
    (before, after): (Option<Point>, Option<Point>),
) {
    if run.len() < 2 {
        return;
    }
    let ring = &mut *out.ring;
    ring.clear();
    let offset_at = |i: usize| {
        let previous = if i == 0 { before } else { Some(run[i - 1]) };
        let next = run.get(i + 1).copied().or(after);
        let at = run[i];
        let n1 = previous.and_then(|p| normal_of(p, at, half));
        let n2 = next.and_then(|n| normal_of(at, n, half));
        match (n1, n2) {
            (Some(a), Some(b)) => {
                let meet = 1.0 + (a.x * b.x + a.y * b.y) / (half * half);
                (meet > 0.25).then(|| Point::new((a.x + b.x) / meet, (a.y + b.y) / meet))
            }
            (one, other) => one.or(other),
        }
    };
    for (i, at) in run.iter().enumerate() {
        if let Some(n) = offset_at(i) {
            ring.push(Point::new(at.x + n.x, at.y + n.y));
        }
    }
    if ring.is_empty() {
        return;
    }
    if ring.len() == run.len() {
        // Every point moved out, so its other side is the mirror image: no need to work it out again.
        for (i, at) in run.iter().enumerate().rev() {
            let out = ring[i];
            ring.push(Point::new(2.0 * at.x - out.x, 2.0 * at.y - out.y));
        }
    } else {
        for (i, at) in run.iter().enumerate().rev() {
            if let Some(n) = offset_at(i) {
                ring.push(Point::new(at.x - n.x, at.y - n.y));
            }
        }
    }
    (out.sink)(ring.as_slice());
}

fn push_join(
    out: &mut Out<'_>,
    (previous, corner, following): (Point, Point, Point),
    style: &StrokeStyle,
    outward: f32,
) {
    let half = style.half;
    let (Some(n1), Some(n2)) = (
        normal_of(previous, corner, half),
        normal_of(corner, following, half),
    ) else {
        return;
    };
    let a = Point::new(corner.x + outward * n1.x, corner.y + outward * n1.y);
    let b = Point::new(corner.x + outward * n2.x, corner.y + outward * n2.y);
    match style.join {
        LineJoin::Round => {
            let from = atan2(a.y - corner.y, a.x - corner.x);
            let to = atan2(b.y - corner.y, b.x - corner.x);
            let mut sweep = (to - from).abs();
            if sweep > PI {
                sweep = 2.0 * PI - sweep;
            }
            // round the front of the corner, which is all that tells the sides of a turn back apart
            fan(out, corner, half, from, -outward * sweep);
        }
        LineJoin::Miter => match miter_tip(corner, (n1, n2), half, style.miter_limit) {
            Some((tx, ty)) => send(
                out,
                &[
                    corner,
                    a,
                    Point::new(corner.x + outward * tx, corner.y + outward * ty),
                    b,
                ],
            ),
            None => send(out, &[corner, a, b]),
        },
        LineJoin::Bevel => send(out, &[corner, a, b]),
    }
}

fn miter_tip(
    _corner: Point,
    (n1, n2): (Point, Point),
    half: f32,
    limit: f32,
) -> Option<(f32, f32)> {
    let cos = (n1.x * n2.x + n1.y * n2.y) / (half * half);
    let denominator = 1.0 + cos;
    if denominator <= f32::EPSILON {
        return None;
    }
    if sqrt(2.0 / denominator) > limit {
        return None;
    }
    Some(((n1.x + n2.x) / denominator, (n1.y + n2.y) / denominator))
}

fn wedge_side(previous: Point, corner: Point, following: Point, half: f32) -> Option<f32> {
    let (d1x, d1y) = unit(previous, corner)?;
    let (d2x, d2y) = unit(corner, following)?;

    let cross = d1x * d2y - d1y * d2x;
    let dot = (d1x * d2x + d1y * d2y).clamp(-1.0, 1.0);

    let denominator = 1.0 + dot;
    if denominator <= f32::EPSILON {
        return Some(if cross > 0.0 { -1.0 } else { 1.0 });
    }
    let notch = half * (cross.abs() / denominator);
    if notch < 0.33 {
        return None;
    }
    // A gentle turn between long enough segments is a flattened curve: the bisector offset
    // follows it, while cutting here would overlap the pieces and count their edges twice.
    let shorter = hypot(corner.x - previous.x, corner.y - previous.y)
        .min(hypot(following.x - corner.x, following.y - corner.y));
    if dot >= SMOOTH_TURN && notch <= shorter * 0.5 {
        return None;
    }
    Some(if cross > 0.0 { -1.0 } else { 1.0 })
}

fn unit(a: Point, b: Point) -> Option<(f32, f32)> {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let length = hypot(dx, dy);
    if length < 1e-6 {
        return None;
    }
    Some((dx / length, dy / length))
}

#[cfg(test)]
fn polygon(points: &[Point]) -> Path {
    let mut path = Path::new();
    let Some(first) = points.first() else {
        return path;
    };
    path.commands.push(PathCommand::MoveTo(*first));
    for point in points.iter().skip(1) {
        path.commands.push(PathCommand::LineTo(*point));
    }
    path.commands.push(PathCommand::Close);
    path
}

fn normal_of(a: Point, b: Point, half: f32) -> Option<Point> {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let length = hypot(dx, dy);
    if length < 1e-6 {
        return None;
    }
    Some(Point::new(-dy / length * half, dx / length * half))
}

fn quadratic(p0: Point, p1: Point, p2: Point, t: f32) -> Point {
    let mt = 1.0 - t;
    Point::new(
        mt * mt * p0.x + 2.0 * mt * t * p1.x + t * t * p2.x,
        mt * mt * p0.y + 2.0 * mt * t * p1.y + t * t * p2.y,
    )
}

fn cubic(p0: Point, p1: Point, p2: Point, p3: Point, t: f32) -> Point {
    let mt = 1.0 - t;
    let a = mt * mt * mt;
    let b = 3.0 * mt * mt * t;
    let c = 3.0 * mt * t * t;
    let d = t * t * t;
    Point::new(
        a * p0.x + b * p1.x + c * p2.x + d * p3.x,
        a * p0.y + b * p1.y + c * p2.y + d * p3.y,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::round;
    use alloc::vec;

    fn outlined(path: &Path, style: &StrokeStyle) -> Path {
        outline_path(path, style, Vec::new(), &mut StrokeScratch::default())
    }
    use crate::clip::ClipBox;
    use crate::paint::BlendMode;
    use crate::paint::color::Color;
    use crate::raster::band::Band;
    use crate::raster::fill::{PathScratch, fill_path};

    #[test]
    fn dashes_of_no_length_are_dots_when_they_have_caps() {
        let boxes = |cap: LineCap| {
            let style = StrokeStyle {
                cap,
                dash: Dash::new(&[0.0, 10.0], 5.0),
                ..StrokeStyle::solid(4.0)
            };
            outlined(&line(&[(0.0, 8.0), (40.0, 8.0)]), &style).bounds()
        };
        assert_eq!(boxes(LineCap::Butt), None);
        let bounds = boxes(LineCap::Round).expect("dots");
        // from the left side of the dot at 5 to the right side of the one at 35
        assert!((bounds.x - 3.0).abs() < 0.1 && (bounds.right() - 37.0).abs() < 0.1);
    }

    #[test]
    fn a_round_join_goes_round_the_front_of_a_turn_back() {
        let style = StrokeStyle {
            join: LineJoin::Round,
            ..StrokeStyle::solid(8.0)
        };
        for turn in 0..32_u8 {
            let angle = f32::from(turn) * PI / 16.0;
            let tip = (50.0 + 30.0 * cos(angle), 50.0 + 30.0 * sin(angle));
            let outline = outlined(&line(&[(50.0, 50.0), tip, (50.0, 50.0)]), &style);
            let along = |p: Point| (p.x - 50.0) * cos(angle) + (p.y - 50.0) * sin(angle);
            let points = outline.commands.iter().map(|command| match *command {
                PathCommand::MoveTo(p) | PathCommand::LineTo(p) => along(p),
                _ => 0.0,
            });
            let front = points.fold(0.0, f32::max);
            assert!((front - 34.0).abs() < 0.1, "{turn}: {front}");
        }
    }

    #[test]
    fn a_stroke_from_far_away_is_where_a_near_one_is() {
        let filled = |to: f32| {
            let path = line(&[(-to, -to * 0.5), (to, to * 0.5 + 8.0)]);
            let mut px = vec![0_u32; 64 * 32];
            fill_path(
                &outlined(&path, &StrokeStyle::solid(3.0)),
                Color::rgb(255, 255, 255),
                BlendMode::Normal,
                &mut Band::whole(&mut px),
                64,
                ClipBox::surface(64, 32),
                &mut PathScratch::default(),
            );
            px
        };
        let near = filled(1e5);
        for far in [1e6, 1e7] {
            let worst = near.iter().zip(filled(far));
            let worst = worst.map(|(a, b)| (a >> 24).abs_diff(b >> 24)).max();
            assert!(worst.is_some_and(|worst| worst < 4), "{far}: {worst:?}");
        }
    }

    #[test]
    fn wide_round_dashes_stay_within_their_points() {
        let mut line = Path::new();
        line.commands
            .push(PathCommand::MoveTo(Point::new(0.0, 0.0)));
        line.commands
            .push(PathCommand::LineTo(Point::new(60_000.0, 0.0)));
        let paint = Paint::new()
            .stroke_width(4000.0)
            .line_cap(LineCap::Round)
            .dash(&[1.0, 1.0], 0.0);
        let outline = outline_path(
            &line,
            &StrokeStyle::of(&paint),
            Vec::new(),
            &mut StrokeScratch::default(),
        );
        assert!((outline.commands.len() as f32) < MAX_DASH_POINTS);
    }

    #[test]
    fn only_dashes_in_a_picture_are_cut() {
        let pieces = |to: f32, length: f32| {
            let style = StrokeStyle {
                dash: Dash::new(&[length], 0.0),
                ..StrokeStyle::solid(2.0)
            };
            let outline = outlined(&line(&[(0.0, 8.0), (to, 8.0)]), &style);
            outline
                .commands
                .iter()
                .filter(|c| matches!(c, PathCommand::MoveTo(_)))
                .count()
        };
        assert_eq!(pieces(40.0, 2.0), 10);
        let most = pieces(1e6, 2.0);
        assert!(pieces(1e30, 2.0).abs_diff(most) <= 2);
        // too many to tell apart, so it is solid
        assert_eq!(pieces(40.0, 1e-6), 1);
        assert_eq!(pieces(40.0, f32::MAX), 1);
    }

    fn line(points: &[(f32, f32)]) -> Path {
        let mut path = Path::new();
        let mut first = true;
        for (x, y) in points {
            let p = Point::new(*x, *y);
            if first {
                path.commands.push(PathCommand::MoveTo(p));
                first = false;
            } else {
                path.commands.push(PathCommand::LineTo(p));
            }
        }
        path
    }

    fn points_of(pieces: &[Path]) -> Vec<Point> {
        pieces
            .iter()
            .flat_map(|p| p.commands.iter())
            .filter_map(|c| match c {
                PathCommand::MoveTo(p) | PathCommand::LineTo(p) => Some(*p),
                _ => None,
            })
            .collect()
    }

    /// The largest difference of `path` stroked `width` wide from the ring around a circle of
    /// `radius`, using a 16 by 16 sample grid per pixel.
    fn worst_from_ring(radius: f32, width: f32) -> f32 {
        const SIDE: u32 = 128;
        let center = Point::new(64.25, 63.5);
        let mut path = Path::new();
        path.arc(center, radius, (0.0, 2.0 * PI), false);
        path.commands.push(PathCommand::Close);
        let outline = outlined(&path, &StrokeStyle::solid(width));
        let mut px = vec![0_u32; (SIDE * SIDE) as usize];
        fill_path(
            &outline,
            Color::rgb(255, 255, 255),
            BlendMode::Normal,
            &mut Band::whole(&mut px),
            SIDE,
            ClipBox::surface(SIDE, SIDE),
            &mut PathScratch::default(),
        );
        let (inner, outer) = (radius - width / 2.0, radius + width / 2.0);
        let mut worst = 0.0_f32;
        for y in 0..SIDE {
            for x in 0..SIDE {
                let mut inside = 0.0;
                for (sx, sy) in (0..16).flat_map(|sy| (0..16).map(move |sx| (sx, sy))) {
                    let dx = x as f32 + (sx as f32 + 0.5) / 16.0 - center.x;
                    let dy = y as f32 + (sy as f32 + 0.5) / 16.0 - center.y;
                    let d = hypot(dx, dy);
                    if d >= inner && d <= outer {
                        inside += 255.0 / 256.0;
                    }
                }
                let drawn = (px[(y * SIDE + x) as usize] >> 24) as f32;
                worst = worst.max((drawn - inside).abs());
            }
        }
        worst
    }

    #[test]
    fn a_stroked_curve_stays_near_its_true_coverage() {
        for radius in [4.42, 5.0, 11.5, 40.0] {
            for width in [1.0, 1.5, 3.0, 3.47] {
                let worst = worst_from_ring(radius, width);
                assert!(worst <= 32.0, "{radius}, {width}: {worst}");
            }
        }
    }

    #[test]
    fn a_wide_stroked_curve_stays_near_its_true_coverage() {
        // half the width is a good part of the radius: the inner side must not count twice
        for (radius, width) in [(33.2, 37.08), (22.8, 28.44), (40.0, 20.0)] {
            let worst = worst_from_ring(radius, width);
            assert!(worst <= 32.0, "{radius}, {width}: {worst}");
        }
    }

    fn styled(width: f32, paint: Paint) -> StrokeStyle {
        StrokeStyle::of(&paint.stroke_width(width))
    }

    #[test]
    fn a_round_join_stays_within_half_the_width_of_the_corner() {
        let v = line(&[(0.0, 0.0), (20.0, 0.0), (10.0, 17.320_508)]);
        let pieces = outline(&v, &styled(4.0, Paint::new().line_join(LineJoin::Round)));
        let corner = Point::new(20.0, 0.0);
        let far = points_of(&pieces)
            .iter()
            .filter(|p| p.x > 19.0)
            .map(|p| hypot(p.x - corner.x, p.y - corner.y))
            .fold(0.0f32, f32::max);
        assert!(far <= 2.0 + 1e-3, "got {far}");
    }

    #[test]
    fn the_joined_outline_winds_every_piece_one_way() {
        let v = line(&[(0.0, 0.0), (20.0, 0.0), (10.0, 17.320_508), (30.0, 30.0)]);
        let style = styled(
            4.0,
            Paint::new()
                .line_join(LineJoin::Round)
                .line_cap(LineCap::Round),
        );
        let union = outlined(&v, &style);
        assert_eq!(union.fill_rule, FillRule::NonZero);
        let mut rings: Vec<Vec<Point>> = Vec::new();
        for command in &union.commands {
            match *command {
                PathCommand::MoveTo(p) => rings.push(vec![p]),
                PathCommand::LineTo(p) => rings.last_mut().expect("a ring").push(p),
                _ => {}
            }
        }
        assert!(rings.len() > 3, "pieces, joins and caps");
        assert!(rings.iter().all(|ring| signed_area(ring) >= 0.0));
    }

    #[test]
    fn dashes_along_edges_sit_in_the_same_screen_places_on_every_side() {
        // a clockwise square: right along the top, down, left along the bottom, up
        let square = [
            Point::new(1.0, 2.0),
            Point::new(31.0, 2.0),
            Point::new(31.0, 32.0),
            Point::new(1.0, 32.0),
        ];
        let dash = Dash::new(&[4.0, 3.0], 2.5).expect("pattern").along_edges();
        let mut runs = DashRuns::default();
        dashes(&square, true, &dash, 2.0, &mut runs);
        // each run as its span along its edge's axis, on the given side
        let spans = |on: &dyn Fn(Point) -> bool, axis: fn(Point) -> f32| {
            let hundredths = |v: f32| round(v * 100.0) / 100.0;
            let mut spans: Vec<(f32, f32)> = runs
                .iter()
                .filter(|run| run.iter().all(|p| on(*p)))
                .map(|run| {
                    let (a, b) = (axis(run[0]), axis(run[run.len() - 1]));
                    (hundredths(a.min(b)), hundredths(a.max(b)))
                })
                .collect();
            spans.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            spans
        };
        let top = spans(&|p| p.y == 2.0, |p| p.x);
        let bottom = spans(&|p| p.y == 32.0, |p| p.x);
        let left = spans(&|p| p.x == 1.0, |p| p.y);
        let right = spans(&|p| p.x == 31.0, |p| p.y);
        assert!(!top.is_empty() && !left.is_empty());
        // on runs sit where (offset + x) mod 7 < 4, whichever way the edge goes
        let inner = |spans: &[(f32, f32)]| {
            spans
                .iter()
                .filter(|(a, b)| *a > 1.5 && *b < 30.5)
                .copied()
                .collect::<Vec<_>>()
        };
        assert_eq!(inner(&top), inner(&bottom), "top and bottom");
        assert_eq!(inner(&left), inner(&right), "left and right");
        for (a, _) in inner(&top) {
            let phase = rem_euclid(2.5 + a, 7.0);
            assert!(
                !(0.01..=6.99).contains(&phase),
                "a dash starts on the grid: {a} {phase}"
            );
        }
    }

    #[test]
    fn anchored_dashes_keep_their_length_round_slanted_edges() {
        // a wobbly closed outline of short slanted edges, as a freehand selection has
        let points: Vec<Point> = (0..90)
            .map(|i| {
                let a = 2.0 * PI * i as f32 / 90.0;
                let r = 50.0 + 9.0 * sin(5.0 * a) + 3.0 * cos(17.0 * a);
                Point::new(70.5 + r * cos(a), 70.5 + r * sin(a))
            })
            .collect();
        let dash = Dash::new(&[6.0, 4.0], 0.0).expect("pattern").anchored();
        let mut runs = DashRuns::default();
        dashes(&points, true, &dash, 2.0, &mut runs);
        let lengths: Vec<f32> = runs
            .iter()
            .map(|run| {
                run.windows(2)
                    .map(|w| hypot(w[1].x - w[0].x, w[1].y - w[0].y))
                    .sum()
            })
            .collect();
        // only the dashes the closing point cuts may be short
        let short = lengths.iter().filter(|&&l| (l - 6.0).abs() > 0.01).count();
        assert!(short <= 2, "{lengths:?}");
    }
}
