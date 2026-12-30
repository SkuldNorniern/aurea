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
    /// That of video of so many rows that does not tell.
    pub(crate) const fn of_height(rows: u32) -> Self {
        /// Most rows of video that is not HD.
        const SD: u32 = 576;
        if rows <= SD { Self::Bt601 } else { Self::Bt709 }
    }

    /// The parts of red and blue in luma.
    pub(crate) const fn luma_parts(self) -> (f32, f32) {
        match self {
            Self::Bt601 => (0.299, 0.114),
            Self::Bt709 => (0.2126, 0.0722),
            Self::Bt2020 => (0.2627, 0.0593),
        }
    }
}

/// How the light of a picture follows its samples.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum YuvTransfer {
    /// As a usual screen takes it.
    #[default]
    Sdr,
    /// HDR of up to 10,000 nits (SMPTE ST 2084), in the colours of BT.2020.
    Pq,
    /// Hybrid log-gamma, HDR relative to the screen, in the colours of BT.2020.
    Hlg,
}

impl YuvTransfer {
    /// The one of a `transfer_characteristics` code point of ITU-T H.273, as media files have it.
    pub const fn from_code(code: u8) -> Self {
        match code {
            16 => Self::Pq,
            18 => Self::Hlg,
            _ => Self::Sdr,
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
    /// HDR is drawn with the light a usual screen has.
    pub transfer: YuvTransfer,
}

impl YuvColors {
    /// The colours of `matrix`, in the full range or the limited one.
    pub const fn new(matrix: YuvMatrix, full_range: bool) -> Self {
        Self {
            matrix,
            full_range,
            transfer: YuvTransfer::Sdr,
        }
    }

    /// The same with light that follows `transfer`.
    #[must_use]
    pub const fn transfer(self, transfer: YuvTransfer) -> Self {
        Self { transfer, ..self }
    }

    /// The factors to RGB, for samples of a byte and colours from 0 to 1.
    pub fn weights(self) -> YuvWeights {
        self.weights_of(255.0, 1.0)
    }

    /// [`weights`](Self::weights) for the samples of a [deep](crate::Frame::is_deep) picture.
    pub fn deep_weights(self) -> YuvWeights {
        // the highest value 10 bits have in 16
        const MOST: f32 = 65472.0;
        let weights = self.weights_of(65535.0, 256.0);
        if self.full_range {
            let more = 65535.0 / MOST;
            let YuvWeights { grey, black, .. } = weights;
            return YuvWeights {
                grey,
                black,
                ..weights.times(more)
            };
        }
        weights
    }

    /// For samples up to `most`, of which one of a byte makes `unit`.
    fn weights_of(self, most: f32, unit: f32) -> YuvWeights {
        let (red, blue) = self.matrix.luma_parts();
        let (black, luma, chroma) = if self.full_range {
            (0.0, 1.0, 1.0)
        } else {
            (
                16.0 * unit / most,
                most / (219.0 * unit),
                most / (224.0 * unit),
            )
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
            grey: 128.0 * unit / most,
        }
    }
}

impl YuvWeights {
    fn times(self, by: f32) -> Self {
        Self {
            luma: self.luma * by,
            red_v: self.red_v * by,
            green_u: self.green_u * by,
            green_v: self.green_v * by,
            blue_u: self.blue_u * by,
            ..self
        }
    }
}

/// The factors of [`YuvColors::weights`]. With `y` less [`black`](Self::black) times
/// [`luma`](Self::luma), and `u` and `v` less [`grey`](Self::grey): red is `y + red_v * v`, green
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
    /// The chroma of grey.
    pub grey: f32,
}
