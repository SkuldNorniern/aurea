//! Samples of one byte or two, so that all else is written once.

use alloc::sync::Arc;

use super::deep::{self, Cut, Rows};
use super::lane::{Lane, Samples, Short, Wide};
use super::weigh::{self, Lines};
use crate::frame::Planes;

/// The samples of a picture, of one byte or two.
#[derive(Clone, Debug)]
pub(crate) enum Picture {
    Bytes(Arc<Planes>),
    Deep(Arc<Planes<u16>>),
}

impl Picture {
    /// Whether nobody else has it.
    pub(crate) fn is_free(&self) -> bool {
        1 == match self {
            Self::Bytes(planes) => Arc::strong_count(planes),
            Self::Deep(planes) => Arc::strong_count(planes),
        }
    }
}

/// How sums are stored.
#[derive(Clone, Copy)]
pub(crate) struct How {
    /// The mean with what is there.
    pub(crate) mean: bool,
    pub(crate) depth: u8,
}

/// Does [`between`](Sample::between) with eight samples at once.
#[inline]
fn in_lanes<'a, S: Sample>(
    lines: Lines<'_, S>,
    taps: [i16; 8],
    how: How,
    out: impl Iterator<Item = &'a mut [S]>,
) {
    let Lines {
        samples,
        stride,
        step,
    } = lines;
    for (row, out) in out.enumerate() {
        let line = &samples[row * stride..];
        for (at, out) in out.chunks_mut(8).enumerate() {
            let line = &line[8 * at..];
            let lane = |tap: usize| {
                line[tap * step..]
                    .first_chunk()
                    .map_or(Short::zero(), S::load)
            };
            let lanes = [
                lane(0),
                lane(1),
                lane(2),
                lane(3),
                lane(4),
                lane(5),
                lane(6),
                lane(7),
            ];
            let sum = S::weigh(lanes, taps, how.depth);
            by_eight(out, |out| {
                let sum = if how.mean {
                    let both = sum.plus(S::load(out)).plus(Short::all(1));
                    both.part::<1>()
                } else {
                    sum
                };
                S::store(sum, out);
            });
        }
    }
}

pub(crate) trait Sample: Copy + Default + Into<u32> + Send + Sync + 'static {
    /// What the coefficients of such samples are transformed in.
    type Lanes: Lane;

    fn load(samples: &[Self; 8]) -> Short;

    /// Stores values that are samples.
    fn store(lane: Short, samples: &mut [Self; 8]);

    /// Eight times eight samples times 128ths, rounded, with what is no sample brought back.
    fn weigh(lanes: [Short; 8], by: [i16; 8], depth: u8) -> Short;

    /// Puts the sums of samples times 128ths in the rows of `out`. They have 4 samples or whole eights,
    /// and `lines` have eights.
    #[inline]
    fn between<'a>(
        lines: Lines<'_, Self>,
        taps: [i16; 8],
        how: How,
        out: impl Iterator<Item = &'a mut [Self]>,
    ) {
        in_lanes(lines, taps, how, out);
    }

    /// Puts the sums of samples times their factors, without the lowest `shift` bits, in `out`. Those
    /// of bytes keep all.
    fn raise<const N: usize>(lines: Lines<'_, Self>, by: [i16; N], shift: u32, out: Rows<'_>);

    /// Puts the means of two predictions with 14 bits in rows of samples of `depth`.
    fn mean<'a>(both: [&[u16]; 2], depth: u8, out: impl Iterator<Item = &'a mut [Self]>);

    /// The samples, if they are bytes.
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    fn bytes(_samples: &[Self]) -> Option<&[u8]> {
        None
    }

    fn bytes_mut(_samples: &mut [Self]) -> Option<&mut [u8]> {
        None
    }

    fn widened(samples: &[Self; 8]) -> [u16; 8];

    fn value(self) -> i32;

    /// `value`, which is a sample.
    fn of(value: i32) -> Self;

    fn most(depth: u8) -> u16 {
        u16::MAX >> (16 - depth)
    }

    /// The planes, if they have such samples.
    fn planes(picture: &Picture) -> Option<&Arc<Planes<Self>>>;

    fn picture(planes: Arc<Planes<Self>>) -> Picture;

    /// The planes, if they have such samples and nobody else has them.
    fn free(picture: Picture) -> Result<Planes<Self>, Picture>;
}

impl Sample for u8 {
    type Lanes = Short;

    #[inline(always)]
    fn load(samples: &[Self; 8]) -> Short {
        Short::load_bytes(samples)
    }

    #[inline(always)]
    fn store(lane: Short, samples: &mut [Self; 8]) {
        lane.store_bytes(samples);
    }

    #[inline(always)]
    fn weigh(lanes: [Short; 8], by: [i16; 8], _: u8) -> Short {
        Short::weigh_bytes(lanes, by)
    }

    #[inline]
    fn between<'a>(
        lines: Lines<'_, Self>,
        taps: [i16; 8],
        how: How,
        mut out: impl Iterator<Item = &'a mut [Self]>,
    ) {
        if weigh::bytes(lines, taps, how.mean, &mut out).is_none() {
            in_lanes(lines, taps, how, out);
        }
    }

    #[inline]
    fn raise<const N: usize>(lines: Lines<'_, Self>, by: [i16; N], _: u32, out: Rows<'_>) {
        deep::raise_bytes(lines, by, out);
    }

    #[inline]
    fn mean<'a>(both: [&[u16]; 2], _: u8, out: impl Iterator<Item = &'a mut [Self]>) {
        deep::mean_bytes(both, out);
    }

    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    #[inline(always)]
    fn bytes(samples: &[Self]) -> Option<&[u8]> {
        Some(samples)
    }

    #[inline(always)]
    fn bytes_mut(samples: &mut [Self]) -> Option<&mut [u8]> {
        Some(samples)
    }

    #[inline(always)]
    fn widened(samples: &[Self; 8]) -> [u16; 8] {
        samples.map(u16::from)
    }

    #[inline(always)]
    fn value(self) -> i32 {
        self.into()
    }

    #[inline(always)]
    fn of(value: i32) -> Self {
        value as Self
    }

    fn planes(picture: &Picture) -> Option<&Arc<Planes<Self>>> {
        match picture {
            Picture::Bytes(planes) => Some(planes),
            Picture::Deep(_) => None,
        }
    }

    fn picture(planes: Arc<Planes<Self>>) -> Picture {
        Picture::Bytes(planes)
    }

    fn free(picture: Picture) -> Result<Planes<Self>, Picture> {
        match picture {
            Picture::Bytes(planes) => Arc::try_unwrap(planes).map_err(Picture::Bytes),
            Picture::Deep(_) => Err(picture),
        }
    }
}

impl Sample for u16 {
    type Lanes = Wide;

    #[inline(always)]
    fn load(samples: &[Self; 8]) -> Short {
        <Short as Samples>::load(samples)
    }

    #[inline(always)]
    fn store(lane: Short, samples: &mut [Self; 8]) {
        Samples::store(lane, samples);
    }

    #[inline(always)]
    fn weigh(lanes: [Short; 8], by: [i16; 8], depth: u8) -> Short {
        let most = Short::all(Self::most(depth) as i16);
        Short::weigh_8(lanes, by, 7).within(Short::zero(), most)
    }

    #[inline]
    fn raise<const N: usize>(lines: Lines<'_, Self>, by: [i16; N], shift: u32, out: Rows<'_>) {
        deep::raise(lines, by, Cut { more: 0, shift }, out);
    }

    #[inline]
    fn mean<'a>(both: [&[u16]; 2], depth: u8, out: impl Iterator<Item = &'a mut [Self]>) {
        deep::mean(both, depth, out);
    }

    #[inline(always)]
    fn widened(samples: &[Self; 8]) -> [u16; 8] {
        *samples
    }

    #[inline(always)]
    fn value(self) -> i32 {
        self.into()
    }

    #[inline(always)]
    fn of(value: i32) -> Self {
        value as Self
    }

    fn planes(picture: &Picture) -> Option<&Arc<Planes<Self>>> {
        match picture {
            Picture::Bytes(_) => None,
            Picture::Deep(planes) => Some(planes),
        }
    }

    fn picture(planes: Arc<Planes<Self>>) -> Picture {
        Picture::Deep(planes)
    }

    fn free(picture: Picture) -> Result<Planes<Self>, Picture> {
        match picture {
            Picture::Deep(planes) => Arc::try_unwrap(planes).map_err(Picture::Deep),
            Picture::Bytes(_) => Err(picture),
        }
    }
}

/// Does `change` to 8 samples, or to 4 and any others.
#[inline(always)]
pub(crate) fn by_eight<S: Sample>(row: &mut [S], change: impl FnOnce(&mut [S; 8])) {
    if let Some(row) = row.first_chunk_mut::<8>() {
        change(row);
    } else if let Some(row) = row.first_chunk_mut::<4>() {
        let mut whole = [S::default(); 8];
        whole[..4].copy_from_slice(row);
        change(&mut whole);
        row.copy_from_slice(&whole[..4]);
    }
}
