//! Paint: what a draw uses for colour, fill or stroke, dashes and blend mode.
//!
//! Build a `Paint` with its setters, then hand it to a draw call.

/// A colour or a gradient to paint with.
pub mod brush;
/// Colours and their hex and HSV forms.
pub mod color;
/// Linear, radial and conic gradients.
pub mod gradient;

use self::brush::Brush;
use self::color::Color;

/// Paint style for drawing operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PaintStyle {
    /// Fills the shape.
    Fill,
    /// Strokes the outline.
    Stroke,
}

/// How an open stroke ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LineCap {
    /// Flat, at the end point.
    #[default]
    Butt,
    /// A half disc past the end point.
    Round,
    /// Flat, half the width past the end point.
    Square,
}

/// How a stroke turns a corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LineJoin {
    /// A sharp point, cut to a bevel past [`Paint::miter_limit`].
    #[default]
    Miter,
    /// An arc around the corner, half the width out.
    Round,
    /// Cut straight across.
    Bevel,
}

/// A dash pattern: on and off lengths in turn, as SVG's `stroke-dasharray`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dash {
    lengths: [f32; Dash::MAX],
    count: u8,
    /// How far into the pattern the stroke starts, in the same units as the lengths.
    pub offset: f32,
    /// Starts each subpath's pattern at `offset` plus its first point's `x + y`. See
    /// [`Dash::anchored`].
    pub anchored: bool,
    /// Starts the pattern afresh on each edge on a fixed screen grid. See [`Dash::along_edges`].
    pub along_edges: bool,
}

impl Dash {
    /// The most lengths a pattern holds. The rest are dropped.
    pub const MAX: usize = 8;

    /// Longer than any line that is seen, and short enough to add up.
    const LONGEST: f32 = 1e9;

    /// A pattern of `lengths`, on and off in turn, starting `offset` into it.
    ///
    /// An odd count repeats to make on and off pairs. Negative lengths count as 0. Keeps the
    /// first [`Dash::MAX`] lengths. Returns `None` if no length is above 0.
    ///
    /// ```
    /// use aurea_raster::paint::Dash;
    ///
    /// let dash = Dash::new(&[4.0, 2.0], 0.0).unwrap();
    /// assert!(Dash::new(&[0.0, 0.0], 0.0).is_none());
    /// ```
    pub fn new(lengths: &[f32], offset: f32) -> Option<Self> {
        let mut dash = Self {
            lengths: [0.0; Self::MAX],
            count: 0,
            offset,
            anchored: false,
            along_edges: false,
        };
        let take = lengths.len().min(Self::MAX);
        let doubled = if take % 2 == 1 { take * 2 } else { take }.min(Self::MAX);
        for i in 0..doubled {
            dash.lengths[i] = Self::bounded(lengths[i % take]);
        }
        dash.count = u8::try_from(doubled).unwrap_or(0);
        (dash.lengths().iter().sum::<f32>() > 0.0).then_some(dash)
    }

    /// The pattern with a little length, taken from the gap after it, for each dash of none, which
    /// is a dot when it has caps. The length tells the caps which way the line goes.
    pub(crate) fn with_dots(mut self) -> Self {
        const DOT: f32 = 0.02;
        for pair in self.lengths.as_chunks_mut::<2>().0 {
            let more = (DOT - pair[0]).clamp(0.0, pair[1]);
            *pair = [pair[0] + more, pair[1] - more];
        }
        self
    }

    /// `length` from 0 to the longest, 0 when it is not a number.
    fn bounded(length: f32) -> f32 {
        if length > 0.0 {
            length.min(Self::LONGEST)
        } else {
            0.0
        }
    }

    /// The on and off lengths, starting with on.
    pub fn lengths(&self) -> &[f32] {
        &self.lengths[..usize::from(self.count)]
    }

    /// The same pattern `factor` times larger, offset included.
    ///
    /// ```
    /// use aurea_raster::paint::Dash;
    ///
    /// let dash = Dash::new(&[4.0, 2.0], 1.0).unwrap().scaled(2.0);
    /// assert_eq!(dash.lengths(), [8.0, 4.0]);
    /// ```
    #[must_use]
    pub fn scaled(mut self, factor: f32) -> Self {
        for length in &mut self.lengths {
            *length = Self::bounded(*length * factor);
        }
        self.offset *= factor;
        self
    }

    /// Starts each subpath's pattern at `offset + start.x + start.y`, where `start` is the
    /// subpath's first point in stroke units after transforms, instead of at `offset`.
    ///
    /// Along an edge going right or down the dashes then fall on a fixed grid of `x + y`, so
    /// separate subpaths that share it stay in phase (marching ants on a selection outline).
    /// Going left or up the pattern is mirrored about its first dash, so that dash keeps its
    /// place on the grid and the pattern still reads forward along the edge. That is for edges
    /// along an axis; a slanted edge carries the pattern on as it is.
    #[must_use]
    pub fn anchored(mut self) -> Self {
        self.anchored = true;
        self
    }

    /// Starts the pattern afresh on each edge, at `offset` plus the edge's start along its own
    /// axis (x for a mostly level edge, y for a mostly upright one). The first dash then sits at
    /// the same screen places whichever way an edge runs, and a longer pattern reads forward
    /// along each edge (mirrored about that dash going left or up), so a selection outline's
    /// dashes line up on all four sides and march together when `offset` moves.
    #[must_use]
    pub fn along_edges(mut self) -> Self {
        self.along_edges = true;
        self
    }
}

/// What a draw uses: colour or gradient, fill or stroke, and stroke shape.
///
/// Starts as a black fill. The setters take and return `self`, so they chain.
///
/// ```
/// use aurea_raster::paint::{LineCap, Paint, PaintStyle, color::Color};
///
/// let paint = Paint::new()
///     .color(Color::rgb(0x33, 0x66, 0xff))
///     .style(PaintStyle::Stroke)
///     .stroke_width(3.0)
///     .line_cap(LineCap::Round)
///     .dash(&[6.0, 2.0], 0.0);
/// assert_eq!((paint.style, paint.stroke_width), (PaintStyle::Stroke, 3.0));
/// assert!(paint.dash.is_some());
/// ```
#[non_exhaustive]
#[derive(Debug, Clone)]
#[must_use]
pub struct Paint {
    /// What the fill or stroke is painted with.
    pub brush: Brush,
    /// Fill or stroke.
    pub style: PaintStyle,
    /// Stroke width in pixels. Only used when `style` is [`PaintStyle::Stroke`].
    pub stroke_width: f32,
    /// End style of open strokes.
    pub line_cap: LineCap,
    /// Corner style.
    pub line_join: LineJoin,
    /// Longest miter, as a multiple of the stroke width, before a corner is cut to a bevel.
    pub miter_limit: f32,
    /// Dash pattern, if any.
    pub dash: Option<Dash>,
}

impl Paint {
    /// A black fill, 1 pixel wide, with butt caps and miter joins.
    pub fn new() -> Self {
        Self {
            brush: Brush::Solid(Color::rgb(0, 0, 0)),
            style: PaintStyle::Fill,
            stroke_width: 1.0,
            line_cap: LineCap::Butt,
            line_join: LineJoin::Miter,
            miter_limit: 4.0,
            dash: None,
        }
    }

    /// Sets the end style of open strokes.
    pub fn line_cap(mut self, cap: LineCap) -> Self {
        self.line_cap = cap;
        self
    }

    /// Sets the corner style.
    pub fn line_join(mut self, join: LineJoin) -> Self {
        self.line_join = join;
        self
    }

    /// Sets the miter limit, at least 1.
    ///
    /// ```
    /// use aurea_raster::paint::Paint;
    ///
    /// assert_eq!(Paint::new().miter_limit(0.5).miter_limit, 1.0);
    /// assert_eq!(Paint::new().miter_limit(6.0).miter_limit, 6.0);
    /// ```
    pub fn miter_limit(mut self, limit: f32) -> Self {
        self.miter_limit = limit.max(1.0);
        self
    }

    /// Dashes the stroke with `lengths` on and off in turn, from `offset` into them. Bad lengths
    /// turn dashing off, see [`Dash::new`].
    pub fn dash(mut self, lengths: &[f32], offset: f32) -> Self {
        self.dash = Dash::new(lengths, offset);
        self
    }

    /// Whether only the general path stroker draws this stroke as asked, not the fast rect, circle
    /// and line paths.
    pub fn needs_path_stroke(&self) -> bool {
        self.style == PaintStyle::Stroke
            && (self.dash.is_some()
                || self.line_cap != LineCap::Butt
                || self.line_join != LineJoin::Miter)
    }

    /// Paints with one colour.
    pub fn color(mut self, color: Color) -> Self {
        self.brush = Brush::Solid(color);
        self
    }

    /// Paints with a colour or a gradient. A gradient lies where its points say, not in the shape.
    ///
    /// ```
    /// use aurea_raster::geometry::point::Point;
    /// use aurea_raster::paint::Paint;
    /// use aurea_raster::paint::color::Color;
    /// use aurea_raster::paint::gradient::LinearGradient;
    ///
    /// let sky = LinearGradient::new(Point::new(0.0, 0.0), Point::new(0.0, 200.0))
    ///     .stop(0.0, Color::rgb(20, 60, 160))
    ///     .stop(1.0, Color::rgb(200, 220, 250));
    /// let paint = Paint::new().brush(sky);
    /// assert_eq!(paint.brush.color(), Color::rgb(20, 60, 160));
    /// ```
    pub fn brush(mut self, brush: impl Into<Brush>) -> Self {
        self.brush = brush.into();
        self
    }

    /// Sets fill or stroke.
    pub fn style(mut self, style: PaintStyle) -> Self {
        self.style = style;
        self
    }

    /// Sets the stroke width in pixels.
    pub fn stroke_width(mut self, width: f32) -> Self {
        self.stroke_width = width;
        self
    }
}

impl Default for Paint {
    fn default() -> Self {
        Self::new()
    }
}

/// Blend mode for compositing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BlendMode {
    /// Source over destination.
    Normal,
    /// Multiplies the channels.
    Multiply,
    /// Inverts, multiplies and inverts again.
    Screen,
    /// Multiplies or screens, by the destination.
    Overlay,
    /// Keeps the darker channel.
    Darken,
    /// Keeps the lighter channel.
    Lighten,
    /// Brightens the destination by the source.
    ColorDodge,
    /// Darkens the destination by the source.
    ColorBurn,
    /// Overlay with the roles of source and destination swapped.
    HardLight,
    /// A gentler hard light.
    SoftLight,
    /// Absolute difference of the channels.
    Difference,
    /// Difference with lower contrast.
    Exclusion,
}
