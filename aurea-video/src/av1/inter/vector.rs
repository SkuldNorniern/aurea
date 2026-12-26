//! How far blocks moved (5.11.31, 5.11.32 and 7.10.2.10 of the specification).

use super::super::cdf::{VectorWay, Vectors};
use super::super::header::Moves;
use super::super::symbols::Symbols;

/// How far a block moved, in eighths of a sample of luma.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Vector {
    pub(in super::super) down: i16,
    pub(in super::super) across: i16,
}

impl Vector {
    /// One as near as vectors may go.
    pub(in super::super) fn new(down: i32, across: i32) -> Self {
        const MOST: i32 = (1 << 14) - 1;
        let [down, across] = [down, across].map(|way| way.clamp(-MOST, MOST) as i16);
        Self { down, across }
    }

    pub(super) fn each(self, change: impl Fn(i32) -> i32) -> Self {
        Self::new(change(self.down.into()), change(self.across.into()))
    }

    pub(super) fn opposite(self) -> Self {
        self.each(|way| -way)
    }

    /// The vector as exact as those of the frame are.
    pub(super) fn lowered(self, moves: &Moves) -> Self {
        if moves.precise {
            self
        } else if moves.whole {
            self.each(|way| way.signum() * ((way.abs() + 3) >> 3 << 3))
        } else {
            self.each(|way| way - way % 2)
        }
    }

    /// Reads one that differs from this.
    pub(super) fn read(
        self,
        symbols: &mut Symbols<'_>,
        statistics: &mut Vectors,
        moves: &Moves,
    ) -> Self {
        let changes = symbols.read(&mut statistics.joint);
        let [down, across] = &mut statistics.ways;
        let mut change = |way: &mut VectorWay, told: bool| {
            if told {
                read_change(symbols, way, moves)
            } else {
                0
            }
        };
        let down = change(down, changes & 2 != 0);
        let across = change(across, changes & 1 != 0);
        Self::new(i32::from(self.down) + down, i32::from(self.across) + across)
    }
}

/// Reads a change that is not 0.
fn read_change(symbols: &mut Symbols<'_>, way: &mut VectorWay, moves: &Moves) -> i32 {
    let negative = symbols.flag(&mut way.sign);
    let class = symbols.read(&mut way.class);
    let (samples, quarters, eighth) = if class == 0 {
        let low = symbols.flag(&mut way.low);
        let quarters = &mut way.low_quarters[usize::from(low)];
        (i32::from(low), quarters, &mut way.low_eighth)
    } else {
        let bits = way.bits[..class].iter_mut().enumerate();
        let samples = bits.fold(1 << class, |samples, (bit, cdf)| {
            samples | i32::from(symbols.flag(cdf)) << bit
        });
        (samples, &mut way.quarters, &mut way.eighth)
    };
    let quarters = if moves.whole {
        3
    } else {
        symbols.read(quarters) as i32
    };
    let eighth = !moves.precise || symbols.flag(eighth);
    let size = (samples << 3 | quarters << 1 | i32::from(eighth)) + 1;
    if negative { -size } else { size }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vectors_are_as_exact_as_the_frame_tells() {
        let vector = Vector::new(-13, 7);
        let mut moves = Moves::default();
        assert_eq!(vector.lowered(&moves), Vector::new(-12, 6));
        moves.whole = true;
        assert_eq!(vector.lowered(&moves), Vector::new(-16, 8));
        (moves.whole, moves.precise) = (false, true);
        assert_eq!(vector.lowered(&moves), vector);
    }
}
