//! How samples that are not compressed are laid out.

/// What a sample is. All are little endian.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Format {
    /// From 0 to 255, with 128 as nothing.
    U8,
    /// 16 bits with a sign.
    I16,
    /// 24 bits with a sign, in three bytes.
    I24,
    /// 32 bits with a sign.
    I32,
    /// Floats from -1 to 1.
    F32,
    /// Floats from -1 to 1, of 64 bits.
    F64,
}

impl Format {
    /// The bytes of a sample.
    #[must_use]
    pub fn size(self) -> u32 {
        match self {
            Self::U8 => 1,
            Self::I16 => 2,
            Self::I24 => 3,
            Self::I32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }
}

/// The samples of a track, one of each channel in turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Layout {
    /// Samples in a second, of each channel.
    pub rate: u32,
    /// How many channels there are.
    pub channels: u8,
    /// What a sample is.
    pub format: Format,
}
