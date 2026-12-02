//! What variable fonts share: tuple variation data and the regions it applies in.
//!
//! Coordinates are normalized, -1 to 1 with 0 at the default, in F2Dot14 bits as `fvar` and `avar`
//! give them.

pub(crate) mod packed;

use crate::data::Data;

/// How much one axis of a region counts at `coord`, 0 to 1. A region that can't hold its peak, or
/// that spans the default, leaves the axis out.
fn axis_scalar(coord: f32, start: f32, peak: f32, end: f32) -> f32 {
    let ignored = peak == 0.0 || start > peak || peak > end || (start < 0.0 && end > 0.0);
    if ignored || coord == peak {
        1.0
    } else if coord <= start || coord >= end {
        0.0
    } else if coord < peak {
        (coord - start) / (peak - start)
    } else {
        (end - coord) / (end - peak)
    }
}

pub(crate) fn f2dot14(bits: i16) -> f32 {
    f32::from(bits) / 16384.0
}

/// How much a region counts at `coords`: the product over its `axes`. `peak` and the optional
/// `(start, end)` are F2Dot14 tuples, one value per axis. Axes past `coords` are at the default.
pub(crate) fn scalar(coords: &[i16], axes: usize, peak: Data, range: Option<(Data, Data)>) -> f32 {
    let mut product = 1.0;
    for i in 0..axes {
        let coord = coords.get(i).copied().unwrap_or(0);
        let Some(p) = peak.i16(i * 2) else {
            return 0.0;
        };
        let p = f2dot14(p);
        let (start, end) = match range {
            Some((start, end)) => match (start.i16(i * 2), end.i16(i * 2)) {
                (Some(s), Some(e)) => (f2dot14(s), f2dot14(e)),
                _ => return 0.0,
            },
            None => (p.min(0.0), p.max(0.0)),
        };
        product *= axis_scalar(f2dot14(coord), start, p, end);
        if product == 0.0 {
            break;
        }
    }
    product
}

/// Tuple header flags.
const EMBEDDED_PEAK: u16 = 0x8000;
const INTERMEDIATE: u16 = 0x4000;
const PRIVATE_POINTS: u16 = 0x2000;
const SHARED_INDEX: u16 = 0x0fff;

/// One tuple of variation data: how much it counts here, and its serialized points and deltas.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tuple<'a> {
    pub scalar: f32,
    /// Whether `data` starts with its own point numbers, else it uses the shared ones.
    pub private_points: bool,
    pub data: &'a [u8],
}

/// The tuples of one glyph's (or `cvar`'s) variation data, those that count at `coords` only.
pub(crate) struct Tuples<'a, 'c> {
    coords: &'c [i16],
    axes: usize,
    shared: Data<'a>,
    headers: Data<'a>,
    data: &'a [u8],
    left: usize,
}

impl<'a, 'c> Tuples<'a, 'c> {
    /// `count` headers from the start of `headers`, their data from the start of `data`, over
    /// `axes` axes. `shared` is the table's shared peak tuples.
    pub(crate) fn new(
        coords: &'c [i16],
        axes: usize,
        shared: Data<'a>,
        headers: Data<'a>,
        data: &'a [u8],
        count: usize,
    ) -> Self {
        Self {
            coords,
            axes,
            shared,
            headers,
            data,
            left: count,
        }
    }
}

impl<'a> Iterator for Tuples<'a, '_> {
    type Item = Tuple<'a>;

    fn next(&mut self) -> Option<Tuple<'a>> {
        let axes = self.axes * 2;
        while self.left > 0 {
            self.left -= 1;
            let size = self.headers.u16_usize(0)?;
            let index = self.headers.u16(2)?;
            let mut at = 4;
            let peak = if index & EMBEDDED_PEAK != 0 {
                at += axes;
                self.headers.slice(4, axes)?
            } else {
                self.shared
                    .slice(usize::from(index & SHARED_INDEX) * axes, axes)?
            };
            let range = if index & INTERMEDIATE != 0 {
                let range = (
                    self.headers.slice(at, axes)?,
                    self.headers.slice(at + axes, axes)?,
                );
                at += axes * 2;
                Some(range)
            } else {
                None
            };
            self.headers = self.headers.from(at)?;
            let (data, rest) = self.data.split_at_checked(size)?;
            self.data = rest;
            let scalar = scalar(self.coords, self.axes, peak, range);
            if scalar != 0.0 {
                return Some(Tuple {
                    scalar,
                    private_points: index & PRIVATE_POINTS != 0,
                    data,
                });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{Data, axis_scalar, scalar};

    #[test]
    fn regions_rise_to_their_peak_and_fall_off() {
        assert_eq!(axis_scalar(0.5, 0.0, 1.0, 1.0), 0.5);
        assert_eq!(axis_scalar(1.0, 0.0, 1.0, 1.0), 1.0);
        assert_eq!(axis_scalar(-0.5, 0.0, 1.0, 1.0), 0.0);
        assert_eq!(axis_scalar(0.75, 0.0, 0.5, 1.0), 0.5);
        // an axis with no peak, or a broken region, doesn't count
        assert_eq!(axis_scalar(0.3, 0.0, 0.0, 0.0), 1.0);
        assert_eq!(axis_scalar(0.3, 0.6, 0.5, 1.0), 1.0);
        assert_eq!(axis_scalar(0.3, -0.5, 0.5, 1.0), 1.0);
    }

    #[test]
    fn a_region_is_the_product_of_its_axes() {
        // peaks (1, 0.5), at (0.5, 0.25): 0.5 · 0.5
        let peak = [0x40, 0x00, 0x20, 0x00];
        assert_eq!(scalar(&[0x2000, 0x1000], 2, Data::new(&peak), None), 0.25);
        assert_eq!(scalar(&[0, 0x1000], 2, Data::new(&peak), None), 0.0);
        // a missing axis is at its default
        assert_eq!(scalar(&[0x2000], 2, Data::new(&peak), None), 0.0);
    }
}
