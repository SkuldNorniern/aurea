//! Bounds-checked little-endian reads.

use super::target::Rgba;
use alloc::vec::Vec;

pub(crate) fn u16le(b: &[u8], at: usize) -> Option<u16> {
    let f = b.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([f[0], f[1]]))
}

pub(crate) fn i16le(b: &[u8], at: usize) -> Option<i16> {
    u16le(b, at).map(|v| v as i16)
}

pub(crate) fn u32le(b: &[u8], at: usize) -> Option<u32> {
    let f = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([f[0], f[1], f[2], f[3]]))
}

pub(crate) fn i32le(b: &[u8], at: usize) -> Option<i32> {
    u32le(b, at).map(|v| v as i32)
}

pub(crate) fn f32le(b: &[u8], at: usize) -> Option<f32> {
    u32le(b, at).map(f32::from_bits)
}

/// A `COLORREF`: red, green, blue, then a flag byte that is not read.
pub(crate) fn colorref(b: &[u8], at: usize) -> Option<Rgba> {
    let f = b.get(at..at.checked_add(4)?)?;
    Some([f[0], f[1], f[2], 255])
}

/// `count` pairs of `i32` at `at`.
pub(crate) fn points32(b: &[u8], at: usize, count: usize) -> Option<Vec<(f64, f64)>> {
    let end = at.checked_add(count.checked_mul(8)?)?;
    let s = b.get(at..end)?;
    Some(
        s.chunks_exact(8)
            .map(|c| {
                (
                    f64::from(i32::from_le_bytes([c[0], c[1], c[2], c[3]])),
                    f64::from(i32::from_le_bytes([c[4], c[5], c[6], c[7]])),
                )
            })
            .collect(),
    )
}

/// `count` pairs of `i16` at `at`.
pub(crate) fn points16(b: &[u8], at: usize, count: usize) -> Option<Vec<(f64, f64)>> {
    let end = at.checked_add(count.checked_mul(4)?)?;
    let s = b.get(at..end)?;
    Some(
        s.chunks_exact(4)
            .map(|c| {
                (
                    f64::from(i16::from_le_bytes([c[0], c[1]])),
                    f64::from(i16::from_le_bytes([c[2], c[3]])),
                )
            })
            .collect(),
    )
}
