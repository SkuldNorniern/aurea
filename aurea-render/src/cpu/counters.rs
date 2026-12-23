//! Per-frame counts and timings of the CPU rasterizer, kept while counting is on.

use core::time::Duration;

use crate::clock::Instant;
use crate::scene::command::DrawCommand;

/// Command kinds that [`FrameCounters::kinds`] times apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CommandKind {
    /// Clears.
    Clear,
    /// Rects, and columns.
    Rect,
    /// Rounded rects.
    RoundRect,
    /// Circles.
    Circle,
    /// Paths.
    Path,
    /// Glyph masks, which is how text draws.
    Glyphs,
    /// Image draws, and backdrop effects.
    Image,
    /// Gradients.
    Gradient,
    /// Shadows.
    Shadow,
    /// Textures, and anything else.
    Other,
}

impl CommandKind {
    /// Number of kinds: the length of [`FrameCounters::kinds`].
    pub const COUNT: usize = Self::Other as usize + 1;

    pub(super) fn of(command: &DrawCommand) -> Self {
        match command {
            DrawCommand::Clear(_) => Self::Clear,
            DrawCommand::DrawRect(..) | DrawCommand::DrawColumns(..) => Self::Rect,
            DrawCommand::DrawRoundRect(..) => Self::RoundRect,
            DrawCommand::DrawCircle(..) => Self::Circle,
            DrawCommand::DrawPath(..) => Self::Path,
            DrawCommand::DrawGlyphMask(..) => Self::Glyphs,
            DrawCommand::DrawImageRect(..)
            | DrawCommand::DrawImageRegion(..)
            | DrawCommand::DrawImageQuad(..)
            | DrawCommand::DrawYuv(..) => Self::Image,
            DrawCommand::FillLinearGradient(..) | DrawCommand::FillRadialGradient(..) => {
                Self::Gradient
            }
            DrawCommand::DrawShadow(..) => Self::Shadow,
            DrawCommand::Backdrop(..) => Self::Image,
            DrawCommand::DrawTexture(..) | DrawCommand::DrawTextureQuad(..) => Self::Other,
        }
    }
}

/// Runs and time of one [`CommandKind`] in a frame.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KindTiming {
    /// Commands of this kind run.
    pub count: usize,
    /// Time spent running them.
    pub time: Duration,
}

/// What the last frame did, when counting is on. Get it from
/// [`CpuRasterizer::frame_counters`](crate::CpuRasterizer::frame_counters).
///
/// Every item is in exactly one of `drawn`, `hidden` or `skipped_clean`.
///
/// ```
/// use aurea_render::{
///     Color, CommandKind, CpuRasterizer, Paint, Point, Renderer, Surface, SurfaceInfo,
/// };
///
/// let mut renderer = CpuRasterizer::with_size((0, 0));
/// renderer.init(Surface::Cpu, SurfaceInfo::with_size((64, 64), 1.0))?;
/// renderer.set_counting(true);
/// let mut ctx = renderer.begin_frame()?;
/// ctx.clear(Color::rgb(0, 0, 0))?;
/// let dot = Paint::new().color(Color::rgb(255, 255, 255));
/// ctx.draw_circle(Point::new(32.0, 32.0), 10.0, &dot)?;
/// drop(ctx);
/// renderer.end_frame()?;
///
/// let counters = renderer.frame_counters().expect("counting is on");
/// assert_eq!(counters.items, 2);
/// assert_eq!(counters.kinds[CommandKind::Circle as usize].count, 1);
/// assert_eq!(counters.drawn + counters.hidden + counters.skipped_clean, counters.items);
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameCounters {
    /// Items in the display list.
    pub items: usize,
    /// Items run.
    pub drawn: usize,
    /// Items not run because no tile they cover is dirty.
    pub skipped_clean: usize,
    /// Items not run because opaque draws above them cover them.
    pub hidden: usize,
    /// Dirty tiles this frame.
    pub dirty_tiles: usize,
    /// Per [`CommandKind`], indexed by `kind as usize`. Time covers the runs only.
    pub kinds: [KindTiming; CommandKind::COUNT],
    /// Wall time of finishing the frame.
    pub total: Duration,
}

impl FrameCounters {
    fn record(&mut self, kind: CommandKind, started: Option<Instant>) {
        self.drawn += 1;
        let timing = &mut self.kinds[kind as usize];
        timing.count += 1;
        if let Some(t) = started {
            timing.time += t.elapsed();
        }
    }
}

/// The frame's counters, or nothing when counting is off. Keeps the per-item branches out of
/// `render_frame`.
pub(super) struct Tally<'a>(pub(super) Option<&'a mut FrameCounters>);

impl Tally<'_> {
    /// The time a run starts at; `None` when counting is off, so no clock is read.
    pub(super) fn start(&self) -> Option<Instant> {
        self.0.is_some().then(Instant::now)
    }

    pub(super) fn set_items(&mut self, items: usize) {
        if let Some(c) = &mut self.0 {
            c.items = items;
        }
    }

    pub(super) fn set_dirty_tiles(&mut self, dirty: &[bool]) {
        if let Some(c) = &mut self.0 {
            c.dirty_tiles = dirty.iter().filter(|d| **d).count();
        }
    }

    /// An item not run: hidden if `occluded`, else clean.
    pub(super) fn skip(&mut self, occluded: bool) {
        if let Some(c) = &mut self.0 {
            if occluded {
                c.hidden += 1;
            } else {
                c.skipped_clean += 1;
            }
        }
    }

    /// A clear: run, or hidden when a later opaque draw covers it.
    pub(super) fn clear(&mut self, runs: bool, started: Option<Instant>) {
        if runs {
            self.ran(CommandKind::Clear, started);
        } else {
            self.skip(true);
        }
    }

    pub(super) fn ran(&mut self, kind: CommandKind, started: Option<Instant>) {
        if let Some(c) = &mut self.0 {
            c.record(kind, started);
        }
    }
}
