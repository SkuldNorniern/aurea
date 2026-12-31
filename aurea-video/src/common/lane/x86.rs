//! With SSE2, which every `x86_64` processor has.

use core::arch::x86_64::*;

use super::{Found, Lane, Samples, Total};

#[derive(Clone, Copy)]
pub(crate) struct Short(__m128i);

impl From<__m128i> for Short {
    #[inline(always)]
    fn from(values: __m128i) -> Self {
        Self(values)
    }
}

impl From<Short> for __m128i {
    #[inline(always)]
    fn from(values: Short) -> Self {
        values.0
    }
}

/// Two factors for each pair of values.
#[inline(always)]
fn factors(by: i32, other: i32) -> __m128i {
    // SAFETY: SSE2 is there, or this module is not.
    unsafe { _mm_set1_epi32(by & 0xFFFF | other << 16) }
}

/// Sums without the lowest `N` bits, rounded and put together.
#[inline(always)]
fn joined<const N: i32>(low: __m128i, high: __m128i) -> Short {
    // SAFETY: SSE2 is there, or this module is not.
    unsafe {
        let half = _mm_set1_epi32(1 << (N - 1));
        let low = _mm_srai_epi32::<N>(_mm_add_epi32(low, half));
        let high = _mm_srai_epi32::<N>(_mm_add_epi32(high, half));
        Short(_mm_packs_epi32(low, high))
    }
}

/// The sums of both times their factors, the first four and the last.
#[inline(always)]
fn products(a: Short, b: Short, factors: __m128i) -> (__m128i, __m128i) {
    // SAFETY: SSE2 is there, or this module is not.
    unsafe {
        (
            _mm_madd_epi16(_mm_unpacklo_epi16(a.0, b.0), factors),
            _mm_madd_epi16(_mm_unpackhi_epi16(a.0, b.0), factors),
        )
    }
}

#[inline(always)]
fn products_4([a, b, c, d]: [Short; 4], by: [i32; 4]) -> (__m128i, __m128i) {
    let first = products(a, b, factors(by[0], by[1]));
    let second = products(c, d, factors(by[2], by[3]));
    // SAFETY: SSE2 is there, or this module is not.
    unsafe {
        (
            _mm_add_epi32(first.0, second.0),
            _mm_add_epi32(first.1, second.1),
        )
    }
}

impl Lane for Short {
    #[inline(always)]
    fn zero() -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_setzero_si128() })
    }

    #[inline(always)]
    fn new(values: [i32; 8]) -> Self {
        // SAFETY: both halves are 16 bytes to read, at any address.
        unsafe {
            let low = _mm_loadu_si128(values[..4].as_ptr().cast());
            let high = _mm_loadu_si128(values[4..].as_ptr().cast());
            Self(_mm_packs_epi32(low, high))
        }
    }

    #[inline(always)]
    fn sum(self, other: Self, _: i32) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_adds_epi16(self.0, other.0) })
    }

    #[inline(always)]
    fn difference(self, other: Self, _: i32) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_subs_epi16(self.0, other.0) })
    }

    #[inline(always)]
    fn mix<const N: i32>(self, by: i32, other: Self, other_by: i32) -> Self {
        let (low, high) = products(self, other, factors(by, other_by));
        joined::<N>(low, high)
    }

    #[inline(always)]
    fn mix_4<const N: i32>(lanes: [Self; 4], by: [i32; 4]) -> Self {
        let (low, high) = products_4(lanes, by);
        joined::<N>(low, high)
    }

    #[inline(always)]
    fn round(self, shift: u32, _: i32) -> Self {
        let Some(less) = shift.checked_sub(1) else {
            return self;
        };
        // half added before could overflow
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            let double = _mm_sra_epi16(self.0, _mm_cvtsi32_si128(less.cast_signed()));
            let odd = _mm_and_si128(double, _mm_set1_epi16(1));
            Self(_mm_add_epi16(_mm_srai_epi16::<1>(double), odd))
        }
    }

    #[inline(always)]
    fn add_to<const N: i32>(self, samples: &mut [u16; 8], most: u16) {
        let by = self.round(N as u32, 0);
        // SAFETY: `samples` are 16 bytes to read and write, at any address.
        unsafe {
            let sum = _mm_adds_epi16(_mm_loadu_si128(samples.as_ptr().cast()), by.0);
            let sum = _mm_max_epi16(sum, _mm_setzero_si128());
            let sum = _mm_min_epi16(sum, _mm_set1_epi16(most.cast_signed()));
            _mm_storeu_si128(samples.as_mut_ptr().cast(), sum);
        }
    }

    #[inline(always)]
    fn turned(mut lanes: [Self; 8]) -> [Self; 8] {
        // SAFETY: SSE2 is there, or this module is not.
        let mixed = |a: Self, b: Self| unsafe {
            [
                Self(_mm_unpacklo_epi16(a.0, b.0)),
                Self(_mm_unpackhi_epi16(a.0, b.0)),
            ]
        };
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
        // SAFETY: `samples` are 16 bytes to read, at any address.
        Self(unsafe { _mm_loadu_si128(samples.as_ptr().cast()) })
    }

    #[inline(always)]
    fn store(self, samples: &mut [u16; 8]) {
        // SAFETY: `samples` are 16 bytes to write, at any address.
        unsafe { _mm_storeu_si128(samples.as_mut_ptr().cast(), self.0) }
    }

    #[inline(always)]
    fn all(value: i16) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_set1_epi16(value) })
    }

    #[inline(always)]
    fn plus(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_add_epi16(self.0, other.0) })
    }

    #[inline(always)]
    fn minus(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_sub_epi16(self.0, other.0) })
    }

    #[inline(always)]
    fn apart(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe {
            _mm_max_epi16(
                _mm_sub_epi16(self.0, other.0),
                _mm_sub_epi16(other.0, self.0),
            )
        })
    }

    #[inline(always)]
    fn above(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_cmpgt_epi16(self.0, other.0) })
    }

    #[inline(always)]
    fn or(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_or_si128(self.0, other.0) })
    }

    #[inline(always)]
    fn every(self) -> bool {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe { _mm_movemask_epi8(self.0) == 0xFFFF }
    }

    #[inline(always)]
    fn pick(self, yes: Self, no: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_or_si128(_mm_and_si128(self.0, yes.0), _mm_andnot_si128(self.0, no.0)) })
    }

    #[inline(always)]
    fn right<const N: i32>(self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_srai_epi16::<N>(self.0) })
    }

    #[inline(always)]
    fn part<const N: i32>(self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_srli_epi16::<N>(self.0) })
    }

    #[inline(always)]
    fn within(self, least: Self, most: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_min_epi16(_mm_max_epi16(self.0, least.0), most.0) })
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
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            let half = _mm_set1_epi32(1 << (shift - 1));
            let shift = _mm_cvtsi32_si128(shift as i32);
            let low = _mm_add_epi32(_mm_add_epi32(first.0, second.0), half);
            let high = _mm_add_epi32(_mm_add_epi32(first.1, second.1), half);
            Self(_mm_packs_epi32(
                _mm_sra_epi32(low, shift),
                _mm_sra_epi32(high, shift),
            ))
        }
    }

    #[inline(always)]
    fn weigh_bytes([a, b, c, d, e, f, g, h]: [Self; 8], by: [i16; 8]) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            let times = |lane: Self, by: i16| _mm_mullo_epi16(lane.0, _mm_set1_epi16(by));
            let ab = _mm_add_epi16(times(a, by[0]), times(b, by[1]));
            let gh = _mm_add_epi16(times(g, by[6]), times(h, by[7]));
            let cf = _mm_add_epi16(times(c, by[2]), times(f, by[5]));
            let around = _mm_add_epi16(_mm_add_epi16(ab, gh), cf);
            // beyond the end only where the whole sum is
            let sum = _mm_adds_epi16(_mm_adds_epi16(around, times(d, by[3])), times(e, by[4]));
            let sum = _mm_srai_epi16::<7>(_mm_adds_epi16(sum, _mm_set1_epi16(64)));
            Self(_mm_max_epi16(sum, _mm_setzero_si128()))
        }
    }

    #[inline(always)]
    fn load_bytes(samples: &[u8; 8]) -> Self {
        // SAFETY: `samples` are 8 bytes to read, at any address.
        Self(unsafe {
            _mm_unpacklo_epi8(
                _mm_loadl_epi64(samples.as_ptr().cast()),
                _mm_setzero_si128(),
            )
        })
    }

    #[inline(always)]
    fn store_bytes(self, samples: &mut [u8; 8]) {
        // SAFETY: `samples` are 8 bytes to write, at any address.
        unsafe {
            _mm_storel_epi64(
                samples.as_mut_ptr().cast(),
                _mm_packus_epi16(self.0, self.0),
            )
        }
    }

    #[inline(always)]
    fn blend([a, b]: [Self; 2], [by_a, by_b]: [Self; 2], more: i32, shift: u32) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            let more = _mm_set1_epi32(more + ((1 << shift) >> 1));
            let shift = _mm_cvtsi32_si128(shift as i32);
            let low = _mm_madd_epi16(
                _mm_unpacklo_epi16(a.0, b.0),
                _mm_unpacklo_epi16(by_a.0, by_b.0),
            );
            let high = _mm_madd_epi16(
                _mm_unpackhi_epi16(a.0, b.0),
                _mm_unpackhi_epi16(by_a.0, by_b.0),
            );
            Self(_mm_packs_epi32(
                _mm_sra_epi32(_mm_add_epi32(low, more), shift),
                _mm_sra_epi32(_mm_add_epi32(high, more), shift),
            ))
        }
    }

    #[inline(always)]
    fn times(self, by: i16) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_mullo_epi16(self.0, _mm_set1_epi16(by)) })
    }

    #[inline(always)]
    fn times_high(self, by: i16) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_mulhi_epi16(self.0, _mm_set1_epi16(by)) })
    }

    #[inline(always)]
    fn turned_fours([a, b, c, d]: [Self; 4]) -> [Self; 4] {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            let (low, high) = (
                [_mm_unpacklo_epi16(a.0, b.0), _mm_unpacklo_epi16(c.0, d.0)],
                [_mm_unpackhi_epi16(a.0, b.0), _mm_unpackhi_epi16(c.0, d.0)],
            );
            let (first, second) = (
                _mm_unpacklo_epi32(low[0], low[1]),
                _mm_unpacklo_epi32(high[0], high[1]),
            );
            let (third, fourth) = (
                _mm_unpackhi_epi32(low[0], low[1]),
                _mm_unpackhi_epi32(high[0], high[1]),
            );
            [
                Self(_mm_unpacklo_epi64(first, second)),
                Self(_mm_unpackhi_epi64(first, second)),
                Self(_mm_unpacklo_epi64(third, fourth)),
                Self(_mm_unpackhi_epi64(third, fourth)),
            ]
        }
    }

    #[inline(always)]
    fn least(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_min_epi16(self.0, other.0) })
    }

    #[inline(always)]
    fn most(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe { _mm_max_epi16(self.0, other.0) })
    }

    #[inline(always)]
    fn pull(self, from: Self, strength: i16, shift: u32) -> Self {
        let size = self.apart(from);
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            let sign = _mm_srai_epi16::<15>(_mm_sub_epi16(self.0, from.0));
            let less = _mm_srl_epi16(size.0, _mm_cvtsi32_si128(shift as i32));
            let by = _mm_min_epi16(_mm_subs_epu16(_mm_set1_epi16(strength), less), size.0);
            Self(_mm_sub_epi16(_mm_xor_si128(by, sign), sign))
        }
    }

    #[inline(always)]
    fn load_halves(low: &[u16; 4], high: &[u16; 4]) -> Self {
        // SAFETY: each is 8 bytes to read, at any address.
        Self(unsafe {
            _mm_unpacklo_epi64(
                _mm_loadl_epi64(low.as_ptr().cast()),
                _mm_loadl_epi64(high.as_ptr().cast()),
            )
        })
    }

    #[inline(always)]
    fn store_halves(self, low: &mut [u16; 4], high: &mut [u16; 4]) {
        // SAFETY: each is 8 bytes to write, at any address.
        unsafe {
            _mm_storel_epi64(low.as_mut_ptr().cast(), self.0);
            _mm_storel_epi64(high.as_mut_ptr().cast(), _mm_srli_si128::<8>(self.0));
        }
    }

    #[inline(always)]
    fn moved(self, by: usize) -> [Self; 2] {
        // SAFETY: SSE2 is there, or this module is not.
        let (first, second) = unsafe {
            match by {
                1 => (_mm_slli_si128::<2>(self.0), _mm_srli_si128::<14>(self.0)),
                2 => (_mm_slli_si128::<4>(self.0), _mm_srli_si128::<12>(self.0)),
                3 => (_mm_slli_si128::<6>(self.0), _mm_srli_si128::<10>(self.0)),
                4 => (_mm_slli_si128::<8>(self.0), _mm_srli_si128::<8>(self.0)),
                5 => (_mm_slli_si128::<10>(self.0), _mm_srli_si128::<6>(self.0)),
                6 => (_mm_slli_si128::<12>(self.0), _mm_srli_si128::<4>(self.0)),
                7 => (_mm_slli_si128::<14>(self.0), _mm_srli_si128::<2>(self.0)),
                _ => (self.0, _mm_setzero_si128()),
            }
        };
        [Self(first), Self(second)]
    }

    #[inline(always)]
    fn reversed(self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe {
            let halves = _mm_shufflelo_epi16::<0b00_01_10_11>(self.0);
            let halves = _mm_shufflehi_epi16::<0b00_01_10_11>(halves);
            _mm_shuffle_epi32::<0b01_00_11_10>(halves)
        })
    }

    #[inline(always)]
    fn paired(self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        Self(unsafe {
            let sums = _mm_madd_epi16(self.0, _mm_set1_epi16(1));
            _mm_packs_epi32(sums, _mm_setzero_si128())
        })
    }

    #[inline(always)]
    fn rgba([red, green, blue]: [Self; 3], pixels: &mut [[u8; 4]; 8]) {
        let (low, high) = pixels.split_at_mut(4);
        // SAFETY: both halves are 16 bytes to write, at any address.
        unsafe {
            let first = _mm_or_si128(red.0, _mm_slli_epi16::<8>(green.0));
            let second = _mm_or_si128(blue.0, _mm_set1_epi16(-256));
            let pixels = _mm_unpacklo_epi16(first, second);
            _mm_storeu_si128(low.as_mut_ptr().cast(), pixels);
            let pixels = _mm_unpackhi_epi16(first, second);
            _mm_storeu_si128(high.as_mut_ptr().cast(), pixels);
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Sums(__m128i, __m128i);

impl Total for Sums {
    type Lane = Short;

    #[inline(always)]
    fn of([a, b]: [Short; 2], by: [i16; 2]) -> Self {
        let (low, high) = products(a, b, factors(by[0].into(), by[1].into()));
        Self(low, high)
    }

    #[inline(always)]
    fn plus(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            Self(
                _mm_add_epi32(self.0, other.0),
                _mm_add_epi32(self.1, other.1),
            )
        }
    }

    #[inline(always)]
    fn minus(self, other: Self) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            Self(
                _mm_sub_epi32(self.0, other.0),
                _mm_sub_epi32(self.1, other.1),
            )
        }
    }

    #[inline(always)]
    fn more(self, by: i32) -> Self {
        // SAFETY: SSE2 is there, or this module is not.
        let by = unsafe { _mm_set1_epi32(by) };
        self.plus(Self(by, by))
    }

    #[inline(always)]
    fn right(self, shift: u32) -> Short {
        // SAFETY: SSE2 is there, or this module is not.
        unsafe {
            let shift = _mm_cvtsi32_si128(shift as i32);
            Short(_mm_packs_epi32(
                _mm_sra_epi32(self.0, shift),
                _mm_sra_epi32(self.1, shift),
            ))
        }
    }
}

/// Finds which of four values with the statistics `cdf` is at `value` of the range.
#[inline(always)]
pub(crate) fn four(cdf: &mut [u16; 5], range: u32, value: u32, adapts: bool) -> Found {
    let mut lows = 0_u64;
    let seen = cdf[4];
    // SAFETY: SSE2 is there, or this module is not. The first four of `cdf` are 8 bytes, as `lows`.
    let found = unsafe {
        let chances = _mm_loadl_epi64(cdf.as_ptr().cast());
        // where the part of each value starts, 0 for the last one
        let above = _mm_sub_epi16(_mm_set1_epi16(i16::MIN), chances);
        let above = _mm_and_si128(_mm_add_epi16(above, above), _mm_set1_epi16(-128));
        let scale = _mm_set1_epi16((range & 0xFF00) as i16);
        let starts = _mm_mulhi_epu16(above, scale);
        let starts = _mm_add_epi16(starts, _mm_setr_epi16(12, 8, 4, 0, 0, 0, 0, 0));
        _mm_storel_epi64((&raw mut lows).cast(), starts);
        // the values that start at `value` or before it: from the right one on
        let before = _mm_subs_epu16(starts, _mm_set1_epi16(value as i16));
        let before = _mm_cmpeq_epi16(before, _mm_setzero_si128());
        if adapts {
            let speed = 5 + i32::from(seen > 15) + i32::from(seen > 31);
            let top = _mm_set1_epi16((0x8001 - (1 << speed)) as i16);
            let far = _mm_sub_epi16(chances, _mm_and_si128(before, top));
            let step = _mm_sra_epi16(far, _mm_cvtsi32_si128(speed));
            _mm_storel_epi64(cdf.as_mut_ptr().cast(), _mm_sub_epi16(chances, step));
        }
        _mm_movemask_epi8(before).trailing_zeros()
    };
    if adapts {
        cdf[4] = seen + u16::from(seen < 32);
    }
    // two bytes for each value
    let symbol = (found / 2) & 3;
    let highs = lows << 16 | u64::from(range);
    Found {
        symbol: symbol as usize,
        low: (lows >> (16 * symbol)) as u32 & 0xFFFF,
        high: (highs >> (16 * symbol)) as u32 & 0xFFFF,
    }
}
