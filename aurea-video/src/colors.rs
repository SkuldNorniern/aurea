//! What colours the samples of a picture stand for.

/// The standard that turns YUV to RGB.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum YuvMatrix {
    /// Video of up to 576 rows, VP8 and WebP.
    #[default]
    Bt601,
    /// Video of more rows.
    Bt709,
    /// Ultra HD video.
    Bt2020,
}

impl YuvMatrix {
    /// The parts of red and blue in luma.
    pub(crate) const fn luma_parts(self) -> (f32, f32) {
        match self {
            Self::Bt601 => (0.299, 0.114),
            Self::Bt709 => (0.2126, 0.0722),
            Self::Bt2020 => (0.2627, 0.0593),
        }
    }
}

/// How the samples of a picture give colours. The default is [`YuvMatrix::Bt601`] in the limited
/// range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct YuvColors {
    /// The standard.
    pub matrix: YuvMatrix,
    /// Whether samples go from 0 to 255. If not, luma goes from 16 to 235 and chroma to 240.
    pub full_range: bool,
}

impl YuvColors {
    /// The colours of `matrix`, in the full range or the limited one.
    pub const fn new(matrix: YuvMatrix, full_range: bool) -> Self {
        Self { matrix, full_range }
    }

    /// The factors to RGB, for samples and colours from 0 to 1.
    pub fn weights(self) -> YuvWeights {
        let (red, blue) = self.matrix.luma_parts();
        let (black, luma, chroma) = if self.full_range {
            (0.0, 1.0, 1.0)
        } else {
            (16.0 / 255.0, 255.0 / 219.0, 255.0 / 224.0)
        };
        let (cr, cb) = (2.0 * (1.0 - red) * chroma, 2.0 * (1.0 - blue) * chroma);
        let green = 1.0 - red - blue;
        YuvWeights {
            black,
            luma,
            red_v: cr,
            green_u: cb * blue / green,
            green_v: cr * red / green,
            blue_u: cb,
        }
    }
}

/// The factors of [`YuvColors::weights`]. With `y` less [`black`](Self::black) times
/// [`luma`](Self::luma), and `u` and `v` less 128/255: red is `y + red_v * v`, green
/// `y - green_u * u - green_v * v`, and blue `y + blue_u * u`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct YuvWeights {
    /// The luma of black.
    pub black: f32,
    /// Of luma, in all three.
    pub luma: f32,
    /// Of V in red.
    pub red_v: f32,
    /// Of U in green, taken away.
    pub green_u: f32,
    /// Of V in green, taken away.
    pub green_v: f32,
    /// Of U in blue.
    pub blue_u: f32,
}
