pub mod color;
pub mod gradient;

use self::color::Color;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaintStyle {
    Fill,
    Stroke,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LineCap {
    #[default]
    Butt,
    Round,
    Square,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LineJoin {
    #[default]
    Miter,
    Round,
    Bevel,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dash {
    lengths: [f32; Dash::MAX],
    count: u8,
    pub offset: f32,
    pub anchored: bool,
    pub along_edges: bool,
}

impl Dash {
    pub const MAX: usize = 8;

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

    pub fn lengths(&self) -> &[f32] {
        &self.lengths[..usize::from(self.count)]
    }

    pub fn scaled(mut self, factor: f32) -> Self {
        for length in &mut self.lengths {
            *length *= factor;
        }
        self.offset *= factor;
        self
    }

    pub fn anchored(mut self) -> Self {
        self.anchored = true;
        self
    }

    pub fn along_edges(mut self) -> Self {
        self.along_edges = true;
        self
    }
}

#[derive(Debug, Clone)]
pub struct Paint {
    pub color: Color,
    pub style: PaintStyle,
    pub stroke_width: f32,
    pub line_cap: LineCap,
    pub line_join: LineJoin,
    pub miter_limit: f32,
    pub dash: Option<Dash>,
}

impl Paint {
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

    pub fn line_cap(mut self, cap: LineCap) -> Self {
        self.line_cap = cap;
        self
    }

    pub fn line_join(mut self, join: LineJoin) -> Self {
        self.line_join = join;
        self
    }

    pub fn miter_limit(mut self, limit: f32) -> Self {
        self.miter_limit = limit.max(1.0);
        self
    }

    pub fn dash(mut self, lengths: &[f32], offset: f32) -> Self {
        self.dash = Dash::new(lengths, offset);
        self
    }

    pub fn needs_path_stroke(&self) -> bool {
        self.style == PaintStyle::Stroke
            && (self.dash.is_some()
                || self.line_cap != LineCap::Butt
                || self.line_join != LineJoin::Miter)
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    pub fn style(mut self, style: PaintStyle) -> Self {
        self.style = style;
        self
    }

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
}
