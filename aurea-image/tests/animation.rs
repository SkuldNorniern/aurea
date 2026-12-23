//! Animated decoding: a still image comes back as one frame.

use aurea_image::{Error, Frames, Image, Limits, decode_animation, encode_png};

#[test]
fn a_still_png_is_one_frame_with_no_delay() {
    let still = Image::new((1, 1), vec![10, 20, 30, 255]);
    let png = encode_png(&still).unwrap();
    let animation = decode_animation(&png, &Limits::default()).unwrap();
    assert_eq!(animation.frames.len(), 1);
    assert_eq!(animation.frames[0].delay_ms, 0);
    assert_eq!(animation.frames[0].image, still);
}

/// Two 1x1 frames, red then green, 50 ms each, with no end after them.
const CUT: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\xff\x00\x00\x00\xff\x00\
    !\xf9\x04\x00\x05\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00\
    !\xf9\x04\x00\x05\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02L\x01\x00";

#[test]
fn a_cut_file_gives_the_frames_before_the_cut() {
    let mut frames = Frames::new(CUT, &Limits::default()).unwrap();
    let mut colours = Vec::new();
    for frame in frames.by_ref().take(2) {
        colours.push(frame.unwrap().image.pixels);
    }
    assert_eq!(colours, [[255, 0, 0, 255], [0, 255, 0, 255]]);
    assert_eq!(frames.next(), Some(Err(Error::Damaged)));
    assert_eq!(frames.next(), None);
}
