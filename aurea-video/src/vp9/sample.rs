//! Samples of one byte or two, so that all else is written once.

use alloc::sync::Arc;

use super::picture::Picture;
use crate::common::lane::{Lane, Samples, Short, Wide};
use crate::frame::Planes;

pub(super) trait Sample: Copy + Default + Into<u32> + Send + Sync + 'static {
    /// What the coefficients of such samples are transformed in.
    type Lanes: Lane;

    fn load(samples: &[Self; 8]) -> Short;

    /// Stores values that are samples.
    fn store(lane: Short, samples: &mut [Self; 8]);

    /// Eight times eight samples times 128ths, rounded, with what is no sample brought back.
    fn weigh(lanes: [Short; 8], by: [i16; 8], depth: u8) -> Short;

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
