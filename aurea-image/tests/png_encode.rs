//! Round-trips PNG files written by `encode_png` through the decoder.

use aurea_image::{Image, Limits, decode, encode_png};

fn gradient(width: u32, height: u32) -> Image {
    let mut pixels = Vec::new();
    for y in 0..height {
        for x in 0..width {
            pixels.extend_from_slice(&[
                u8::try_from(x * 7 % 256).unwrap_or(0),
                u8::try_from(y * 13 % 256).unwrap_or(0),
                u8::try_from((x ^ y) % 256).unwrap_or(0),
                if (x + y) % 3 == 0 { 0x80 } else { 0xff },
            ]);
        }
    }
    Image {
        width,
        height,
        pixels,
    }
}

#[test]
fn an_encoded_png_decodes_to_the_same_pixels_across_stored_blocks() {
    for (width, height) in [(1, 1), (3, 2), (300, 300)] {
        let image = gradient(width, height);
        let file = encode_png(&image).unwrap_or_else(|error| panic!("encodes: {error:?}"));
        let back =
            decode(&file, &Limits::default()).unwrap_or_else(|error| panic!("decodes: {error:?}"));
        assert_eq!(back, image, "{width}x{height} round-trips");
    }
}

#[test]
fn a_pixel_buffer_of_the_wrong_length_is_not_encoded() {
    let image = Image {
        width: 2,
        height: 2,
        pixels: vec![0; 15],
    };
    assert!(encode_png(&image).is_err());
}
