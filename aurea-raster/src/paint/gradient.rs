use super::color::Color;
use crate::geometry::point::Point;
use crate::geometry::transform::Transform;
use alloc::vec::Vec;
use core::f32::consts::TAU;
use core::fmt;

/// Stops kept in the gradient itself; more go to the heap.
pub const INLINE_STOPS: usize = 4;

const BLANK: GradientStop = GradientStop {
    offset: 0.0,
    color: Color::rgba(0, 0, 0, 0),
};

/// Colour stops, up to four held inline so a gradient of that size doesn't allocate.
#[derive(Clone)]
enum Stops {
    Inline(u8, [GradientStop; INLINE_STOPS]),
    Heap(Vec<GradientStop>),
}

impl Stops {
    const fn new() -> Self {
        Self::Inline(0, [BLANK; INLINE_STOPS])
    }

    fn as_slice(&self) -> &[GradientStop] {
        match self {
            Self::Inline(len, buf) => &buf[..*len as usize],
            Self::Heap(v) => v,
        }
    }

    fn push(&mut self, stop: GradientStop) {
        match self {
            Self::Inline(len, buf) if (*len as usize) < INLINE_STOPS => {
                buf[*len as usize] = stop;
                *len += 1;
            }
            Self::Inline(len, buf) => {
                let mut v = Vec::with_capacity(INLINE_STOPS * 2);
                v.extend_from_slice(&buf[..*len as usize]);
                v.push(stop);
                *self = Self::Heap(v);
            }
            Self::Heap(v) => v.push(stop),
        }
    }

    fn set(&mut self, stops: &[GradientStop]) {
        if let Self::Heap(v) = self {
            v.clear();
            v.extend_from_slice(stops);
        } else if stops.len() <= INLINE_STOPS {
            let mut buf = [BLANK; INLINE_STOPS];
            buf[..stops.len()].copy_from_slice(stops);
            #[allow(clippy::cast_possible_truncation)] // at most INLINE_STOPS
            let len = stops.len() as u8;
            *self = Self::Inline(len, buf);
        } else {
            *self = Self::Heap(stops.to_vec());
        }
    }
}

impl fmt::Debug for Stops {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.as_slice()).finish()
    }
}

/// What a gradient does before offset 0 and past offset 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum GradientSpread {
    /// The end colours hold.
    #[default]
    Pad,
    /// The stops run back and forth.
    Reflect,
    /// The stops start over.
    Repeat,
}

/// What every kind of gradient has.
#[derive(Debug, Clone)]
pub(crate) struct Ramp {
    stops: Stops,
    pub(crate) spread: GradientSpread,
    pub(crate) premultiplied: bool,
    pub(crate) transform: Transform,
}

impl Ramp {
    const fn new() -> Self {
        Self {
            stops: Stops::new(),
            spread: GradientSpread::Pad,
            premultiplied: false,
            transform: Transform::identity(),
        }
    }

    pub(crate) fn stops(&self) -> &[GradientStop] {
        self.stops.as_slice()
    }
}

/// The setters every kind of gradient has.
macro_rules! ramp {
    ($gradient:ident) => {
        impl $gradient {
            /// Adds a stop at the end.
            pub fn stop(mut self, offset: f32, color: Color) -> Self {
                self.ramp.stops.push(GradientStop { offset, color });
                self
            }

            /// Replaces the stops with a copy of `stops`.
            pub fn with_stops(mut self, stops: &[GradientStop]) -> Self {
                self.ramp.stops.set(stops);
                self
            }

            /// Replaces the stops with a copy of `stops`.
            pub fn set_stops(&mut self, stops: &[GradientStop]) {
                self.ramp.stops.set(stops);
            }

            /// The colour stops, by offset.
            pub fn stops(&self) -> &[GradientStop] {
                self.ramp.stops()
            }

            /// Sets what is before offset 0 and past offset 1. The end colours hold otherwise.
            pub fn spread(mut self, spread: GradientSpread) -> Self {
                self.ramp.spread = spread;
                self
            }

            /// Mixes the stops premultiplied, as CSS does: a stop fades to transparent in its own
            /// colour. Otherwise the channels mix on their own, as in SVG and the HTML canvas.
            pub fn premultiplied(mut self, premultiplied: bool) -> Self {
                self.ramp.premultiplied = premultiplied;
                self
            }

            /// Moves, turns or stretches the gradient, before the canvas transform. The shape it
            /// fills stays.
            pub fn transform(mut self, transform: Transform) -> Self {
                self.ramp.transform = transform;
                self
            }

            pub(crate) fn ramp(&self) -> &Ramp {
                &self.ramp
            }
        }
    };
}

ramp!(LinearGradient);
ramp!(RadialGradient);
ramp!(ConicGradient);

/// A colour ramp along a line from `start` to `end`. Stops must be sorted by `offset`; up to four
/// are held inline.
///
/// ```
/// use aurea_raster::geometry::point::Point;
/// use aurea_raster::paint::color::Color;
/// use aurea_raster::paint::gradient::LinearGradient;
///
/// let g = LinearGradient::new(Point::new(0.0, 0.0), Point::new(10.0, 0.0))
///     .stop(0.0, Color::rgb(0, 0, 0))
///     .stop(1.0, Color::rgb(255, 255, 255));
/// assert_eq!(g.stops().len(), 2);
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
#[must_use]
pub struct LinearGradient {
    /// Where offset 0 is.
    pub start: Point,
    /// Where offset 1 is.
    pub end: Point,
    ramp: Ramp,
}

impl LinearGradient {
    /// A gradient from `start` to `end` with no stops yet.
    pub const fn new(start: Point, end: Point) -> Self {
        Self {
            start,
            end,
            ramp: Ramp::new(),
        }
    }
}

/// A colour ramp from `center` out to `radius`. Stops must be sorted by `offset`; up to four are
/// held inline.
///
/// ```
/// use aurea_raster::geometry::point::Point;
/// use aurea_raster::paint::color::Color;
/// use aurea_raster::paint::gradient::RadialGradient;
///
/// let g = RadialGradient::new(Point::new(5.0, 5.0), 5.0).stop(0.0, Color::rgb(0, 0, 0));
/// assert_eq!(g.stops().len(), 1);
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
#[must_use]
pub struct RadialGradient {
    /// Centre of the circle at offset 1.
    pub center: Point,
    /// Radius of the circle at offset 1.
    pub radius: f32,
    /// Centre and radius of the circle at offset 0. None is the point `center`.
    pub start: Option<(Point, f32)>,
    ramp: Ramp,
}

impl RadialGradient {
    /// A gradient from `center` out to `radius` with no stops yet.
    pub const fn new(center: Point, radius: f32) -> Self {
        Self {
            center,
            radius,
            start: None,
            ramp: Ramp::new(),
        }
    }

    /// Starts from a circle instead of the centre: offset 0 is at its edge. With a radius of 0 it
    /// is the focal point, where the light of a ball falls. What the circles between the two
    /// never reach is not painted.
    ///
    /// ```
    /// use aurea_raster::geometry::point::Point;
    /// use aurea_raster::paint::gradient::RadialGradient;
    ///
    /// let whole = RadialGradient::new(Point::new(50.0, 50.0), 40.0);
    /// let ring = whole.clone().start_circle(Point::new(50.0, 50.0), 20.0);
    /// let ball = whole.start_circle(Point::new(38.0, 36.0), 0.0);
    /// assert_eq!(ring.start, Some((Point::new(50.0, 50.0), 20.0)));
    /// assert_eq!(ball.start, Some((Point::new(38.0, 36.0), 0.0)));
    /// ```
    pub const fn start_circle(mut self, center: Point, radius: f32) -> Self {
        self.start = Some((center, radius));
        self
    }
}

/// A colour ramp around `center`, from `angle` on by `sweep` radians: a full turn unless set.
/// Angles go clockwise from the right, as a [`Path`](crate::geometry::path::Path) arc's do. Stops
/// must be sorted by `offset`; up to four are held inline.
///
/// ```
/// use aurea_raster::geometry::point::Point;
/// use aurea_raster::paint::color::Color;
/// use aurea_raster::paint::gradient::ConicGradient;
///
/// let wheel = ConicGradient::new(Point::new(50.0, 50.0), 0.0)
///     .stop(0.0, Color::rgb(255, 0, 0))
///     .stop(1.0, Color::rgb(0, 0, 255));
/// assert_eq!(wheel.stops().len(), 2);
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
#[must_use]
pub struct ConicGradient {
    /// What it turns around.
    pub center: Point,
    /// Where offset 0 is, in radians.
    pub angle: f32,
    /// How far on offset 1 is, in radians.
    pub sweep: f32,
    ramp: Ramp,
}

impl ConicGradient {
    /// A gradient around `center`, a full turn from `angle`, with no stops yet.
    pub const fn new(center: Point, angle: f32) -> Self {
        Self {
            center,
            angle,
            sweep: TAU,
            ramp: Ramp::new(),
        }
    }

    /// Puts offset 1 `sweep` radians on instead of a full turn. Repeats with
    /// [`GradientSpread::Repeat`].
    pub const fn sweep(mut self, sweep: f32) -> Self {
        self.sweep = sweep;
        self
    }
}

/// One colour at a position along a gradient.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradientStop {
    /// Position along the gradient, `0.0` to `1.0`.
    pub offset: f32,
    /// The colour at `offset`.
    pub color: Color,
}

impl GradientStop {
    /// A stop of `color` at `offset`.
    pub const fn new(offset: f32, color: Color) -> Self {
        Self { offset, color }
    }
}
