//! The remainder of a division, exact, from the bits: what `%` gives on floats, without the
//! platform's `fmod`.

/// `x - n * y` for the `n` that is `x / y` cut toward zero. The result is exact, keeps `x`'s sign
/// and is smaller than `y`. NaN when `y` is zero, `x` is infinite, or either is NaN.
macro_rules! remainder {
    ($name:ident, $f:ty, $u:ty, $frac:expr) => {
        pub(crate) fn $name(x: $f, y: $f) -> $f {
            const FRAC: u32 = $frac;
            const BITS: u32 = <$u>::BITS;
            const SIGN: $u = 1 << (BITS - 1);
            const ONE: $u = 1 << FRAC;
            let (ux, uy) = (x.to_bits(), y.to_bits());
            let (ax, ay) = (ux & !SIGN, uy & !SIGN);
            let inf = <$f>::INFINITY.to_bits();
            if ay == 0 || ax >= inf || ay > inf {
                return <$f>::NAN;
            }
            if ax < ay {
                return x;
            }
            if ax == ay {
                return <$f>::from_bits(ux & SIGN);
            }
            // significands with their leading bit at FRAC, and their exponents
            let split = |a: $u| -> ($u, i32) {
                let e = (a >> FRAC) as i32;
                if e == 0 {
                    let shift = a.leading_zeros() - (BITS - 1 - FRAC);
                    (a << shift, 1 - shift as i32)
                } else {
                    ((a & (ONE - 1)) | ONE, e)
                }
            };
            let ((mut mx, mut ex), (my, ey)) = (split(ax), split(ay));
            // long division, one bit a step, keeping only what is left over
            while ex > ey {
                if mx >= my {
                    mx -= my;
                }
                mx <<= 1;
                ex -= 1;
            }
            if mx >= my {
                mx -= my;
            }
            if mx == 0 {
                return <$f>::from_bits(ux & SIGN);
            }
            let shift = mx.leading_zeros() - (BITS - 1 - FRAC);
            mx <<= shift;
            ex -= shift as i32;
            let bits = if ex > 0 {
                (<$u>::from(ex.unsigned_abs()) << FRAC) | (mx & (ONE - 1))
            } else {
                // below the smallest normal: exact, as the remainder is smaller than `y`
                mx >> (1 - ex)
            };
            <$f>::from_bits(bits | (ux & SIGN))
        }
    };
}

remainder!(rem32, f32, u32, 23);
remainder!(rem64, f64, u64, 52);
