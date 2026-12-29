//! Eight samples or coefficients that go through the same steps together.

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[allow(unsafe_code)]
mod aarch64;
#[cfg(any(
    test,
    not(any(
        all(target_arch = "x86_64", target_feature = "sse2"),
        all(target_arch = "aarch64", target_feature = "neon")
    ))
))]
mod plain;
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
#[allow(unsafe_code)]
mod x86;

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
pub(super) use aarch64::Lane;
#[cfg(not(any(
    all(target_arch = "x86_64", target_feature = "sse2"),
    all(target_arch = "aarch64", target_feature = "neon")
)))]
pub(super) use plain::Lane;
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
pub(super) use x86::Lane;

#[cfg(test)]
mod tests {
    use super::{Lane, plain};
    use core::array;

    /// What the steps give, in a module of their own for each kind of lane.
    macro_rules! steps {
        ($lane:ty, $values:expr) => {{
            let lanes: [$lane; 8] = $values.map(|values| <$lane>::load(&values));
            let [a, b, c, ..] = lanes;
            let mut values = [[0; 8]; 19];
            let turned = <$lane>::turned(lanes);
            let done = [
                a.sum(b),
                a.difference(b),
                a.plus(b),
                a.minus(b),
                a.part(23170),
                a.part(-6393),
                a.times_4(),
                a.sixteenth(),
                <$lane>::all(100),
            ];
            let done = done.into_iter().chain(turned).chain(<$lane>::pairs(a, b));
            for (out, lane) in values.iter_mut().zip(done) {
                lane.store(out);
            }
            let mut bytes = [0; 8];
            a.bytes(&mut bytes);
            let mut pixels = [[0; 4]; 8];
            <$lane>::rgba([a, b, c], &mut pixels);
            (values, bytes, pixels)
        }};
    }

    #[test]
    fn all_lanes_do_the_same() {
        let mut state = 7_u32;
        for shift in (0..12).cycle().take(2000) {
            let values: [[i16; 8]; 8] = array::from_fn(|_| {
                array::from_fn(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (state.cast_signed() >> 16 >> shift) as i16
                })
            });
            assert_eq!(steps!(Lane, values), steps!(plain::Lane, values));
        }
    }
}
