//! What is done to a decoded picture before it is shown: cut, turned or mirrored.

use super::boxes::Reader;
use crate::{Error, filled};
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// Cut to a size around a point given from the middle, each a fraction.
    Cut {
        size: [Fraction; 2],
        middle: [Fraction; 2],
    },
    /// By quarter turns to the left.
    Turned(u8),
    /// Left and right change places if `across`, else top and bottom.
    Mirrored { across: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Fraction(i64, i64);

impl Fraction {
    fn read(content: &mut Reader<'_>) -> Result<Self, Error> {
        let [over, under] = [content.u32()?, content.u32()?];
        // the parts of the middle can be negative
        let over = i64::from(over.cast_signed());
        if under == 0 || under > i32::MAX as u32 {
            return Err(Error::Damaged);
        }
        Ok(Self(over, under.into()))
    }
}

impl Place {
    pub(super) fn clean(content: &mut Reader<'_>) -> Result<Self, Error> {
        let mut next = || Fraction::read(content);
        Ok(Self::Cut {
            size: [next()?, next()?],
            middle: [next()?, next()?],
        })
    }

    /// Does it to `pixels`, RGBA8 of `size`, and gives the new size.
    pub(super) fn apply(
        self,
        pixels: &mut Vec<u8>,
        (width, height): (usize, usize),
    ) -> Result<(usize, usize), Error> {
        match self {
            Self::Cut { size, middle } => {
                let (left, columns) = span(width, size[0], middle[0])?;
                let (top, rows) = span(height, size[1], middle[1])?;
                for row in 0..rows {
                    let from = ((top + row) * width + left) * 4;
                    pixels.copy_within(from..from + columns * 4, row * columns * 4);
                }
                pixels.truncate(columns * rows * 4);
                Ok((columns, rows))
            }
            Self::Turned(0) => Ok((width, height)),
            Self::Turned(2) => {
                pixels.as_chunks_mut::<4>().0.reverse();
                Ok((width, height))
            }
            Self::Turned(turns) => {
                let mut turned = filled(pixels.len(), 0)?;
                let from = pixels.as_chunks::<4>().0;
                let to = turned.as_chunks_mut::<4>().0;
                for (y, row) in to.chunks_exact_mut(height).enumerate() {
                    for (x, pixel) in row.iter_mut().enumerate() {
                        *pixel = if turns == 1 {
                            from[x * width + width - 1 - y]
                        } else {
                            from[(height - 1 - x) * width + y]
                        };
                    }
                }
                *pixels = turned;
                Ok((height, width))
            }
            Self::Mirrored { across: true } => {
                for row in pixels.as_chunks_mut::<4>().0.chunks_exact_mut(width) {
                    row.reverse();
                }
                Ok((width, height))
            }
            Self::Mirrored { across: false } => {
                let (top, bottom) = pixels.split_at_mut(height / 2 * width * 4);
                let bottom = bottom.rchunks_exact_mut(width * 4);
                for (above, below) in top.chunks_exact_mut(width * 4).zip(bottom) {
                    above.swap_with_slice(below);
                }
                Ok((width, height))
            }
        }
    }
}

/// Where a cut of `size` starts and how long it is, in a side of `len`.
fn span(len: usize, size: Fraction, middle: Fraction) -> Result<(usize, usize), Error> {
    let size = size.0 / size.1;
    let len = i64::try_from(len).map_err(|_| Error::Damaged)?;
    // half the rest, moved by the fraction
    let start = ((len - size) * middle.1 + 2 * middle.0).div_euclid(2 * middle.1);
    if size <= 0 || start < 0 || start + size > len {
        return Err(Error::Damaged);
    }
    let place = |value: i64| usize::try_from(value).map_err(|_| Error::Damaged);
    Ok((place(start)?, place(size)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Applies `place` to a picture 3 by 2 with a letter for each pixel, and gives its rows.
    fn letters(place: Place) -> Vec<Vec<u8>> {
        let mut pixels: Vec<u8> = b"abcdef".iter().flat_map(|&letter| [letter; 4]).collect();
        let (width, height) = place.apply(&mut pixels, (3, 2)).unwrap();
        assert_eq!(pixels.len(), width * height * 4);
        let letters: Vec<u8> = pixels.iter().copied().step_by(4).collect();
        letters.chunks(width).map(<[u8]>::to_vec).collect()
    }

    #[test]
    fn turns_go_to_the_left() {
        assert_eq!(letters(Place::Turned(1)), [b"cf", b"be", b"ad"]);
        assert_eq!(letters(Place::Turned(2)), [b"fed", b"cba"]);
        assert_eq!(letters(Place::Turned(3)), [b"da", b"eb", b"fc"]);
    }

    #[test]
    fn mirrors_swap_sides() {
        assert_eq!(letters(Place::Mirrored { across: true }), [b"cba", b"fed"]);
        assert_eq!(letters(Place::Mirrored { across: false }), [b"def", b"abc"]);
    }

    #[test]
    fn cuts_lie_around_the_middle_and_stay_inside() {
        let cut = |width: i64, moved: Fraction| Place::Cut {
            size: [Fraction(width, 1), Fraction(2, 1)],
            middle: [moved, Fraction(0, 1)],
        };
        assert_eq!(letters(cut(1, Fraction(0, 1))), [b"b", b"e"]);
        assert_eq!(letters(cut(2, Fraction(1, 2))), [b"bc", b"ef"]);
        let mut pixels = alloc::vec![0; 24];
        let outside = cut(2, Fraction(3, 2)).apply(&mut pixels, (3, 2));
        assert_eq!(outside, Err(Error::Damaged));
    }
}
