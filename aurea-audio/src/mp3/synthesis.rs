//! From 32 bands to sound.

use alloc::boxed::Box;
use core::array::from_fn;
use core::f64::consts::PI;

use aurea_math::double::cos;

use super::hybrid::BANDS;
use super::tables::WINDOW;

/// What a channel keeps of the last samples: 16 transforms, the last at `head`.
#[derive(Clone)]
pub(super) struct History {
    parts: Box<[[f32; 2 * BANDS]; 16]>,
    head: usize,
}

impl History {
    pub(super) fn new() -> Self {
        Self {
            parts: Box::new([[0.0; 2 * BANDS]; 16]),
            head: 0,
        }
    }
}

pub(super) struct Synthesis {
    window: Box<[[f32; BANDS]; 16]>,
    /// For each band, what it adds to the even and to the odd outputs.
    even: [[f32; 16]; 16],
    odd: [[f32; 16]; 16],
}

impl Synthesis {
    pub(super) fn new() -> Self {
        let mut window = Box::new([[0.0; BANDS]; 16]);
        let all = window.as_flattened_mut();
        for (at, value) in WINDOW.iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let value = *value as f32 / 65536.0;
            all[at] = value;
            if at > 0 {
                // the other half is mirrored, and most of it negated
                all[512 - at] = if at % 64 == 0 { value } else { -value };
            }
        }
        #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
        let wave = |out: usize, band: usize| cos(PI * (out * (2 * band + 1)) as f64 / 64.0) as f32;
        Self {
            window,
            even: from_fn(|band| from_fn(|out| wave(2 * out, band))),
            odd: from_fn(|band| from_fn(|out| wave(2 * out + 1, band))),
        }
    }

    /// Makes 32 samples of the next one of each band.
    pub(super) fn run(&self, bands: &[f32; BANDS], history: &mut History) -> [f32; BANDS] {
        history.head = (history.head + 15) % 16;
        self.transform(bands, &mut history.parts[history.head]);
        let mut out = [0.0; BANDS];
        for (at, window) in self.window.iter().enumerate() {
            // the first half of one, then the second half of the next
            let part = &history.parts[(history.head + at) % 16];
            let part = &part[at % 2 * BANDS..][..BANDS];
            for ((out, x), level) in out.iter_mut().zip(part).zip(window) {
                *out += x * level;
            }
        }
        out
    }

    /// `sum over band of x[band] * cos((16 + n) * (2 * band + 1) * pi / 64)` for `n` up to 64.
    fn transform(&self, bands: &[f32; BANDS], out: &mut [f32; 2 * BANDS]) {
        let (mut even, mut odd) = ([0.0; 16], [0.0; 16]);
        for band in 0..16 {
            let (near, far) = (bands[band], bands[BANDS - 1 - band]);
            for at in 0..16 {
                even[at] += (near + far) * self.even[band][at];
                odd[at] += (near - far) * self.odd[band][at];
            }
        }
        let waves: [f32; BANDS] = from_fn(|at| {
            if at % 2 == 0 {
                even[at / 2]
            } else {
                odd[at / 2]
            }
        });
        for (at, out) in out.iter_mut().enumerate() {
            *out = match at + 16 {
                n @ ..32 => waves[n],
                32 => 0.0,
                n @ 33..=64 => -waves[64 - n],
                n => -waves[n - 64],
            };
        }
    }
}
