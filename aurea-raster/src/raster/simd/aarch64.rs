//! NEON (the aarch64 baseline) kernel for the constant-alpha sRGB span. It computes the same
//! 16-bit lane arithmetic as the x86 kernels; see `super::x86` for why the lanes fit.

use core::arch::aarch64::*;

use super::over_scalar;

/// Source-over across `pixels`, four pixels per vector.
pub(super) fn over_const(pixels: &mut [u32], rgb: u32, alpha: u8) {
    let rb_src = ((rgb >> 16) & 0xff) << 16 | (rgb & 0xff);
    let ag_src = ((rgb >> 8) & 0xff) | (255 << 16);
    let (blocks, rest) = pixels.as_chunks_mut::<4>();
    for block in blocks {
        // SAFETY: `block` is four `u32`s, 16 bytes, so the load and store stay inside it.
        unsafe {
            let px = vld1q_u32(block.as_ptr());
            let transparent = vceqq_u32(vshrq_n_u32::<24>(px), vdupq_n_u32(0));
            if vmaxvq_u32(transparent) != 0 {
                for p in block {
                    *p = over_scalar(*p, rgb, u32::from(alpha));
                }
                continue;
            }
            let low_bytes = vdupq_n_u32(0x00ff_00ff);
            let rb = vandq_u32(px, low_bytes);
            let ag = vandq_u32(vshrq_n_u32::<8>(px), low_bytes);
            let a = vdupq_n_u16(u16::from(alpha));
            let ia = vdupq_n_u16(u16::from(255 - alpha));
            let rb = mix16(
                vreinterpretq_u16_u32(rb),
                vreinterpretq_u16_u32(vdupq_n_u32(rb_src)),
                a,
                ia,
                vdupq_n_u16(127),
            );
            let ag = mix16(
                vreinterpretq_u16_u32(ag),
                vreinterpretq_u16_u32(vdupq_n_u32(ag_src)),
                a,
                ia,
                vreinterpretq_u16_u32(vdupq_n_u32(127)),
            );
            let out = vorrq_u32(
                vreinterpretq_u32_u16(rb),
                vshlq_n_u32::<8>(vreinterpretq_u32_u16(ag)),
            );
            vst1q_u32(block.as_mut_ptr(), out);
        }
    }
    for p in rest {
        *p = over_scalar(*p, rgb, u32::from(alpha));
    }
}

/// `floor((src * a + dst * (255 - a) + round) / 255)` in each 16-bit lane.
#[inline(always)]
unsafe fn mix16(
    dst: uint16x8_t,
    src: uint16x8_t,
    a: uint16x8_t,
    ia: uint16x8_t,
    round: uint16x8_t,
) -> uint16x8_t {
    // SAFETY: NEON is part of the aarch64 baseline, so these intrinsics are available.
    unsafe {
        let t = vaddq_u16(vaddq_u16(vmulq_u16(src, a), vmulq_u16(dst, ia)), round);
        vshrq_n_u16::<8>(vaddq_u16(vaddq_u16(t, vdupq_n_u16(1)), vshrq_n_u16::<8>(t)))
    }
}
