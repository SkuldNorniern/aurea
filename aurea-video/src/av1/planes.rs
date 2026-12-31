//! The samples of a frame: bytes when they have 8 bits, else two each.

use alloc::vec::Vec;

use crate::Error;
use crate::common::deep::{self, Cut, Rows};
use crate::common::lane::{Lane, Long, Short};
use crate::common::picture::Plane;
use crate::common::sample::Sample;
use crate::common::weigh::Lines;

#[derive(Clone, Debug)]
pub(super) enum Planes {
    Bytes(Vec<Plane<u8>>),
    Deep(Vec<Plane<u16>>),
}

/// Does the same with the planes of either kind.
macro_rules! with_planes {
    ($all:expr, $planes:ident => $done:expr) => {
        match $all {
            Planes::Bytes($planes) => $done,
            Planes::Deep($planes) => $done,
        }
    };
}
pub(super) use with_planes;

impl Default for Planes {
    fn default() -> Self {
        Self::Bytes(Vec::new())
    }
}

impl Planes {
    /// Planes of so many samples across and down each.
    pub(super) fn new(
        depth: u8,
        sizes: impl Iterator<Item = (usize, usize)>,
    ) -> Result<Self, Error> {
        fn all<S: Sample>(
            sizes: impl Iterator<Item = (usize, usize)>,
        ) -> Result<Vec<Plane<S>>, Error> {
            sizes
                .map(|(width, height)| Plane::new(width, height))
                .collect()
        }
        Ok(if depth == 8 {
            Self::Bytes(all(sizes)?)
        } else {
            Self::Deep(all(sizes)?)
        })
    }
}

/// Samples that [`Planes`] have.
pub(super) trait Stored: Sample {
    /// What their coefficients are transformed in.
    type Steps: Lane;

    /// The planes, if they have such samples.
    fn all(planes: &Planes) -> Option<&[Plane<Self>]>;

    fn keep(planes: Vec<Plane<Self>>) -> Planes;

    /// Puts the sums of samples times their even factors in `out`. `cut` is by how many bits they are
    /// rounded, and what they are less then.
    fn filter<const N: usize>(lines: Lines<'_, Self>, by: [i16; N], cut: (u32, i16), out: Rows<'_>);
}

impl Stored for u8 {
    type Steps = Short;

    fn all(planes: &Planes) -> Option<&[Plane<Self>]> {
        match planes {
            Planes::Bytes(planes) => Some(planes),
            Planes::Deep(_) => None,
        }
    }

    fn keep(planes: Vec<Plane<Self>>) -> Planes {
        Planes::Bytes(planes)
    }

    #[inline]
    fn filter<const N: usize>(
        lines: Lines<'_, Self>,
        by: [i16; N],
        (shift, bias): (u32, i16),
        out: Rows<'_>,
    ) {
        // with half of each factor the sums have 16 bits
        deep::round_bytes(lines, by.map(|by| by >> 1), (shift - 1, bias), out);
    }
}

impl Stored for u16 {
    type Steps = Long;

    fn all(planes: &Planes) -> Option<&[Plane<Self>]> {
        match planes {
            Planes::Bytes(_) => None,
            Planes::Deep(planes) => Some(planes),
        }
    }

    fn keep(planes: Vec<Plane<Self>>) -> Planes {
        Planes::Deep(planes)
    }

    #[inline]
    fn filter<const N: usize>(
        lines: Lines<'_, Self>,
        by: [i16; N],
        (shift, bias): (u32, i16),
        out: Rows<'_>,
    ) {
        let more = (1 << (shift - 1)) - (i32::from(bias) << shift);
        deep::raise(lines, by, Cut { more, shift }, out);
    }
}
