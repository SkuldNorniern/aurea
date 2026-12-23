//! How blocks are predicted.

/// Prediction from the samples around a block, in the order the specification numbers them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Dc,
    Vertical,
    Horizontal,
    D45,
    D135,
    D113,
    D157,
    D203,
    D67,
    Smooth,
    SmoothVertical,
    SmoothHorizontal,
    Paeth,
    /// Chroma that follows luma.
    FromLuma,
}

impl Mode {
    pub(super) const ALL: [Self; 14] = [
        Self::Dc,
        Self::Vertical,
        Self::Horizontal,
        Self::D45,
        Self::D135,
        Self::D113,
        Self::D157,
        Self::D203,
        Self::D67,
        Self::Smooth,
        Self::SmoothVertical,
        Self::SmoothHorizontal,
        Self::Paeth,
        Self::FromLuma,
    ];

    /// The angle in degrees of one with a direction.
    pub(super) const fn angle(self) -> Option<i32> {
        Some(match self {
            Self::Vertical => 90,
            Self::Horizontal => 180,
            Self::D45 => 45,
            Self::D135 => 135,
            Self::D113 => 113,
            Self::D157 => 157,
            Self::D203 => 203,
            Self::D67 => 67,
            _ => return None,
        })
    }

    pub(super) const fn is_smooth(self) -> bool {
        matches!(
            self,
            Self::Smooth | Self::SmoothVertical | Self::SmoothHorizontal
        )
    }

    /// Which statistics a block beside one with this mode uses.
    pub(super) const fn context(self) -> usize {
        [0, 1, 2, 3, 4, 4, 4, 4, 3, 0, 1, 2, 0, 0][self as usize]
    }
}

/// A transform in one direction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Kernel {
    #[default]
    Dct,
    Adst,
    /// The ADST the other way around.
    Flipped,
    Identity,
}

/// The transforms down and across.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Kernels {
    pub(super) down: Kernel,
    pub(super) across: Kernel,
}

/// The direction coefficients follow each other in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Class {
    Both,
    Across,
    Down,
}

const fn pair(down: Kernel, across: Kernel) -> Kernels {
    Kernels { down, across }
}

mod kernels {
    use super::Kernel::{Adst, Dct, Flipped, Identity};
    use super::{Kernels, pair};

    pub(super) const DCT: Kernels = pair(Dct, Dct);
    pub(super) const ADST_DCT: Kernels = pair(Adst, Dct);
    pub(super) const DCT_ADST: Kernels = pair(Dct, Adst);
    pub(super) const ADST: Kernels = pair(Adst, Adst);
    pub(super) const NONE: Kernels = pair(Identity, Identity);
    pub(super) const DOWN_DCT: Kernels = pair(Dct, Identity);
    pub(super) const ACROSS_DCT: Kernels = pair(Identity, Dct);
    const DOWN_ADST: Kernels = pair(Adst, Identity);
    const ACROSS_ADST: Kernels = pair(Identity, Adst);
    const DOWN_FLIPPED: Kernels = pair(Flipped, Identity);
    const ACROSS_FLIPPED: Kernels = pair(Identity, Flipped);
    const FLIPPED_DCT: Kernels = pair(Flipped, Dct);
    const DCT_FLIPPED: Kernels = pair(Dct, Flipped);
    const FLIPPED: Kernels = pair(Flipped, Flipped);
    const ADST_FLIPPED: Kernels = pair(Adst, Flipped);
    const FLIPPED_ADST: Kernels = pair(Flipped, Adst);

    /// The sets a type is chosen from, by its number.
    pub(super) static INTRA_7: [Kernels; 7] =
        [NONE, DCT, DOWN_DCT, ACROSS_DCT, ADST, ADST_DCT, DCT_ADST];
    pub(super) static INTRA_5: [Kernels; 5] = [NONE, DCT, ADST, ADST_DCT, DCT_ADST];
    pub(super) static COPY_16: [Kernels; 16] = [
        NONE,
        DOWN_DCT,
        ACROSS_DCT,
        DOWN_ADST,
        ACROSS_ADST,
        DOWN_FLIPPED,
        ACROSS_FLIPPED,
        DCT,
        ADST_DCT,
        DCT_ADST,
        FLIPPED_DCT,
        DCT_FLIPPED,
        ADST,
        FLIPPED,
        ADST_FLIPPED,
        FLIPPED_ADST,
    ];
    pub(super) static COPY_12: [Kernels; 12] = [
        NONE,
        DOWN_DCT,
        ACROSS_DCT,
        DCT,
        ADST_DCT,
        DCT_ADST,
        FLIPPED_DCT,
        DCT_FLIPPED,
        ADST,
        FLIPPED,
        ADST_FLIPPED,
        FLIPPED_ADST,
    ];
    pub(super) static COPY_2: [Kernels; 2] = [NONE, DCT];
    pub(super) static ONLY_DCT: [Kernels; 1] = [DCT];
}

/// The transform types there are for a size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Set {
    OnlyDct,
    Intra7,
    Intra5,
    Copy16,
    Copy12,
    Copy2,
}

impl Set {
    pub(super) fn types(self) -> &'static [Kernels] {
        match self {
            Self::OnlyDct => &kernels::ONLY_DCT,
            Self::Intra7 => &kernels::INTRA_7,
            Self::Intra5 => &kernels::INTRA_5,
            Self::Copy16 => &kernels::COPY_16,
            Self::Copy12 => &kernels::COPY_12,
            Self::Copy2 => &kernels::COPY_2,
        }
    }
}

impl Kernels {
    /// Those chroma predicted with `mode` has.
    pub(super) const fn of(mode: Mode) -> Self {
        match mode {
            Mode::Dc | Mode::D45 | Mode::FromLuma => kernels::DCT,
            Mode::Vertical | Mode::D113 | Mode::D67 | Mode::SmoothVertical => kernels::ADST_DCT,
            Mode::Horizontal | Mode::D157 | Mode::D203 | Mode::SmoothHorizontal => {
                kernels::DCT_ADST
            }
            Mode::D135 | Mode::Smooth | Mode::Paeth => kernels::ADST,
        }
    }

    pub(super) fn class(self) -> Class {
        match (
            self.down == Kernel::Identity,
            self.across == Kernel::Identity,
        ) {
            (true, false) => Class::Across,
            (false, true) => Class::Down,
            _ => Class::Both,
        }
    }

    /// Whether it leaves the coefficients as they are.
    pub(super) fn is_none(self) -> bool {
        self == kernels::NONE
    }
}
