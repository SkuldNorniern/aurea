//! Two channels that were coded as one, or as a sum and a difference.

use core::array::from_fn;
use core::f32::consts::{FRAC_1_SQRT_2, PI};

use aurea_math::{exp2, tan};

use super::HALF;
use super::bands::{Bands, Scales};
use super::header::Header;

/// Makes left and right of the two. `coarse` tells how fine the directions of the later versions
/// are, and `ends` how many amplitudes each has.
pub(super) fn split(
    header: &Header,
    bands: &Bands,
    scales: &Scales,
    coarse: bool,
    channels: &mut [[f32; HALF]; 2],
    ends: &mut [usize; 2],
) {
    if !header.is_joined && !header.has_places {
        return;
    }
    let [left, right] = channels;
    let starts = if header.has_places {
        starts(bands, right)
    } else {
        [bands.count; 3]
    };
    for band in 0..bands.count {
        let range = bands.edges[band]..bands.edges[band + 1];
        let pairs = left[range.clone()].iter_mut().zip(&mut right[range]);
        let start = starts[bands.window(band)];
        if let Some(place) = place(header, bands, scales, start, band) {
            let (to_left, to_right) = shares(header, place, coarse);
            for (left, right) in pairs {
                (*left, *right) = (*left * to_left, *left * to_right);
            }
        } else if header.is_joined {
            for (left, right) in pairs {
                let (sum, difference) = (*left * FRAC_1_SQRT_2, *right * FRAC_1_SQRT_2);
                (*left, *right) = (sum + difference, sum - difference);
            }
        }
    }
    *ends = [ends[0].max(ends[1]); 2];
}

/// For each window, the band from which on the right channel only has directions.
fn starts(bands: &Bands, right: &[f32; HALF]) -> [usize; 3] {
    let is_full = |band: &usize| {
        let range = bands.edges[*band]..bands.edges[*band + 1];
        right[range].iter().any(|x| *x != 0.0)
    };
    let starts = from_fn(|window| {
        let of_window = |band: &usize| bands.window(*band) == window || *band < bands.long;
        let mut full = (0..bands.count).rev().filter(of_window).filter(is_full);
        full.next().map_or(0, |band| band + 1)
    });
    if bands.long == 0 {
        starts
    } else {
        [starts.into_iter().max().unwrap_or(0); 3]
    }
}

/// The direction of a band, `None` for one that both channels have amplitudes for.
fn place(header: &Header, bands: &Bands, scales: &Scales, start: usize, band: usize) -> Option<u8> {
    if band < start {
        return None;
    }
    // the last bands have no scale, and go where the ones before them do
    let step = if bands.long == bands.count { 1 } else { 3 };
    let told = if band + step < bands.count {
        band
    } else {
        band - step
    };
    if told < start && told != band {
        // that one has a scale, and no direction
        return Some(if header.is_full { 3 } else { 0 });
    }
    Some(scales.values[told]).filter(|place| *place != scales.none[told])
}

/// How much goes left and right.
fn shares(header: &Header, place: u8, coarse: bool) -> (f32, f32) {
    let place = f32::from(place);
    if header.is_full {
        if place >= 6.0 {
            return (1.0, 0.0);
        }
        let ratio = tan(place * PI / 12.0);
        return (ratio / (1.0 + ratio), 1.0 / (1.0 + ratio));
    }
    let step = if coarse { 0.5 } else { 0.25 };
    if place % 2.0 == 1.0 {
        (exp2(-step * (place + 1.0) / 2.0), 1.0)
    } else {
        (1.0, exp2(-step * place / 2.0))
    }
}
