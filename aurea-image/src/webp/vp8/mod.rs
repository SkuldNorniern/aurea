//! VP8: WebP's lossy bitstream, a key frame of intra-predicted macroblocks with DCT residuals
//! and a loop filter (RFC 6386).

mod bool;
mod header;
mod modes;
mod tokens;

use alloc::vec::Vec;

use crate::{Error, Limits};

/// Decodes a VP8 key frame into straight RGBA8 in `pixels`, returning its size.
pub(crate) fn decode(frame: &[u8], limits: &Limits, pixels: &mut Vec<u8>) -> Result<(u32, u32), Error> {
    let _ = pixels;
    let (header, _) = header::parse(frame)?;
    limits.rgba_len(header.width as u32, header.height as u32)?;
    Err(Error::Unsupported)
}
