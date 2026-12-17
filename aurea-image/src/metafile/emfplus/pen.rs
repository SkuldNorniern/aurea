//! EMF+ pens.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

use super::super::player::Player;
use super::super::read::{f32le, i32le, u32le};
use super::super::target::{Cap, Join, Stroke};
use super::brush::{self, Brush};
use super::unit_scale;
use crate::Limits;
use alloc::vec::Vec;

pub(super) struct Pen {
    /// In `unit`s.
    pub width: f64,
    pub unit: u32,
    pub brush: Brush,
    pub cap: Cap,
    pub join: Join,
    pub miter: f32,
    /// Dash lengths in pen widths, empty for solid.
    pub dash: Vec<f32>,
    pub dash_cap: Cap,
}

fn cap_of(kind: i32) -> Cap {
    match kind {
        1 => Cap::Square,
        2 | 3 => Cap::Round,
        _ => Cap::Butt,
    }
}

pub(super) fn parse(d: &[u8], limits: &Limits) -> Option<Pen> {
    let flags = u32le(d, 8)?;
    let (unit, width) = (u32le(d, 12)?, f64::from(f32le(d, 16)?));
    let mut at = 20;
    let mut pen = Pen {
        width,
        unit,
        brush: Brush::Solid([0, 0, 0, 255]),
        cap: Cap::Butt,
        join: Join::Miter,
        miter: 10.0,
        dash: Vec::new(),
        dash_cap: Cap::Butt,
    };
    let mut style = 0;
    let mut custom = Vec::new();
    let mut take = |bit: u32, size: usize| {
        (flags & bit != 0).then(|| {
            let here = at;
            at += size;
            here
        })
    };
    take(0x1, 24);
    if let Some(o) = take(0x2, 4) {
        pen.cap = cap_of(i32le(d, o)?);
    }
    take(0x4, 4);
    if let Some(o) = take(0x8, 4) {
        pen.join = match i32le(d, o)? {
            1 => Join::Bevel,
            2 => Join::Round,
            _ => Join::Miter,
        };
    }
    if let Some(o) = take(0x10, 4) {
        pen.miter = f32le(d, o)?;
    }
    if let Some(o) = take(0x20, 4) {
        style = i32le(d, o)?;
    }
    if let Some(o) = take(0x40, 4) {
        pen.dash_cap = cap_of(i32le(d, o)?);
    }
    take(0x80, 4);
    if flags & 0x100 != 0 {
        let n = u32le(d, at)? as usize;
        if n > d.len() {
            return None;
        }
        for i in 0..n {
            custom.push(f32le(d, at + 4 + i * 4)?);
        }
        at += 4 + n * 4;
    }
    if flags & 0x200 != 0 {
        at += 4;
    }
    if flags & 0x400 != 0 {
        at += 4 + u32le(d, at)? as usize * 4;
    }
    for bit in [0x800, 0x1000] {
        if flags & bit != 0 {
            at += 4 + u32le(d, at)? as usize;
        }
    }
    pen.dash = match style {
        1 => alloc::vec![3.0, 1.0],
        2 => alloc::vec![1.0, 1.0],
        3 => alloc::vec![3.0, 1.0, 1.0, 1.0],
        4 => alloc::vec![3.0, 1.0, 1.0, 1.0, 1.0, 1.0],
        0 | 5 => custom,
        _ => Vec::new(),
    };
    pen.brush = brush::parse(d.get(at..)?, limits)?;
    Some(pen)
}

impl Pen {
    /// A dash or gap length in widths. A round or square dash cap adds half a width to each end
    /// of a dash, so the dash gives that length up and the gap takes it.
    fn dash_len(&self, i: usize, v: f32) -> f32 {
        match (self.dash_cap, i % 2) {
            (Cap::Butt, _) => v,
            (_, 0) => (v - 1.0).max(0.01),
            _ => v + 1.0,
        }
    }

    /// The pen as a stroke, its width in `unit`s turned to output pixels.
    pub fn stroke(&self, p: &Player<'_>, dpi: (f64, f64)) -> Stroke {
        let px = if self.unit == 0 {
            self.width * p.full.scale()
        } else {
            self.width * unit_scale(self.unit, (dpi.0 + dpi.1) / 2.0) * p.base.scale()
        };
        let width = if px > 0.0 { px.max(0.5) } else { 1.0 } as f32;
        let dashed = self.dash.iter().all(|v| *v > 0.0) && !self.dash.is_empty();
        Stroke {
            width,
            color: self.brush.color(),
            cap: if dashed { self.dash_cap } else { self.cap },
            join: self.join,
            miter_limit: self.miter,
            dash: if dashed {
                self.dash
                    .iter()
                    .enumerate()
                    .map(|(i, v)| self.dash_len(i, *v) * width)
                    .collect()
            } else {
                Vec::new()
            },
        }
    }
}
