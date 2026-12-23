//! Decodes the committed fixtures. Each `.rgba` beside a fixture is the reference: ImageMagick's
//! RGBA for PNG and GIF (GIF transparent pixels cleared), libjpeg's output for JPEG, exact arithmetic
//! on libdav1d's samples for AVIF.

use std::thread;

use aurea_image::{Error, Format, Image, Limits, decode, decode_into, sniff};

struct Case {
    name: &'static str,
    file: &'static [u8],
    pixels: &'static [u8],
    format: Format,
    width: u32,
    height: u32,
}

macro_rules! case {
    ($stem:literal, $ext:literal, $format:ident, $width:literal, $height:literal) => {
        Case {
            name: concat!($stem, ".", $ext),
            file: include_bytes!(concat!("corpus/", $stem, ".", $ext)),
            pixels: include_bytes!(concat!("corpus/", $stem, ".rgba")),
            format: Format::$format,
            width: $width,
            height: $height,
        }
    };
}

const CASES: &[Case] = &[
    case!("png_rgba8", "png", Png, 5, 4),
    case!("png_rgb8", "png", Png, 5, 4),
    case!("png_rgba16", "png", Png, 5, 4),
    case!("png_rgb16", "png", Png, 5, 4),
    case!("png_gray1", "png", Png, 5, 4),
    case!("png_gray2", "png", Png, 5, 4),
    case!("png_gray4", "png", Png, 5, 4),
    case!("png_gray8", "png", Png, 5, 4),
    case!("png_gray16", "png", Png, 5, 4),
    case!("png_graya8", "png", Png, 5, 4),
    case!("png_palette_trns", "png", Png, 5, 4),
    case!("png_palette2_trns", "png", Png, 5, 4),
    case!("png_stored_blocks", "png", Png, 5, 4),
    case!("png_rgba8_adam7", "png", Png, 5, 4),
    case!("png_rgb8_adam7", "png", Png, 5, 4),
    case!("png_palette_trns_adam7", "png", Png, 5, 4),
    case!("gif_transparent", "gif", Gif, 5, 4),
    case!("gif_interlaced", "gif", Gif, 5, 4),
    case!("webp_lossless", "webp", WebP, 17, 13),
    case!("webp_lossy", "webp", WebP, 17, 13),
    case!("webp_lossy_photo", "webp", WebP, 101, 67),
    case!("webp_lossy_edges", "webp", WebP, 96, 64),
    case!("webp_lossy_alpha", "webp", WebP, 17, 13),
    case!("webp_lossy_alpha_odd", "webp", WebP, 37, 29),
    case!("webp_alpha_gradient_100", "webp", WebP, 48, 40),
    case!("webp_alpha_gradient_60", "webp", WebP, 48, 40),
    case!("webp_alpha_edges_100", "webp", WebP, 48, 40),
    case!("webp_alpha_edges_60", "webp", WebP, 48, 40),
    case!("webp_alpha_noise_100", "webp", WebP, 48, 40),
    case!("webp_alpha_noise_60", "webp", WebP, 48, 40),
    case!("webp_alpha_disc_100", "webp", WebP, 48, 40),
    case!("webp_alpha_disc_60", "webp", WebP, 48, 40),
    case!("webp_lossless_palette", "webp", WebP, 33, 21),
    case!("webp_lossless_photo", "webp", WebP, 61, 37),
    case!("webp_lossless_repeat", "webp", WebP, 48, 32),
    case!("jpeg_420", "jpg", Jpeg, 17, 13),
    case!("jpeg_444", "jpg", Jpeg, 17, 13),
    case!("jpeg_gray", "jpg", Jpeg, 17, 13),
    case!("jpeg_progressive_420", "jpg", Jpeg, 17, 13),
    case!("jpeg_restart_420", "jpg", Jpeg, 17, 13),
    case!("avif_lossless", "avif", Avif, 17, 13),
    case!("avif_420", "avif", Avif, 33, 21),
    case!("avif_444", "avif", Avif, 33, 21),
    case!("avif_422_10bit", "avif", Avif, 48, 40),
    case!("avif_alpha_odd", "avif", Avif, 37, 29),
    case!("avif_turned", "avif", Avif, 21, 33),
    case!("avif_grid", "avif", Avif, 30, 26),
];

fn named(name: &str) -> &'static Case {
    CASES
        .iter()
        .find(|c| c.name == name)
        .expect("fixture is listed")
}

fn decoded(case: &Case) -> Image {
    decode(case.file, &Limits::default()).expect(case.name)
}

/// How far rounding can take a colour from the reference.
fn rounding(case: &Case) -> u8 {
    match case.format {
        Format::Jpeg => 4,
        Format::Avif if case.name != "avif_lossless.avif" => 1,
        _ => 0,
    }
}

#[test]
fn every_lossless_file_decodes_to_the_pixels_its_reference_holds() {
    for case in CASES.iter().filter(|c| rounding(c) == 0) {
        let image = decoded(case);
        assert_eq!((image.width, image.height), (case.width, case.height));
        assert_eq!(image.pixels, case.pixels, "{}", case.name);
    }
}

#[test]
fn every_other_file_matches_its_reference_within_its_rounding() {
    for case in CASES.iter().filter(|c| rounding(c) > 0) {
        let image = decoded(case);
        assert_eq!((image.width, image.height), (case.width, case.height));
        for (at, (got, want)) in image
            .pixels
            .chunks(4)
            .zip(case.pixels.chunks(4))
            .enumerate()
        {
            for channel in 0..3 {
                assert!(
                    got[channel].abs_diff(want[channel]) <= rounding(case),
                    "{} pixel {at} channel {channel}: {got:?} vs {want:?}",
                    case.name
                );
            }
            assert_eq!(got[3], want[3], "{} alpha", case.name);
        }
    }
}

#[test]
fn the_leading_bytes_name_the_format_and_nothing_else_is_guessed() {
    for case in CASES {
        assert_eq!(sniff(case.file), Some(case.format));
    }
    assert_eq!(sniff(b""), None);
    assert_eq!(sniff(b"hello, world"), None);
    assert_eq!(
        decode(b"hello, world", &Limits::default()).err(),
        Some(Error::NotAnImage)
    );
}

#[test]
fn a_file_over_the_byte_cap_is_refused_without_being_read() {
    for case in CASES {
        let limits = Limits::default().max_bytes(case.file.len() - 1);
        assert_eq!(decode(case.file, &limits).err(), Some(Error::TooLarge));
    }
}

#[test]
fn an_image_past_the_side_or_pixel_cap_is_refused_and_one_at_it_is_not() {
    for case in CASES {
        let side = Limits::default().max_side(case.width - 1);
        assert_eq!(decode(case.file, &side).err(), Some(Error::TooLarge));
        let pixels = |max_pixels| Limits::default().max_pixels(max_pixels);
        let count = u64::from(case.width) * u64::from(case.height);
        assert_eq!(
            decode(case.file, &pixels(count - 1)).err(),
            Some(Error::TooLarge)
        );
        assert!(
            decode(case.file, &pixels(count)).is_ok(),
            "{:?} fits exactly",
            case.format
        );
    }
}

#[test]
fn a_header_claiming_a_size_past_the_cap_is_refused_as_too_large() {
    let png = named("png_rgba8.png").file.to_vec();
    let mut png_wide = png.clone();
    png_wide[16..20].copy_from_slice(&0x0010_0000u32.to_be_bytes());
    assert_eq!(
        decode(&png_wide, &Limits::default()).err(),
        Some(Error::TooLarge)
    );

    let mut gif_wide = named("gif_transparent.gif").file.to_vec();
    gif_wide[6..8].copy_from_slice(&60_000u16.to_le_bytes());
    assert_eq!(
        decode(&gif_wide, &Limits::default()).err(),
        Some(Error::TooLarge)
    );

    let jpeg = named("jpeg_420.jpg").file;
    let sof = jpeg
        .windows(2)
        .position(|w| w == [0xFF, 0xC0])
        .expect("baseline frame");
    let mut jpeg_wide = jpeg.to_vec();
    jpeg_wide[sof + 7..sof + 9].copy_from_slice(&60_000u16.to_be_bytes());
    assert_eq!(
        decode(&jpeg_wide, &Limits::default()).err(),
        Some(Error::TooLarge)
    );
}

#[test]
fn a_scan_naming_a_table_the_frame_never_defined_is_refused() {
    let jpeg = named("jpeg_420.jpg").file;
    let sos = jpeg
        .windows(2)
        .position(|w| w == [0xFF, 0xDA])
        .expect("scan");
    let mut undefined = jpeg.to_vec();
    undefined[sos + 6] = 0x33;
    assert_eq!(
        decode(&undefined, &Limits::default()).err(),
        Some(Error::Damaged)
    );
}

#[test]
fn a_png_cut_inside_its_image_data_is_damaged() {
    for case in CASES.iter().filter(|c| c.format == Format::Png) {
        let body_end = case.file.len() - 16;
        for cut in 0..body_end {
            let want = if cut < 8 {
                Error::NotAnImage
            } else {
                Error::Damaged
            };
            assert_eq!(
                decode(&case.file[..cut], &Limits::default()).err(),
                Some(want),
                "cut at {cut} of {}",
                case.file.len()
            );
        }
        assert!(decode(&case.file[..body_end], &Limits::default()).is_ok());
    }
}

#[test]
fn no_truncation_of_any_fixture_panics() {
    for case in CASES {
        for cut in 0..case.file.len() {
            let _ = decode(&case.file[..cut], &Limits::default());
        }
    }
}

#[test]
fn no_single_changed_byte_of_any_fixture_panics() {
    thread::scope(|scope| {
        for case in CASES {
            scope.spawn(|| {
                let mut damaged = case.file.to_vec();
                for at in 0..damaged.len() {
                    for value in [0x00u8, 0x7f, 0xff] {
                        damaged[at] = value;
                        let _ = decode(&damaged, &Limits::default());
                    }
                    damaged[at] = case.file[at];
                }
            });
        }
    });
}

#[test]
fn decoding_into_a_large_enough_buffer_keeps_its_allocation() {
    let case = named("png_rgba8.png");
    let mut pixels = Vec::with_capacity(4096);
    let storage = pixels.as_ptr();
    let size = decode_into(case.file, &Limits::default(), &mut pixels).unwrap();
    assert_eq!(size, (case.width, case.height));
    assert_eq!(pixels, case.pixels);
    assert_eq!(
        pixels.as_ptr(),
        storage,
        "the existing allocation is reused"
    );
}
