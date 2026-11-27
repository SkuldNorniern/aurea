//! Paint styles, dash patterns, blend modes and paints.

/// Colours and their hex and HSV forms.
pub mod color;
/// Linear and radial gradients.
pub mod gradient;

use self::color::Color;

/// Paint style for drawing operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    /// A half disc past the end point.
    Round,
    /// Cut straight across.
    Bevel,
}

/// A dash pattern: on and off lengths in turn, as SVG's `stroke-dasharray`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dash {
    lengths: [f32; Dash::MAX],
    count: u8,
    /// How far into the pattern the stroke starts.
    pub offset: f32,
    /// Whether each subpath starts its pattern at `offset + start.x + start.y` rather than at
    /// `offset`. See [`Dash::anchored`].
    pub anchored: bool,
    /// Whether each edge starts the pattern afresh on a fixed screen grid. See
    /// [`Dash::along_edges`].
    pub along_edges: bool,
}

impl Dash {
    /// The most lengths a pattern holds; more are dropped.
    pub const MAX: usize = 8;

    /// `lengths` from `offset` into them.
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
            dash.lengths[i] = lengths[i % take].max(0.0);
        }
        dash.count = u8::try_from(doubled).unwrap_or(0);
        (dash.lengths().iter().sum::<f32>() > 0.0).then_some(dash)
    }

    /// The on and off lengths, starting with on.
    pub fn lengths(&self) -> &[f32] {
        &self.lengths[..usize::from(self.count)]
    }

    /// The same pattern `factor` times larger, for a scaled drawing.
    pub fn scaled(mut self, factor: f32) -> Self {
        for length in &mut self.lengths {
            *length *= factor;
        }
        self.offset *= factor;
        self
    }

    /// Starts each subpath's pattern at `offset + start.x + start.y`, where `start` is the
    /// subpath's first point in stroke units after transforms, instead of at `offset`.
    ///
    /// Along an edge going right or down the dashes then fall on a fixed grid of `x + y`, so
    /// separate subpaths that share it stay in phase (marching ants on a selection outline).
    /// Edges going left or up won't line up.
    pub fn anchored(mut self) -> Self {
        self.anchored = true;
        self
    }

    /// Starts the pattern afresh on each edge, at `offset` plus the edge's start along its own
    /// axis (x for a mostly level edge, y for a mostly upright one). Dashes then sit at fixed
    /// screen places whichever way an edge runs, for any pattern, so a selection outline's dashes
    /// line up on all four sides and march together when `offset` moves.
    pub fn along_edges(mut self) -> Self {
        self.along_edges = true;
        self
    }
}

/// Paint configuration for drawing.
#[derive(Debug, Clone)]
pub struct Paint {
    /// Text color.
    pub color: Color,
    /// Fill or stroke.
    pub style: PaintStyle,
    /// Stroke width.
    pub stroke_width: f32,
    /// End style of open strokes.
    pub line_cap: LineCap,
    /// Corner style.
    pub line_join: LineJoin,
    /// Miter limit.
    pub miter_limit: f32,
    /// Dash pattern, if any.
    pub dash: Option<Dash>,
}

impl Paint {
    /// A checker for the current platform.
    pub fn new() -> Self {
        Self {
            color: Color::rgb(0, 0, 0),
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
    pub fn miter_limit(mut self, limit: f32) -> Self {
        self.miter_limit = limit.max(1.0);
        self
    }

    /// Dashes the stroke: `lengths` on and off in turn, from `offset` into them.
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

    /// Sets the colour.
    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    /// Sets fill or stroke.
    pub fn style(mut self, style: PaintStyle) -> Self {
        self.style = style;
        self
    }

    /// Sets the stroke width.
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
