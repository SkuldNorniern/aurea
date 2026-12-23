//! What a metafile draws into: plain paths, paints and text runs already in output pixels.

use crate::Image;
use alloc::string::String;
use alloc::vec::Vec;
use core::f32::consts::SQRT_2;

/// A straight-alpha colour, red, green, blue, alpha.
pub type Rgba = [u8; 4];

/// A point in output pixels, y down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    /// Distance from the left edge.
    pub x: f32,
    /// Distance from the top edge.
    pub y: f32,
}

impl Point {
    /// The point at `x`, `y`.
    #[must_use]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// One step of a [`Path`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Segment {
    /// Starts a new contour.
    Move(Point),
    /// A straight line to the point.
    Line(Point),
    /// A cubic curve: two control points, then the end.
    Cubic(Point, Point, Point),
    /// Closes the contour with a line back to its start.
    Close,
}

/// Which points a path encloses where its contours overlap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum FillRule {
    /// Inside where an odd number of contours cross on the way out (GDI `ALTERNATE`).
    #[default]
    EvenOdd,
    /// Inside where the contours wind a nonzero number of times (GDI `WINDING`).
    NonZero,
}

/// A shape in output pixels.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Path {
    /// The steps in order.
    pub segments: Vec<Segment>,
    /// How overlapping contours fill.
    pub fill_rule: FillRule,
}

/// What a fill is painted with.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Paint<'a> {
    /// One colour.
    Solid(Rgba),
    /// A pattern repeated across the output without scaling, as a GDI pattern brush.
    Tile(Tile<'a>),
    /// A colour ramp.
    Gradient(Gradient<'a>),
}

/// The shape of a [`Gradient`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GradientKind {
    /// The colour changes along `axis_x`, and is the same along `axis_y`.
    Linear,
    /// The colour changes with the distance from `origin`, measured in `axis_x` and `axis_y`
    /// lengths, so the rings are ellipses.
    Radial,
}

/// What a gradient does past offset 0 and 1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Wrap {
    /// The end colours go on for ever.
    #[default]
    Pad,
    /// The ramp starts over.
    Repeat,
    /// The ramp turns round and runs back.
    Reflect,
}

/// A colour ramp in output pixels. A point `p` has offset `a` for a linear ramp, and the length
/// of `(a, b)` for a radial one, where `p - origin = a * axis_x + b * axis_y`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Gradient<'a> {
    /// Linear or radial.
    pub kind: GradientKind,
    /// Where offset 0 is.
    pub origin: Point,
    /// The step from offset 0 to offset 1.
    pub axis_x: Point,
    /// The second axis.
    pub axis_y: Point,
    /// Offset and straight colour, sorted by offset, at least one.
    pub stops: &'a [(f32, Rgba)],
    /// What happens outside 0 to 1.
    pub wrap: Wrap,
}

/// A pattern to repeat, straight RGBA8.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Tile<'a> {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes, top row first.
    pub rgba: &'a [u8],
    /// Where a tile corner sits in the output.
    pub origin: Point,
}

/// How a stroke ends an open line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Cap {
    /// Flat at the end point.
    Butt,
    /// A half disc past the end point.
    #[default]
    Round,
    /// Flat, half the width past the end point.
    Square,
}

/// How a stroke turns a corner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Join {
    /// A sharp point, cut to a bevel past the miter limit.
    Miter,
    /// An arc around the corner.
    #[default]
    Round,
    /// Cut straight across.
    Bevel,
}

/// A pen.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Stroke {
    /// Width in output pixels, at least one.
    pub width: f32,
    /// Line colour.
    pub color: Rgba,
    /// End style.
    pub cap: Cap,
    /// Corner style.
    pub join: Join,
    /// Longest miter, as a multiple of half the width.
    pub miter_limit: f32,
    /// On and off lengths in turn, in output pixels. Empty for a solid line.
    pub dash: Vec<f32>,
}

impl Stroke {
    /// The furthest from the path that it paints, and a pixel more.
    pub(super) fn reach(&self) -> f32 {
        // a miter reaches as far as the limit lets it, a square cap to its corner
        self.width.max(0.1) * self.miter_limit.max(SQRT_2) / 2.0 + 1.0
    }
}

/// The font a text run asks for, as the metafile names it.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Font {
    /// Family name, empty when the file gives none.
    pub face: String,
    /// Em height in output pixels.
    pub size: f32,
    /// 100 to 900, 400 regular, 700 bold.
    pub weight: u16,
    /// Slanted.
    pub italic: bool,
    /// Underlined.
    pub underline: bool,
    /// Struck through.
    pub strikeout: bool,
    /// Degrees counter-clockwise on screen that the baseline turns from horizontal.
    pub angle: f32,
}

/// Where a text run sits against its reference point, sideways.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum HAlign {
    /// The run starts at the point.
    #[default]
    Left,
    /// The run is centred on the point.
    Center,
    /// The run ends at the point.
    Right,
}

/// Where a text run sits against its reference point, along the glyph height.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum VAlign {
    /// The top of the line is at the point.
    #[default]
    Top,
    /// The baseline is at the point.
    Baseline,
    /// The bottom of the line is at the point.
    Bottom,
}

/// A run of text to draw.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct TextRun<'a> {
    /// The characters. Single-byte text is read as Latin-1.
    pub text: &'a str,
    /// The reference point, in output pixels.
    pub origin: Point,
    /// The font asked for.
    pub font: &'a Font,
    /// Glyph colour.
    pub color: Rgba,
    /// Sideways alignment against `origin`.
    pub halign: HAlign,
    /// Vertical alignment against `origin`.
    pub valign: VAlign,
    /// The colour behind the run's line box, for opaque background mode.
    pub background: Option<Rgba>,
    /// Advance of each character in output pixels, when the file gives them.
    pub advances: Option<&'a [f32]>,
}

/// Where a metafile draws. Every coordinate is in output pixels, y down.
///
/// Implement the drawing calls you can honour. A call you leave out draws nothing.
pub trait MetaTarget {
    /// Called once before anything is drawn, with the output size.
    fn begin(&mut self, _width: u32, _height: u32) {}

    /// Fills `path` with `paint`, by the path's own fill rule.
    fn fill_path(&mut self, path: &Path, paint: &Paint<'_>);

    /// Strokes `path` with `stroke`.
    fn stroke_path(&mut self, path: &Path, stroke: &Stroke);

    /// Draws `image` with its top left, top right and bottom left corners at `quad`.
    fn draw_image(&mut self, image: &Image, quad: [Point; 3], smooth: bool);

    /// Draws a run of text.
    fn draw_text(&mut self, _run: &TextRun<'_>) {}

    /// Limits later drawing to where every path of `clip` covers. An empty slice lifts the limit.
    fn set_clip(&mut self, _clip: &[Path]) {}
}
