//! Animated decoding: a still image comes back as one frame.

use aurea_image::{Image, Limits, decode_animation, encode_png};

#[test]
fn a_still_png_is_one_frame_with_no_delay() {
    let still = Image::new(1, 1, vec![10, 20, 30, 255]);
    let png = encode_png(&still).unwrap();
    let animation = decode_animation(&png, &Limits::default()).unwrap();
    assert_eq!(animation.frames.len(), 1);
    assert_eq!(animation.frames[0].delay_ms, 0);
    assert_eq!(animation.frames[0].image, still);
}
