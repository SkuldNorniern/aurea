use super::color::Color;
use super::gradient::{ConicGradient, LinearGradient, RadialGradient, Ramp};
use alloc::sync::Arc;

/// What a [`Paint`](super::Paint) paints with. A gradient is shared, so a kept paint draws again
/// without a copy.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Brush {
    /// One colour.
    Solid(Color),
    /// A ramp along a line.
    Linear(Arc<LinearGradient>),
    /// A ramp from one circle to another.
    Radial(Arc<RadialGradient>),
    /// A ramp around a point.
    Conic(Arc<ConicGradient>),
}

impl Brush {
    /// The colour, or a gradient's first one: for where only one colour can be drawn. Transparent
    /// for a gradient with no stops.
    pub fn color(&self) -> Color {
        match self {
            Self::Solid(color) => *color,
            Self::Linear(_) | Self::Radial(_) | Self::Conic(_) => self
                .ramp()
                .and_then(|ramp| ramp.stops().first())
                .map_or(Color::rgba(0, 0, 0, 0), |stop| stop.color),
        }
    }

    /// Whether it is one colour all over.
    pub fn is_solid(&self) -> bool {
        matches!(self, Self::Solid(_))
    }

    pub(crate) fn ramp(&self) -> Option<&Ramp> {
        match self {
            Self::Solid(_) => None,
            Self::Linear(gradient) => Some(gradient.ramp()),
            Self::Radial(gradient) => Some(gradient.ramp()),
            Self::Conic(gradient) => Some(gradient.ramp()),
        }
    }
}

impl From<Color> for Brush {
    fn from(color: Color) -> Self {
        Self::Solid(color)
    }
}

impl From<LinearGradient> for Brush {
    fn from(gradient: LinearGradient) -> Self {
        Self::Linear(Arc::new(gradient))
    }
}

impl From<RadialGradient> for Brush {
    fn from(gradient: RadialGradient) -> Self {
        Self::Radial(Arc::new(gradient))
    }
}

impl From<ConicGradient> for Brush {
    fn from(gradient: ConicGradient) -> Self {
        Self::Conic(Arc::new(gradient))
    }
}
