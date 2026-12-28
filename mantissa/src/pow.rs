//! `x` to the power `y`, as `2^(y log2 x)`.
//!
//! The `f32` one looks up 32 cells for the logarithm and 32 for the power: the two follow each
//! other and cannot vectorize, so the shortest chain wins. The `f64` one carries the logarithm in
//! two parts, as any error in it is multiplied by `y ln x`.

use super::exp::{
    LN2_HI, LN2_LO, LOG64, MAGIC, MANTISSA_BITS, exp64_sum, is_positive_finite, limit, normalize,
    split, split_from,
};
use super::{narrow, poly};

/// The upper 26 bits of a significand: a product of two such values is exact.
const HIGH_HALF: u64 = !((1 << 27) - 1);
/// Cells in each table.
const CELLS: usize = 32;
/// The table index is the top 5 bits of the significand.
const CELL_SHIFT: u32 = MANTISSA_BITS - 5;
/// Bits where the first logarithm cell starts, near 0.7. It puts 1 inside a cell of its own.
const LOG_START: u64 = 0x3fe6_7000_0000_0000;
/// `(c, -log2 c)` for each cell, `c` near the inverse of its middle and cut to 28 bits.
#[rustfmt::skip]
const LOG_CELLS: [(f64, f64); CELLS] = [
    (1.4104683175683022, -0.49617425996783365),
    (1.3800539076328278, -0.4647246226234136),
    (1.350923478603363, -0.4339459572942095),
    (1.3229974135756493, -0.40381024118935477),
    (1.2962025254964828, -0.37429115009149855),
    (1.2704714611172676, -0.3453639681759784),
    (1.2457420900464058, -0.3170054135261183),
    (1.2219570353627205, -0.28919356014941344),
    (1.1990632265806198, -0.2619077340393289),
    (1.177011489868164, -0.2351284038894515),
    (1.1557562053203583, -0.20883710850582507),
    (1.1352549865841866, -0.18301637378446844),
    (1.11546840518713, -0.15764965089682456),
    (1.0963597372174263, -0.13272125262753684),
    (1.0778947323560715, -0.10821629077741268),
    (1.060041405260563, -0.0841206176162449),
    (1.0427698567509651, -0.06042078474057802),
    (1.026052102446556, -0.0371039921854503),
    (1.0098619312047958, -0.014158060519370335),
    (1.0, 0.0),
    (0.9588014967739582, 0.06069593372396961),
    (0.930909089744091, 0.10328781021750388),
    (0.9045936390757561, 0.1446582436296534),
    (0.8797250837087631, 0.18487534651924772),
    (0.8561872877180576, 0.22400167967753276),
    (0.8338762186467648, 0.2620948503037637),
    (0.8126984126865864, 0.29920801840827277),
    (0.7925696559250355, 0.3353903610970876),
    (0.773413896560669, 0.3706874081508322),
    (0.755162239074707, 0.40514146851080174),
    (0.7377521581947803, 0.43879185881347177),
    (0.7211267575621605, 0.47167522039632154),
];
/// The bits of `2^(i/32)`, less the `i << CELL_SHIFT` that adding the step count brings in.
const EXP_CELLS: [u64; CELLS] = [
    0x3ff0_0000_0000_0000,
    0x3fef_d9b0_d315_8574,
    0x3fef_b558_6cf9_890f,
    0x3fef_9301_d012_5b51,
    0x3fef_72b8_3c7d_517b,
    0x3fef_5487_3168_b9aa,
    0x3fef_387a_6e75_6238,
    0x3fef_1e9d_f51f_dee1,
    0x3fef_06fe_0a31_b715,
    0x3fee_f1a7_373a_a9cb,
    0x3fee_dea6_4c12_3422,
    0x3fee_ce08_6061_892d,
    0x3fee_bfda_d536_2a27,
    0x3fee_b42b_569d_4f82,
    0x3fee_ab07_dd48_5429,
    0x3fee_a47e_b03a_5585,
    0x3fee_a09e_667f_3bcd,
    0x3fee_9f75_e8ec_5f74,
    0x3fee_a114_73eb_0187,
    0x3fee_a589_994c_ce13,
    0x3fee_ace5_422a_a0db,
    0x3fee_b737_b0cd_c5e5,
    0x3fee_c491_82a3_f090,
    0x3fee_d503_b23e_255d,
    0x3fee_e89f_995a_d3ad,
    0x3fee_ff76_f2fb_5e47,
    0x3fef_199b_dd85_529c,
    0x3fef_3720_dcef_9069,
    0x3fef_5818_dcfb_a487,
    0x3fef_7c97_337b_9b5f,
    0x3fef_a4af_a2a4_90da,
    0x3fef_d076_5b6e_4540,
];
/// `Q` in `log2(1 + r) = r Q(r)` over a cell, relative error 2^-48.
const LOG_TABLE_FIT: [f64; 7] = [
    1.4426950408889678,
    -0.7213475204436364,
    0.48089834668529474,
    -0.3606737724499571,
    0.2885417887786973,
    -0.24044896728211354,
    0.1985995250334445,
];
/// `Q` in `2^f = 1 + f Q(f)` on [-1/64, 1/64], relative error of `2^f - 1` 2^-46.1.
#[allow(clippy::approx_constant)] // fitted, not ln 2
const EXP_TABLE_FIT: [f64; 5] = [
    0.6931471805599453,
    0.2402265069562316,
    0.055504108665673894,
    0.009618176115489105,
    0.0013333558146485318,
];

/// `log2 x` of a widened positive finite `f32`. The significand times a table entry is exact and
/// within 1/36 of 1, so a short polynomial does the rest.
#[allow(clippy::cast_possible_truncation)] // the low 5 bits are kept
#[inline]
fn log2_table(x: f64) -> f64 {
    let cell = (x.to_bits().wrapping_sub(LOG_START) >> CELL_SHIFT) as usize & (CELLS - 1);
    let (inverse, log) = LOG_CELLS[cell];
    let (k, m) = split_from(x, LOG_START);
    let r = m * inverse - 1.0;
    (k + log) + r * poly(r, &LOG_TABLE_FIT)
}

/// `2^x` for an `f32` result.
#[allow(clippy::cast_possible_truncation)] // the low 5 bits are kept
#[inline]
fn exp2_table(x: f64) -> f32 {
    /// Adding it rounds to a multiple of 1/32.
    const STEP_MAGIC: f64 = MAGIC / 32.0;
    let x = limit(x, -151.0, 128.0);
    let shifted = x + STEP_MAGIC;
    let f = x - (shifted - STEP_MAGIC);
    let steps = shifted.to_bits();
    let base = EXP_CELLS[steps as usize & (CELLS - 1)].wrapping_add(steps << CELL_SHIFT);
    let base = f64::from_bits(base);
    narrow(base + base * (f * poly(f, &EXP_TABLE_FIT)))
}

/// `x^y` for a positive finite `x`, for an `f32` result.
#[inline]
fn pow_short(x: f64, y: f64) -> f32 {
    exp2_table(y * log2_table(x))
}

/// `x` cut to 26 significant bits.
#[inline]
fn high(x: f64) -> f64 {
    f64::from_bits(x.to_bits() & HIGH_HALF)
}

/// `ln x` of a normal positive `x` as a sum `(head, tail)`, good to about 2^-62. `head` has 26
/// significant bits.
#[inline]
fn ln_pair(x: f64, extra: f64) -> (f64, f64) {
    let (k, f) = split(x);
    let k = k + extra;
    // s = f / (2 + f) in two parts: the head times either half of the divisor is exact
    let divisor = 2.0 + f;
    let inverse = 1.0 / divisor;
    let s = f * inverse;
    let s_head = high(s);
    let d_head = high(divisor);
    let d_tail = f - (d_head - 2.0);
    let s_tail = ((f - s_head * d_head) - s_head * d_tail) * inverse;
    let z = s * s;
    let rest = 2.0 * (s_tail + s * z * poly(z, &LOG64));
    let (big, small) = (k * LN2_HI, 2.0 * s_head);
    // |big| is 0 or above |small|
    let sum = big + small;
    let tail = if k == 0.0 { 0.0 } else { small - (sum - big) } + (rest + k * LN2_LO);
    let head = high(sum + tail);
    (head, (sum - head) + tail)
}

/// `x^y` for positive finite `x` and finite `y`.
#[inline]
fn pow_positive(x: f64, y: f64) -> f64 {
    /// Past this `e^t` is `inf` or 0.
    const LIMIT: f64 = 750.0;
    let (x, extra) = normalize(x);
    let (head, tail) = ln_pair(x, extra);
    let rough = y * head;
    if rough > LIMIT {
        return f64::INFINITY;
    }
    if rough < -LIMIT {
        return 0.0;
    }
    let y_head = high(y);
    exp64_sum(y_head * head, (y - y_head) * head + y * tail)
}

/// `x^y` where `x` is zero, negative or infinite, or either is infinite or `NaN`. `magnitude` is
/// `x^y` for a positive finite `x` and finite `y`.
#[allow(clippy::cast_possible_truncation)]
fn pow_edge(x: f64, y: f64, magnitude: fn(f64, f64) -> f64) -> f64 {
    if y == 0.0 || x == 1.0 {
        return 1.0;
    }
    if x.is_nan() || y.is_nan() {
        return f64::NAN;
    }
    let y_is_int = super::round::double::trunc(y) == y;
    if x < 0.0 && x.is_finite() && !y_is_int {
        return f64::NAN;
    }
    let odd = y_is_int && y.abs() < 9_007_199_254_740_992.0 && (y as i64) & 1 == 1;
    let ax = x.abs();
    let value = if ax == 1.0 {
        1.0
    } else if ax == 0.0 || ax.is_infinite() || y.is_infinite() {
        if (ax > 1.0) == (y > 0.0) {
            f64::INFINITY
        } else {
            0.0
        }
    } else {
        magnitude(ax, y)
    };
    if x.is_sign_negative() && odd {
        -value
    } else {
        value
    }
}

#[inline]
fn powf64(x: f64, y: f64) -> f64 {
    if is_positive_finite(x) && y.is_finite() {
        pow_positive(x, y)
    } else {
        pow_edge(x, y, pow_positive)
    }
}

/// `x` raised to `y`. NaN for a negative `x` with a non-integer `y`. Within 2 ulp of `f32::powf`
/// on finite operands (tested against `std`).
///
/// ```
/// assert_eq!(mantissa::powf(-2.0, 3.0), -8.0);
/// assert!((mantissa::powf(2.0, 0.5) - 2f32.sqrt()).abs() < 1e-6);
/// assert!(mantissa::powf(-8.0, 0.5).is_nan());
/// ```
#[inline]
pub fn powf(x: f32, y: f32) -> f32 {
    let (x, y) = (f64::from(x), f64::from(y));
    if is_positive_finite(x) && y.is_finite() {
        pow_short(x, y)
    } else {
        narrow(pow_edge(x, y, |x, y| f64::from(pow_short(x, y))))
    }
}

/// `f64` version of the function in this file.
pub mod double {
    use super::powf64;

    /// `x` raised to `y`. Within 2 ulp of `f64::powf` (tested against `std`).
    #[inline]
    pub fn powf(x: f64, y: f64) -> f64 {
        powf64(x, y)
    }
}
