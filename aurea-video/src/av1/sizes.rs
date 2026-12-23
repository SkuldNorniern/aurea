//! Sizes of blocks and transforms.

/// A block, or a part of a plane, in units of 4 samples as powers of two.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Block {
    pub(super) across: u8,
    pub(super) down: u8,
}

impl Block {
    pub(super) const fn square(size: u8) -> Self {
        Self {
            across: size,
            down: size,
        }
    }

    pub(super) const fn new(across: u8, down: u8) -> Self {
        Self { across, down }
    }

    /// Units of 4 samples across.
    pub(super) const fn columns(self) -> usize {
        1 << self.across
    }

    pub(super) const fn rows(self) -> usize {
        1 << self.down
    }

    /// Whether it is larger than 4 by 8 or 8 by 4 samples.
    pub(super) const fn is_large(self) -> bool {
        self.across + self.down > 1
    }

    pub(super) fn longest(self) -> u8 {
        self.across.max(self.down)
    }

    /// Of a plane with so much less samples, as powers of two.
    pub(super) const fn on_plane(self, (across, down): (u8, u8)) -> Self {
        Self {
            across: self.across.saturating_sub(across),
            down: self.down.saturating_sub(down),
        }
    }

    /// The largest transform.
    pub(super) fn transform(self) -> Transform {
        Transform {
            across: self.across.min(4),
            down: self.down.min(4),
        }
    }

    /// Its number in the specification.
    pub(super) const fn number(self) -> usize {
        /// By across, then down. What there is not is 0.
        const NUMBERS: [[u8; 6]; 6] = [
            [0, 1, 16, 0, 0, 0],
            [2, 3, 4, 18, 0, 0],
            [17, 5, 6, 7, 20, 0],
            [0, 19, 8, 9, 10, 0],
            [0, 0, 21, 11, 12, 13],
            [0, 0, 0, 0, 14, 15],
        ];
        NUMBERS[self.across as usize][self.down as usize] as usize
    }
}

/// A transform, in units of 4 samples as powers of two. 4, 64 samples, is the most.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Transform {
    pub(super) across: u8,
    pub(super) down: u8,
}

impl Transform {
    pub(super) const T4: Self = Self { across: 0, down: 0 };

    pub(super) const fn new(across: u8, down: u8) -> Self {
        Self { across, down }
    }

    /// Units of 4 samples across.
    pub(super) const fn columns(self) -> usize {
        1 << self.across
    }

    pub(super) const fn rows(self) -> usize {
        1 << self.down
    }

    /// Samples across.
    pub(super) const fn width(self) -> usize {
        4 << self.across
    }

    pub(super) const fn height(self) -> usize {
        4 << self.down
    }

    pub(super) fn longest(self) -> u8 {
        self.across.max(self.down)
    }

    pub(super) fn shortest(self) -> u8 {
        self.across.min(self.down)
    }

    /// Half of it, or a quarter when it is square.
    pub(super) fn split(self) -> Self {
        let (across, down) = (self.across, self.down);
        Self {
            across: across - u8::from(across >= down && across > 0),
            down: down - u8::from(down >= across && down > 0),
        }
    }

    /// The part that has coefficients: 32 samples at most each way.
    pub(super) fn coded(self) -> Self {
        Self {
            across: self.across.min(3),
            down: self.down.min(3),
        }
    }
}
