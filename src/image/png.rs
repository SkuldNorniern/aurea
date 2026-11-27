//! PNG encoding through `aurea_image`, which writes 8-bit RGBA. Decoding goes through it too.

use super::{ClipboardImage, pixel_bytes};
use crate::{AureaError, AureaResult};
use aurea_image::encode_png as encode_rgba_png;

pub(crate) fn encode_png(image: &ClipboardImage) -> AureaResult<Vec<u8>> {
    if pixel_bytes(image.width, image.height, usize::MAX)? != image.rgba.len() {
        return Err(AureaError::ElementOperationFailed);
    }
    let rgba = aurea_image::Image {
        width: image.width,
        height: image.height,
        pixels: image.rgba.clone(),
    };
    encode_rgba_png(&rgba).map_err(|_| AureaError::ElementOperationFailed)
}

pub(crate) fn decode_png(bytes: &[u8], max_bytes: usize) -> AureaResult<ClipboardImage> {
    let mut image = ClipboardImage {
        width: 0,
        height: 0,
        rgba: Vec::new(),
    };
    image.decode_png_into(bytes, max_bytes)?;
    Ok(image)
}
