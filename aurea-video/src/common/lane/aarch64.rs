//! With NEON, which every `aarch64` processor has.

use core::arch::aarch64::*;

use super::{Found, Lane, Samples, Total};

#[derive(Clone, Copy)]
pub(crate) struct Short(int16x8_t);

impl From<int16x8_t> for Short {
    #[inline(always)]
    fn from(values: int16x8_t) -> Self {
        Self(values)
    }
}

impl From<Short> for int16x8_t {
    #[inline(always)]
    fn from(values: Short) -> Self {
        values.0
    }
}

/// The sums of both times their factors, the first four and the last.
#[inline(always)]
fn products(a: Short, by: i32, b: Short, other: i32) -> (int32x4_t, int32x4_t) {
    let (by, other) = (by as i16, other as i16);
    // SAFETY: NEON is part of the target.
    unsafe {
        let low = vmull_n_s16(vget_low_s16(a.0), by);
        let high = vmull_n_s16(vget_high_s16(a.0), by);
        (
            vmlal_n_s16(low, vget_low_s16(b.0), other),
            vmlal_n_s16(high, vget_high_s16(b.0), other),
        )
    }
}

/// Sums without the lowest `N` bits, rounded and put together.
#[inline(always)]
fn joined<const N: i32>(low: int32x4_t, high: int32x4_t) -> Short {
    // SAFETY: NEON is part of the target.
    unsafe {
        Short(vcombine_s16(
            vqrshrn_n_s32::<N>(low),
            vqrshrn_n_s32::<N>(high),
        ))
    }
}

#[inline(always)]
fn products_4([a, b, c, d]: [Short; 4], by: [i32; 4]) -> (int32x4_t, int32x4_t) {
    let first = products(a, by[0], b, by[1]);
    let second = products(c, by[2], d, by[3]);
    // SAFETY: NEON is part of the target.
    unsafe { (vaddq_s32(first.0, second.0), vaddq_s32(first.1, second.1)) }
}

impl Lane for Short {
    #[inline(always)]
    fn zero() -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vdupq_n_s16(0) })
    }

    #[inline(always)]
    fn new(values: [i32; 8]) -> Self {
        // SAFETY: both halves are 16 bytes to read.
        unsafe {
            let low = vld1q_s32(values[..4].as_ptr());
            let high = vld1q_s32(values[4..].as_ptr());
            Self(vcombine_s16(vqmovn_s32(low), vqmovn_s32(high)))
        }
    }

    #[inline(always)]
    fn sum(self, other: Self, _: i32) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vqaddq_s16(self.0, other.0) })
    }

    #[inline(always)]
    fn difference(self, other: Self, _: i32) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vqsubq_s16(self.0, other.0) })
    }

    #[inline(always)]
    fn mix<const N: i32>(self, by: i32, other: Self, other_by: i32) -> Self {
        let (low, high) = products(self, by, other, other_by);
        joined::<N>(low, high)
    }

    #[inline(always)]
    fn mix_4<const N: i32>(lanes: [Self; 4], by: [i32; 4]) -> Self {
        let (low, high) = products_4(lanes, by);
        joined::<N>(low, high)
    }

    #[inline(always)]
    fn round(self, shift: u32, _: i32) -> Self {
        // SAFETY: NEON is part of the target. A shift to the left by less than 0 is one to the right.
        Self(unsafe { vrshlq_s16(self.0, vdupq_n_s16(-(shift as i16))) })
    }

    #[inline(always)]
    fn add_to<const N: i32>(self, samples: &mut [u16; 8], most: u16) {
        // SAFETY: `samples` are 16 bytes to read and write.
        unsafe {
            let samples = samples.as_mut_ptr().cast::<i16>();
            let sum = vqaddq_s16(vld1q_s16(samples), vrshrq_n_s16::<N>(self.0));
            let sum = vmaxq_s16(sum, vdupq_n_s16(0));
            vst1q_s16(samples, vminq_s16(sum, vdupq_n_s16(most.cast_signed())));
        }
    }

    #[inline(always)]
    fn turned(mut lanes: [Self; 8]) -> [Self; 8] {
        // SAFETY: NEON is part of the target.
        let mixed =
            |a: Self, b: Self| unsafe { [Self(vzip1q_s16(a.0, b.0)), Self(vzip2q_s16(a.0, b.0))] };
        // each round takes both halves in turns
        for _ in 0..3 {
            let [a, b, c, d, e, f, g, h] = lanes;
            let [a, b] = [mixed(a, e), mixed(b, f)];
            let [c, d] = [mixed(c, g), mixed(d, h)];
            lanes = [a[0], a[1], b[0], b[1], c[0], c[1], d[0], d[1]];
        }
        lanes
    }
}

impl Samples for Short {
    #[inline(always)]
    fn load(samples: &[u16; 8]) -> Self {
        // SAFETY: `samples` are 16 bytes to read.
        Self(unsafe { vreinterpretq_s16_u16(vld1q_u16(samples.as_ptr())) })
    }

    #[inline(always)]
    fn store(self, samples: &mut [u16; 8]) {
        // SAFETY: `samples` are 16 bytes to write.
        unsafe { vst1q_u16(samples.as_mut_ptr(), vreinterpretq_u16_s16(self.0)) }
    }

    #[inline(always)]
    fn all(value: i16) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vdupq_n_s16(value) })
    }

    #[inline(always)]
    fn plus(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vaddq_s16(self.0, other.0) })
    }

    #[inline(always)]
    fn minus(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vsubq_s16(self.0, other.0) })
    }

    #[inline(always)]
    fn apart(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vabdq_s16(self.0, other.0) })
    }

    #[inline(always)]
    fn above(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vreinterpretq_s16_u16(vcgtq_s16(self.0, other.0)) })
    }

    #[inline(always)]
    fn or(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vorrq_s16(self.0, other.0) })
    }

    #[inline(always)]
    fn every(self) -> bool {
        // SAFETY: NEON is part of the target.
        unsafe { vminvq_u16(vreinterpretq_u16_s16(self.0)) == u16::MAX }
    }

    #[inline(always)]
    fn pick(self, yes: Self, no: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vbslq_s16(vreinterpretq_u16_s16(self.0), yes.0, no.0) })
    }

    #[inline(always)]
    fn right<const N: i32>(self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vshrq_n_s16::<N>(self.0) })
    }

    #[inline(always)]
    fn part<const N: i32>(self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vreinterpretq_s16_u16(vshrq_n_u16::<N>(vreinterpretq_u16_s16(self.0))) })
    }

    #[inline(always)]
    fn within(self, least: Self, most: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vminq_s16(vmaxq_s16(self.0, least.0), most.0) })
    }

    #[inline(always)]
    fn weigh(lanes: [Self; 4], by: [i16; 4]) -> Self {
        let (low, high) = products_4(lanes, by.map(i32::from));
        joined::<16>(low, high)
    }

    #[inline(always)]
    fn weigh_8([a, b, c, d, e, f, g, h]: [Self; 8], by: [i16; 8], shift: u32) -> Self {
        let by = by.map(i32::from);
        let first = products_4([a, b, c, d], [by[0], by[1], by[2], by[3]]);
        let second = products_4([e, f, g, h], [by[4], by[5], by[6], by[7]]);
        // SAFETY: NEON is part of the target.
        Self(unsafe {
            let shift = vdupq_n_s32(-(shift as i32));
            let low = vrshlq_s32(vaddq_s32(first.0, second.0), shift);
            let high = vrshlq_s32(vaddq_s32(first.1, second.1), shift);
            vcombine_s16(vqmovn_s32(low), vqmovn_s32(high))
        })
    }

    #[inline(always)]
    fn weigh_bytes([a, b, c, d, e, f, g, h]: [Self; 8], by: [i16; 8]) -> Self {
        // SAFETY: NEON is part of the target.
        unsafe {
            let around = vmulq_n_s16(a.0, by[0]);
            let around = vmlaq_n_s16(around, b.0, by[1]);
            let around = vmlaq_n_s16(around, c.0, by[2]);
            let around = vmlaq_n_s16(around, f.0, by[5]);
            let around = vmlaq_n_s16(around, g.0, by[6]);
            let around = vmlaq_n_s16(around, h.0, by[7]);
            // beyond the end only where the whole sum is
            let sum = vqaddq_s16(around, vmulq_n_s16(d.0, by[3]));
            let sum = vqaddq_s16(sum, vmulq_n_s16(e.0, by[4]));
            Self(vreinterpretq_s16_u16(vmovl_u8(vqrshrun_n_s16::<7>(sum))))
        }
    }

    #[inline(always)]
    fn load_bytes(samples: &[u8; 8]) -> Self {
        // SAFETY: `samples` are 8 bytes to read.
        Self(unsafe { vreinterpretq_s16_u16(vmovl_u8(vld1_u8(samples.as_ptr()))) })
    }

    #[inline(always)]
    fn store_bytes(self, samples: &mut [u8; 8]) {
        // SAFETY: `samples` are 8 bytes to write.
        unsafe { vst1_u8(samples.as_mut_ptr(), vqmovun_s16(self.0)) }
    }

    #[inline(always)]
    fn blend([a, b]: [Self; 2], [by_a, by_b]: [Self; 2], more: i32, shift: u32) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe {
            let more = vdupq_n_s32(more);
            let shift = vdupq_n_s32(-(shift as i32));
            let low = vmlal_s16(more, vget_low_s16(a.0), vget_low_s16(by_a.0));
            let low = vmlal_s16(low, vget_low_s16(b.0), vget_low_s16(by_b.0));
            let high = vmlal_s16(more, vget_high_s16(a.0), vget_high_s16(by_a.0));
            let high = vmlal_s16(high, vget_high_s16(b.0), vget_high_s16(by_b.0));
            vcombine_s16(
                vqmovn_s32(vrshlq_s32(low, shift)),
                vqmovn_s32(vrshlq_s32(high, shift)),
            )
        })
    }

    #[inline(always)]
    fn times(self, by: i16) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vmulq_n_s16(self.0, by) })
    }

    #[inline(always)]
    fn times_high(self, by: i16) -> Self {
        // SAFETY: NEON is part of the target.
        unsafe {
            let low = vmull_n_s16(vget_low_s16(self.0), by);
            let high = vmull_high_n_s16(self.0, by);
            Self(vuzp2q_s16(
                vreinterpretq_s16_s32(low),
                vreinterpretq_s16_s32(high),
            ))
        }
    }

    #[inline(always)]
    fn turned_fours([a, b, c, d]: [Self; 4]) -> [Self; 4] {
        // SAFETY: NEON is part of the target.
        unsafe {
            let two = |one, other| {
                let (even, odd) = (vtrn1q_s16(one, other), vtrn2q_s16(one, other));
                [vreinterpretq_s32_s16(even), vreinterpretq_s32_s16(odd)]
            };
            let ([a, b], [c, d]) = (two(a.0, b.0), two(c.0, d.0));
            [
                vtrn1q_s32(a, c),
                vtrn1q_s32(b, d),
                vtrn2q_s32(a, c),
                vtrn2q_s32(b, d),
            ]
            .map(|lane| Self(vreinterpretq_s16_s32(lane)))
        }
    }

    #[inline(always)]
    fn least(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vminq_s16(self.0, other.0) })
    }

    #[inline(always)]
    fn most(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vmaxq_s16(self.0, other.0) })
    }

    #[inline(always)]
    fn pull(self, from: Self, strength: i16, shift: u32) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe {
            let by = vsubq_s16(self.0, from.0);
            let size = vabsq_s16(by);
            let less = vshlq_s16(size, vdupq_n_s16(-(shift as i16)));
            let less = vmaxq_s16(vsubq_s16(vdupq_n_s16(strength), less), vdupq_n_s16(0));
            let less = vminq_s16(less, size);
            vbslq_s16(vcltzq_s16(by), vnegq_s16(less), less)
        })
    }

    #[inline(always)]
    fn load_halves(low: &[u16; 4], high: &[u16; 4]) -> Self {
        // SAFETY: each is 8 bytes to read.
        Self(unsafe {
            vreinterpretq_s16_u16(vcombine_u16(
                vld1_u16(low.as_ptr()),
                vld1_u16(high.as_ptr()),
            ))
        })
    }

    #[inline(always)]
    fn store_halves(self, low: &mut [u16; 4], high: &mut [u16; 4]) {
        // SAFETY: each is 8 bytes to write.
        unsafe {
            let samples = vreinterpretq_u16_s16(self.0);
            vst1_u16(low.as_mut_ptr(), vget_low_u16(samples));
            vst1_u16(high.as_mut_ptr(), vget_high_u16(samples));
        }
    }

    #[inline(always)]
    fn moved(self, by: usize) -> [Self; 2] {
        // SAFETY: NEON is part of the target.
        let (first, second) = unsafe {
            let zero = vdupq_n_s16(0);
            match by {
                1 => (vextq_s16::<7>(zero, self.0), vextq_s16::<7>(self.0, zero)),
                2 => (vextq_s16::<6>(zero, self.0), vextq_s16::<6>(self.0, zero)),
                3 => (vextq_s16::<5>(zero, self.0), vextq_s16::<5>(self.0, zero)),
                4 => (vextq_s16::<4>(zero, self.0), vextq_s16::<4>(self.0, zero)),
                5 => (vextq_s16::<3>(zero, self.0), vextq_s16::<3>(self.0, zero)),
                6 => (vextq_s16::<2>(zero, self.0), vextq_s16::<2>(self.0, zero)),
                7 => (vextq_s16::<1>(zero, self.0), vextq_s16::<1>(self.0, zero)),
                _ => (self.0, zero),
            }
        };
        [Self(first), Self(second)]
    }

    #[inline(always)]
    fn reversed(self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe {
            let halves = vrev64q_s16(self.0);
            vextq_s16::<4>(halves, halves)
        })
    }

    #[inline(always)]
    fn paired(self) -> Self {
        // SAFETY: NEON is part of the target.
        Self(unsafe { vpaddq_s16(self.0, vdupq_n_s16(0)) })
    }

    #[inline(always)]
    fn rgba(colors: [Self; 3], pixels: &mut [[u8; 4]; 8]) {
        // SAFETY: `pixels` are 32 bytes to write.
        unsafe {
            let [red, green, blue] = colors.map(|color| vqmovun_s16(color.0));
            vst4_u8(
                pixels.as_mut_ptr().cast(),
                uint8x8x4_t(red, green, blue, vdup_n_u8(255)),
            );
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Sums(int32x4_t, int32x4_t);

impl Total for Sums {
    type Lane = Short;

    #[inline(always)]
    fn of([a, b]: [Short; 2], by: [i16; 2]) -> Self {
        let (low, high) = products(a, by[0].into(), b, by[1].into());
        Self(low, high)
    }

    #[inline(always)]
    fn plus(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        unsafe { Self(vaddq_s32(self.0, other.0), vaddq_s32(self.1, other.1)) }
    }

    #[inline(always)]
    fn minus(self, other: Self) -> Self {
        // SAFETY: NEON is part of the target.
        unsafe { Self(vsubq_s32(self.0, other.0), vsubq_s32(self.1, other.1)) }
    }

    #[inline(always)]
    fn more(self, by: i32) -> Self {
        // SAFETY: NEON is part of the target.
        let by = unsafe { vdupq_n_s32(by) };
        self.plus(Self(by, by))
    }

    #[inline(always)]
    fn right(self, shift: u32) -> Short {
        // SAFETY: NEON is part of the target. A shift to the left by less than 0 is one to the right.
        unsafe {
            let shift = vdupq_n_s32(-(shift as i32));
            Short(vcombine_s16(
                vqmovn_s32(vshlq_s32(self.0, shift)),
                vqmovn_s32(vshlq_s32(self.1, shift)),
            ))
        }
    }
}

/// Finds which of four values with the statistics `cdf` is at `value` of the range.
#[inline(always)]
pub(crate) fn four(cdf: &mut [u16; 5], range: u32, value: u32, adapts: bool) -> Found {
    const LAST: [u16; 4] = [12, 8, 4, 0];
    let mut bounds = [0; 5];
    bounds[0] = range as u16;
    let seen = cdf[4];
    // SAFETY: NEON is part of the target. The first four of `cdf` are read and written, and the four
    // of `bounds` from the second one on.
    let symbol = unsafe {
        let chances = vld1_u16(cdf.as_ptr());
        // where the part of each value starts, 0 for the last one
        let above = vshr_n_u16::<6>(vsub_u16(vdup_n_u16(1 << 15), chances));
        let starts = vshrn_n_u32::<1>(vmull_n_u16(above, (range >> 8) as u16));
        let starts = vadd_u16(starts, vld1_u16(LAST.as_ptr()));
        vst1_u16(bounds.as_mut_ptr().add(1), starts);
        // the values that start at `value` or before it: from the right one on
        let before = vcle_u16(starts, vdup_n_u16(value as u16));
        if adapts {
            let speed = 5 + i16::from(seen > 15) + i16::from(seen > 31);
            let top = vdup_n_u16(0x8001 - (1 << speed));
            let far = vreinterpret_s16_u16(vsub_u16(chances, vand_u16(before, top)));
            let step = vreinterpret_u16_s16(vshl_s16(far, vdup_n_s16(-speed)));
            vst1_u16(cdf.as_mut_ptr(), vsub_u16(chances, step));
        }
        vget_lane_u64::<0>(vreinterpret_u64_u16(before)).trailing_zeros() as usize / 16
    };
    if adapts {
        cdf[4] = seen + u16::from(seen < 32);
    }
    let symbol = symbol & 3;
    Found {
        symbol,
        low: bounds[symbol + 1].into(),
        high: bounds[symbol].into(),
    }
}
