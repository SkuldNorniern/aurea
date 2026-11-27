//! PNG encoding through the `png` crate. Decoding goes through `aurea_image`.

use super::{ClipboardImage, invalid, pixel_bytes};
use crate::{AureaError, AureaResult};
use ::png::{BitDepth, ColorType, Compression, Encoder};

pub(crate) fn encode_png(image: &ClipboardImage) -> AureaResult<Vec<u8>> {
    if pixel_bytes(image.width, image.height, usize::MAX)? != image.rgba.len() {
        return Err(AureaError::ElementOperationFailed);
    }
    let mut bytes = Vec::new();
    {
        let mut encoder = Encoder::new(&mut bytes, image.width, image.height);
        encoder.set_color(ColorType::Rgba);
        encoder.set_depth(BitDepth::Eight);
        encoder.set_compression(Compression::Fast);
        let mut writer = encoder.write_header().map_err(invalid)?;
        writer.write_image_data(&image.rgba).map_err(invalid)?;
        writer.finish().map_err(invalid)?;
    }
    Ok(bytes)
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
