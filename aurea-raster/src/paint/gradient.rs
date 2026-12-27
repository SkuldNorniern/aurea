use super::color::Color;
use crate::geometry::point::Point;
use crate::math::sqrt;
use alloc::vec::Vec;
use core::fmt;
use core::mem;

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

    fn take_vec(&mut self) -> Option<Vec<GradientStop>> {
        match self {
            Self::Heap(v) => Some(mem::take(v)),
            Self::Inline(..) => None,
        }
    }

    fn set(&mut self, stops: &[GradientStop]) {
        if stops.len() <= INLINE_STOPS {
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
    stops: Stops,
}

impl LinearGradient {
    /// A gradient from `start` to `end` with no stops yet.
    pub const fn new(start: Point, end: Point) -> Self {
        Self {
            start,
            end,
            stops: Stops::new(),
        }
    }

    /// Adds a stop at the end.
    pub fn stop(mut self, offset: f32, color: Color) -> Self {
        self.stops.push(GradientStop { offset, color });
        self
    }

    /// Replaces the stops with a copy of `stops`.
    pub fn with_stops(mut self, stops: &[GradientStop]) -> Self {
        self.stops.set(stops);
        self
    }

    /// Replaces the stops with a copy of `stops`.
    pub fn set_stops(&mut self, stops: &[GradientStop]) {
        self.stops.set(stops);
    }

    /// The colour stops, by offset.
    pub fn stops(&self) -> &[GradientStop] {
        self.stops.as_slice()
    }

    /// Takes the stops as they are, in `stops`; for reusing storage a gradient past four stops
    /// would allocate.
    #[doc(hidden)]
    pub fn with_stop_vec(mut self, stops: Vec<GradientStop>) -> Self {
        self.stops = Stops::Heap(stops);
        self
    }

    /// Moves the stop storage out if it was on the heap, leaving no stops.
    #[doc(hidden)]
    pub fn take_stop_vec(&mut self) -> Option<Vec<GradientStop>> {
        self.stops.take_vec()
    }

    /// `start` and `end` moved half a pixel in along the line, so the end pixels take the end
    /// colours. Lines of 1 pixel or less are returned as they are.
    pub fn pixel_axis(&self) -> (Point, Point) {
        let (dx, dy) = (self.end.x - self.start.x, self.end.y - self.start.y);
        let len = sqrt(dx * dx + dy * dy);
        if len.is_nan() || len <= 1.0 {
            return (self.start, self.end);
        }
        let (ix, iy) = (dx / len * 0.5, dy / len * 0.5);
        (
            Point::new(self.start.x + ix, self.start.y + iy),
            Point::new(self.end.x - ix, self.end.y - iy),
        )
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
    /// Where offset 0 is.
    pub center: Point,
    /// Where offset 1 is, in pixels from `center`.
    pub radius: f32,
    stops: Stops,
}

impl RadialGradient {
    /// A gradient from `center` out to `radius` with no stops yet.
    pub const fn new(center: Point, radius: f32) -> Self {
        Self {
            center,
            radius,
            stops: Stops::new(),
        }
    }

    /// Adds a stop at the end.
    pub fn stop(mut self, offset: f32, color: Color) -> Self {
        self.stops.push(GradientStop { offset, color });
        self
    }

    /// Replaces the stops with a copy of `stops`.
    pub fn with_stops(mut self, stops: &[GradientStop]) -> Self {
        self.stops.set(stops);
        self
    }

    /// Replaces the stops with a copy of `stops`.
    pub fn set_stops(&mut self, stops: &[GradientStop]) {
        self.stops.set(stops);
    }

    /// The colour stops, by offset.
    pub fn stops(&self) -> &[GradientStop] {
        self.stops.as_slice()
    }

    /// Takes the stops as they are, in `stops`; for reusing storage a gradient past four stops
    /// would allocate.
    #[doc(hidden)]
    pub fn with_stop_vec(mut self, stops: Vec<GradientStop>) -> Self {
        self.stops = Stops::Heap(stops);
        self
    }

    /// Moves the stop storage out if it was on the heap, leaving no stops.
    #[doc(hidden)]
    pub fn take_stop_vec(&mut self) -> Option<Vec<GradientStop>> {
        self.stops.take_vec()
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
