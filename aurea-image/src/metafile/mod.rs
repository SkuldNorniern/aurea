//! Windows metafiles: WMF ([MS-WMF]) and EMF ([MS-EMF]) played onto a [`MetaTarget`].
//!
//! [`play`] replays a file as paths, images and text runs in output pixels, [`decode_metafile`]
//! draws it onto a transparent RGBA canvas, and [`natural_size`] says how big it wants to be.
//! Records this reader does not know are skipped by their size, and a record cut short or with a
//! bad field is skipped too, so a damaged file draws what is left of it.
//!
//! GDI records are covered, and so are the EMF+ records ([MS-EMFPLUS]) inside `EMR_COMMENT`: once
//! a file has an EMF+ header, its GDI drawing is skipped except after a `GetDC` record. Path
//! gradient brushes are drawn as elliptic gradients, custom line caps and image attributes are
//! ignored, and a combined clip region that cannot be one outline is approximated.
//! Single-byte text is read as Latin-1.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::chunks_exact_to_as_chunks
)]

mod draw;
mod emf;
mod emfplus;
mod player;
mod raster;
mod read;
mod state;
mod target;
mod wmf;

pub use raster::RasterTarget;
pub use target::{
    Cap, FillRule, Font, Gradient, GradientKind, HAlign, Join, MetaTarget, Paint, Path, Point,
    Rgba, Segment, Stroke, TextRun, Tile, VAlign, Wrap,
};

use crate::{Error, Format, Image, Limits, sniff};
use alloc::vec::Vec;
use aurea_raster::math::double::sqrt;
use player::Player;

/// The size the file asks for, rounded to whole pixels and at least one each way. An EMF gives its
/// frame in the pixels of its reference device, a placeable WMF its box at 96 dpi.
///
/// # Errors
///
/// [`Error::NotAnImage`] when `bytes` is neither a WMF nor an EMF, [`Error::Damaged`] when its
/// header gives no size.
pub fn natural_size(bytes: &[u8]) -> Result<(u32, u32), Error> {
    let (w, h) = match sniff(bytes) {
        Some(Format::Emf) => emf::header(bytes).ok_or(Error::Damaged)?.natural(),
        Some(Format::Wmf) => {
            let header = wmf::header(bytes).ok_or(Error::Damaged)?;
            header.natural(bytes).ok_or(Error::Damaged)?
        }
        _ => return Err(Error::NotAnImage),
    };
    if !(w.is_finite() && h.is_finite()) || w <= 0.0 || h <= 0.0 {
        return Err(Error::Damaged);
    }
    let side = |v: f64| {
        if v >= f64::from(u32::MAX) {
            u32::MAX
        } else {
            (v + 0.5) as u32
        }
    };
    Ok((side(w).max(1), side(h).max(1)))
}

/// Plays `bytes` into `target`, fitting the picture to `width` by `height` output pixels.
///
/// # Errors
///
/// [`Error::NotAnImage`] for another format, [`Error::Damaged`] for a bad header or a zero side,
/// [`Error::TooLarge`] when the file asks for more records or points than a replay allows.
pub fn play(
    bytes: &[u8],
    target: &mut dyn MetaTarget,
    width: u32,
    height: u32,
) -> Result<(), Error> {
    play_with(bytes, target, width, height, &Limits::default())
}

/// [`play`] with `limits` applied to the bitmaps inside the file.
///
/// # Errors
///
/// As [`play`].
pub fn play_with(
    bytes: &[u8],
    target: &mut dyn MetaTarget,
    width: u32,
    height: u32,
    limits: &Limits,
) -> Result<(), Error> {
    play_depth(bytes, target, width, height, limits, 0).map(|_| ())
}

/// [`play_with`] for a file nested `depth` levels inside another. Returns the drawing work left
/// of `limits.max_work`.
pub(crate) fn play_depth(
    bytes: &[u8],
    target: &mut dyn MetaTarget,
    width: u32,
    height: u32,
    limits: &Limits,
    depth: u8,
) -> Result<u64, Error> {
    if width == 0 || height == 0 {
        return Err(Error::Damaged);
    }
    let out = (width, height);
    match sniff(bytes) {
        Some(Format::Emf) => {
            let header = emf::header(bytes).ok_or(Error::Damaged)?;
            let mut p = Player::new(target, *limits, out, header.frame_device(), header.ppmm());
            emf::play(bytes, &mut p, depth)?;
            Ok(p.work_left())
        }
        Some(Format::Wmf) => {
            let header = wmf::header(bytes).ok_or(Error::Damaged)?;
            let frame = header.frame(bytes).ok_or(Error::Damaged)?;
            let ppmm = header.inch() / 25.4;
            let mut p = Player::new(target, *limits, out, frame, (ppmm, ppmm));
            p.use_window_frame(frame);
            wmf::play(bytes, &header, &mut p)?;
            Ok(p.work_left())
        }
        _ => Err(Error::NotAnImage),
    }
}

/// Draws `bytes` onto a transparent `width` by `height` canvas. Text is not drawn; see
/// [`RasterTarget`].
///
/// # Errors
///
/// As [`play`], and [`Error::TooLarge`] when the canvas is over `limits`.
pub fn decode_metafile(
    bytes: &[u8],
    width: u32,
    height: u32,
    limits: &Limits,
) -> Result<Image, Error> {
    if bytes.len() > limits.max_bytes {
        return Err(Error::TooLarge);
    }
    let mut target = RasterTarget::new(width, height, limits)?;
    play_with(bytes, &mut target, width, height, limits)?;
    target.into_image()
}

/// The canvas size for a file at its natural size, shrunk to fit `limits`.
fn fitted(bytes: &[u8], limits: &Limits) -> Result<(u32, u32), Error> {
    let (w, h) = natural_size(bytes)?;
    let (mut fw, mut fh) = (f64::from(w), f64::from(h));
    let side = f64::from(limits.max_side);
    let mut k = 1.0f64;
    if fw > side || fh > side {
        k = k.min(side / fw.max(fh));
    }
    let pixels = fw * fh;
    if pixels > limits.max_pixels as f64 {
        k = k.min(sqrt(limits.max_pixels as f64 / pixels));
    }
    fw *= k;
    fh *= k;
    Ok((((fw + 0.5) as u32).max(1), ((fh + 0.5) as u32).max(1)))
}

pub(crate) fn decode_into(
    bytes: &[u8],
    limits: &Limits,
    pixels: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    let (w, h) = fitted(bytes, limits)?;
    let image = decode_metafile(bytes, w, h, limits)?;
    *pixels = image.pixels;
    Ok((image.width, image.height))
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_possible_wrap,
        clippy::type_complexity
    )]
    use super::*;
    use crate::bmp::tests::{Dib1, rows};
    use crate::decode;
    use alloc::string::{String, ToString};
    use alloc::vec;
    use core::iter::repeat_n;

    /// Builds an EMF record by record. The header says 1 device pixel to the millimetre, so a
    /// frame of `side * 100` is `side` pixels.
    struct Emf {
        buf: Vec<u8>,
        records: u32,
    }

    fn le(words: &[i32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    fn f(v: f32) -> i32 {
        v.to_bits() as i32
    }

    fn pts16(points: &[(i16, i16)]) -> Vec<u8> {
        points
            .iter()
            .flat_map(|(x, y)| [x.to_le_bytes(), y.to_le_bytes()].concat())
            .collect()
    }

    impl Emf {
        fn new(side: i32) -> Self {
            let mut e = Self {
                buf: Vec::new(),
                records: 0,
            };
            let mut body = le(&[0, 0, side - 1, side - 1, 0, 0, side * 100, side * 100]);
            body.extend_from_slice(&0x464D_4520_u32.to_le_bytes());
            body.extend_from_slice(&0x0001_0000_u32.to_le_bytes());
            body.extend_from_slice(&[0; 4]); // bytes, patched
            body.extend_from_slice(&[0; 4]); // records, patched
            body.extend_from_slice(&le(&[0, 0, 0, 0, 100, 100, 100, 100]));
            // handles u16 + reserved u16 sit inside the zeros above; nDescription, offDescription, nPal
            e.raw(1, &body);
            e
        }

        fn raw(&mut self, ty: u32, body: &[u8]) {
            let pad = (4 - body.len() % 4) % 4;
            let size = 8 + body.len() + pad;
            self.buf.extend_from_slice(&ty.to_le_bytes());
            self.buf.extend_from_slice(&(size as u32).to_le_bytes());
            self.buf.extend_from_slice(body);
            self.buf.extend(repeat_n(0, pad));
            self.records += 1;
        }

        fn rec(&mut self, ty: u32, words: &[i32]) {
            self.raw(ty, &le(words));
        }

        fn brush(&mut self, handle: i32, bgr: i32) {
            self.rec(39, &[handle, 0, bgr, 0]);
            self.rec(37, &[handle]);
        }

        fn null_pen(&mut self) {
            self.rec(37, &[0x8000_0008_u32 as i32]);
        }

        fn finish(mut self) -> Vec<u8> {
            self.rec(14, &[0, 16, 20]);
            let (len, count) = (self.buf.len() as u32, self.records);
            self.buf[48..52].copy_from_slice(&len.to_le_bytes());
            self.buf[52..56].copy_from_slice(&count.to_le_bytes());
            self.buf
        }
    }

    fn render(bytes: &[u8], side: u32) -> Image {
        decode_metafile(bytes, side, side, &Limits::default()).unwrap()
    }

    fn px(image: &Image, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * image.width + x) * 4) as usize;
        image.pixels[at..at + 4].try_into().unwrap()
    }

    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const CLEAR: [u8; 4] = [0, 0, 0, 0];

    #[test]
    fn rectangle_fills_with_the_brush_and_leaves_the_rest() {
        let mut e = Emf::new(16);
        e.null_pen();
        e.brush(1, 0x00FF_0000);
        e.rec(43, &[2, 2, 10, 10]);
        let image = render(&e.finish(), 16);
        assert_eq!(px(&image, 5, 5), BLUE);
        assert_eq!(px(&image, 1, 1), CLEAR);
        assert_eq!(px(&image, 11, 5), CLEAR);
    }

    #[test]
    fn pen_strokes_the_outline_in_its_colour() {
        let mut e = Emf::new(16);
        e.rec(38, &[1, 0, 2, 0, 0x0000_00FF]);
        e.rec(37, &[1]);
        e.rec(37, &[0x8000_0005_u32 as i32]); // hollow brush
        e.rec(43, &[4, 4, 12, 12]);
        let image = render(&e.finish(), 16);
        assert_eq!(px(&image, 4, 8), [255, 0, 0, 255]);
        assert_eq!(px(&image, 8, 8), CLEAR);
    }

    #[test]
    fn viewport_scaling_maps_logical_units() {
        let mut e = Emf::new(16);
        e.null_pen();
        e.brush(1, 0x00FF_0000);
        e.rec(17, &[8]);
        e.rec(9, &[100, 100]);
        e.rec(11, &[16, 16]);
        e.rec(43, &[25, 25, 75, 75]);
        let image = render(&e.finish(), 16);
        assert_eq!(px(&image, 8, 8), BLUE);
        assert_eq!(px(&image, 2, 2), CLEAR);
        assert_eq!(px(&image, 13, 13), CLEAR);
    }

    #[test]
    fn the_frame_in_reference_pixels_scales_onto_the_output() {
        // 2 device pixels to the millimetre makes the 16 mm frame 32 pixels across
        let mut e = Emf::new(16);
        e.buf[72..76].copy_from_slice(&200_i32.to_le_bytes());
        e.buf[76..80].copy_from_slice(&200_i32.to_le_bytes());
        e.null_pen();
        e.brush(1, 0x00FF_0000);
        e.rec(43, &[8, 8, 24, 24]);
        let file = e.finish();
        assert_eq!(natural_size(&file), Ok((32, 32)));
        let image = render(&file, 16);
        assert_eq!(px(&image, 8, 8), BLUE);
        assert_eq!(px(&image, 3, 8), CLEAR);
        assert_eq!(px(&image, 12, 8), CLEAR);
        let wide = decode_metafile(&file, 64, 64, &Limits::default()).unwrap();
        assert_eq!(px(&wide, 33, 33), BLUE);
        assert_eq!(px(&wide, 14, 33), CLEAR);
    }

    #[test]
    fn lometric_runs_upward() {
        // 1 device pixel to the millimetre, so 10 units of 0.1 mm are one pixel
        let mut e = Emf::new(16);
        e.null_pen();
        e.brush(1, 0x00FF_0000);
        e.rec(17, &[2]);
        e.rec(10, &[0, 160]);
        e.rec(43, &[20, 20, 60, 60]);
        let image = render(&e.finish(), 16);
        assert_eq!(px(&image, 3, 3), CLEAR);
        assert_eq!(px(&image, 3, 12), BLUE);
    }

    #[test]
    fn world_transform_rotates() {
        let mut e = Emf::new(16);
        e.null_pen();
        e.brush(1, 0x00FF_0000);
        // a quarter turn, then 16 across: (x, y) goes to (16 - y, x)
        e.rec(35, &[f(0.0), f(1.0), f(-1.0), f(0.0), f(16.0), f(0.0)]);
        e.rec(43, &[2, 2, 6, 10]);
        let image = render(&e.finish(), 16);
        assert_eq!(px(&image, 10, 4), BLUE);
        assert_eq!(px(&image, 4, 8), CLEAR);
    }

    #[test]
    fn restore_dc_brings_back_the_brush_and_the_clip() {
        let mut e = Emf::new(16);
        e.null_pen();
        e.brush(1, 0x00FF_0000);
        e.rec(33, &[]);
        e.brush(2, 0x0000_00FF);
        e.rec(30, &[0, 0, 4, 16]);
        e.rec(34, &[-1]);
        e.rec(43, &[0, 0, 16, 16]);
        let image = render(&e.finish(), 16);
        assert_eq!(px(&image, 12, 8), BLUE, "clip and brush are the saved ones");

        let mut e = Emf::new(16);
        e.null_pen();
        e.brush(1, 0x00FF_0000);
        e.rec(30, &[0, 0, 4, 16]);
        e.rec(43, &[0, 0, 16, 16]);
        let image = render(&e.finish(), 16);
        assert_eq!(px(&image, 12, 8), CLEAR, "without a restore the clip holds");
        assert_eq!(px(&image, 2, 8), BLUE);
    }

    #[test]
    fn exclude_clip_rect_leaves_a_hole() {
        let mut e = Emf::new(16);
        e.null_pen();
        e.brush(1, 0x00FF_0000);
        e.rec(29, &[4, 4, 12, 12]);
        e.rec(43, &[0, 0, 16, 16]);
        let image = render(&e.finish(), 16);
        assert_eq!(px(&image, 8, 8), CLEAR);
        assert_eq!(px(&image, 1, 1), BLUE);
        assert_eq!(px(&image, 14, 8), BLUE);
    }

    #[test]
    fn path_bracket_fills_and_strokes() {
        let mut path = Emf::new(16);
        path.null_pen();
        path.brush(1, 0x00FF_0000);
        path.rec(59, &[]);
        path.rec(27, &[2, 2]);
        path.rec(54, &[14, 2]);
        path.rec(54, &[14, 14]);
        path.rec(54, &[2, 14]);
        path.rec(61, &[]);
        path.rec(60, &[]);
        path.rec(62, &[0, 0, 15, 15]);
        let image = render(&path.finish(), 16);
        assert_eq!(px(&image, 8, 8), BLUE);
        assert_eq!(px(&image, 1, 8), CLEAR);

        // nothing is drawn while the bracket is open, and a stroke-only path leaves the inside
        let mut e = Emf::new(16);
        e.brush(1, 0x00FF_0000);
        e.rec(59, &[]);
        e.rec(43, &[2, 2, 14, 14]);
        e.rec(60, &[]);
        e.rec(64, &[0, 0, 15, 15]);
        let image = render(&e.finish(), 16);
        assert_eq!(px(&image, 8, 8), CLEAR);
        assert!(px(&image, 2, 8)[3] > 0);
    }

    fn two_squares(mode: i32) -> Vec<u8> {
        let mut e = Emf::new(16);
        e.null_pen();
        e.brush(1, 0x00FF_0000);
        e.rec(19, &[mode]);
        let mut body = le(&[0, 0, 15, 15, 2, 8]);
        body.extend_from_slice(&le(&[4, 4]));
        let outer = [(0, 0), (16, 0), (16, 16), (0, 16)];
        let inner = [(4, 4), (12, 4), (12, 12), (4, 12)];
        body.extend_from_slice(&pts16(&outer));
        body.extend_from_slice(&pts16(&inner));
        e.raw(91, &body);
        e.finish()
    }

    #[test]
    fn polypolygon_alternate_cuts_a_hole_and_winding_does_not() {
        let alternate = render(&two_squares(1), 16);
        assert_eq!(px(&alternate, 8, 8), CLEAR);
        assert_eq!(px(&alternate, 2, 2), BLUE);
        let winding = render(&two_squares(2), 16);
        assert_eq!(px(&winding, 8, 8), BLUE);
    }

    #[test]
    fn ellipse_fills_inside_only() {
        let mut e = Emf::new(16);
        e.null_pen();
        e.brush(1, 0x00FF_0000);
        e.rec(42, &[0, 0, 16, 16]);
        let image = render(&e.finish(), 16);
        assert_eq!(px(&image, 8, 8), BLUE);
        assert_eq!(px(&image, 0, 0), CLEAR);
        assert_eq!(px(&image, 15, 15), CLEAR);
    }

    #[test]
    fn stretch_dibits_scales_a_two_by_two_bitmap() {
        // bottom row first: blue, white / red, green
        let dib = Dib1 {
            width: 2,
            height: 2,
            pixels: rows(&[&[255, 0, 0, 255, 255, 255], &[0, 0, 255, 0, 255, 0]]),
            ..Dib1::default()
        }
        .dib();
        let (bmi, bits) = dib.split_at(40);
        let mut body = le(&[0, 0, 15, 15, 0, 0, 0, 0, 2, 2]);
        body.extend_from_slice(&le(&[
            80,
            40,
            120,
            bits.len() as i32,
            0,
            0x00CC_0020,
            16,
            16,
        ]));
        body.extend_from_slice(bmi);
        body.extend_from_slice(bits);
        let mut e = Emf::new(16);
        e.raw(81, &body);
        let image = render(&e.finish(), 16);
        assert_eq!(px(&image, 2, 2), [255, 0, 0, 255], "top left is red");
        assert_eq!(px(&image, 13, 2), [0, 255, 0, 255]);
        assert_eq!(px(&image, 2, 13), [0, 0, 255, 255]);
        assert_eq!(px(&image, 13, 13), [255, 255, 255, 255]);
    }

    #[test]
    fn hatched_brush_draws_lines_not_a_flood() {
        let mut e = Emf::new(16);
        e.null_pen();
        e.rec(18, &[1]); // transparent background
        e.rec(39, &[1, 2, 0x00FF_0000, 0]);
        e.rec(37, &[1]);
        e.rec(43, &[0, 0, 16, 16]);
        let image = render(&e.finish(), 16);
        let filled = image.pixels.chunks(4).filter(|p| p[3] == 255).count();
        assert!((20..=40).contains(&filled), "{filled} hatch pixels");
    }

    #[test]
    fn gradient_rect_runs_from_one_colour_to_the_other() {
        let mut body = le(&[0, 0, 15, 15, 2, 1, 0]);
        for (x, y, c) in [(0, 0, 0u16), (16, 16, 0xFFFF)] {
            body.extend_from_slice(&le(&[x, y]));
            for _ in 0..3 {
                body.extend_from_slice(&c.to_le_bytes());
            }
            body.extend_from_slice(&0xFFFF_u16.to_le_bytes());
        }
        body.extend_from_slice(&le(&[0, 1]));
        let mut e = Emf::new(16);
        e.raw(118, &body);
        let image = render(&e.finish(), 16);
        let (left, right) = (px(&image, 1, 8)[0], px(&image, 14, 8)[0]);
        assert!(left < 40 && right > 215, "{left} {right}");
    }

    /// Records every call, for the tests that look at what reached the target.
    #[derive(Default)]
    struct Recorder {
        texts: Vec<(String, String, f32, Option<Vec<f32>>, Point, HAlign, VAlign)>,
        fills: usize,
        strokes: usize,
        stroked: Vec<Vec<Segment>>,
    }

    impl MetaTarget for Recorder {
        fn fill_path(&mut self, _: &Path, _: &Paint<'_>) {
            self.fills += 1;
        }
        fn stroke_path(&mut self, path: &Path, _: &Stroke) {
            self.strokes += 1;
            self.stroked.push(path.segments.clone());
        }
        fn draw_image(&mut self, _: &Image, _: [Point; 3], _: bool) {}
        fn draw_text(&mut self, run: &TextRun<'_>) {
            self.texts.push((
                run.text.to_string(),
                run.font.face.clone(),
                run.font.size,
                run.advances.map(<[f32]>::to_vec),
                run.origin,
                run.halign,
                run.valign,
            ));
        }
    }

    fn text_file() -> Vec<u8> {
        text_file_with(-20, "Hi", &[12, 9])
    }

    /// One text record at (10, 50) in a font `height` high, with an advance for each UTF-16 unit.
    fn text_file_with(height: i32, text: &str, dx: &[i32]) -> Vec<u8> {
        let mut e = Emf::new(100);
        let mut font = le(&[1, height, 0, 0, 0, 700]);
        font.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0]);
        let mut face = [0u8; 64];
        for (i, c) in "Arial".encode_utf16().enumerate() {
            face[i * 2..i * 2 + 2].copy_from_slice(&c.to_le_bytes());
        }
        font.extend_from_slice(&face);
        e.raw(82, &font);
        e.rec(37, &[1]);
        e.rec(22, &[24]); // baseline
        let mut units: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let count = units.len() / 2;
        units.resize(units.len().next_multiple_of(4), 0);
        let mut body = le(&[0, 0, 0, 0, 1, f(1.0), f(1.0), 10, 50, count as i32, 76, 0]);
        body.extend_from_slice(&le(&[0, 0, 0, 0, 76 + units.len() as i32]));
        body.extend_from_slice(&units);
        body.extend_from_slice(&le(dx));
        e.raw(84, &body);
        e.finish()
    }

    #[test]
    fn a_character_of_two_utf16_units_takes_both_advances() {
        let mut target = Recorder::default();
        let file = text_file_with(-20, "a\u{1F600}b", &[10, 20, 5, 30]);
        play(&file, &mut target, 100, 100).unwrap();
        let advances = target.texts[0].3.as_deref();
        assert_eq!(advances, Some(&[10.0, 25.0, 30.0][..]));
    }

    #[test]
    fn extreme_integers_in_a_font_or_an_arc_do_not_panic() {
        let _ = decode_metafile(
            &text_file_with(i32::MIN, "Hi", &[12, 9]),
            16,
            16,
            &Limits::default(),
        );
        for (a, b) in [(i32::MIN, i32::MAX), (i32::MAX, i32::MIN)] {
            for kind in [45, 46, 47, 55] {
                let mut e = Emf::new(16);
                e.rec(kind, &[a, a, b, b, 0, 0, 16, 16]);
                let _ = decode_metafile(&e.finish(), 16, 16, &Limits::default());
            }
        }
    }

    /// The segments of the one stroke the angle arc makes, for a sweep in degrees.
    fn angle_arc_segments(sweep: f32) -> Option<usize> {
        let mut e = Emf::new(16);
        e.rec(41, &[8, 8, 4, f(0.0), f(sweep)]);
        let mut target = Recorder::default();
        play(&e.finish(), &mut target, 16, 16).unwrap();
        target.stroked.first().map(Vec::len)
    }

    #[test]
    fn an_angle_arc_makes_at_most_two_turns_of_curves() {
        let one_turn = angle_arc_segments(360.0).unwrap();
        for sweep in [3600.0, -3600.0, 1e30, f32::MAX] {
            let n = angle_arc_segments(sweep).unwrap();
            assert!(n <= 2 * one_turn, "{sweep}: {n} segments");
        }
        assert_eq!(angle_arc_segments(f32::INFINITY), None);
        assert_eq!(angle_arc_segments(f32::NAN), None);
    }

    #[test]
    fn poly_draw_in_a_path_keeps_its_first_segment() {
        // a move, then a polydraw of two lines: the path holds both
        let mut e = Emf::new(16);
        e.rec(59, &[]);
        e.rec(27, &[2, 2]);
        let mut body = le(&[0, 0, 15, 15, 2, 10, 2, 10, 10]);
        body.extend_from_slice(&[2, 2]);
        e.raw(56, &body);
        e.rec(60, &[]);
        e.rec(64, &[0, 0, 15, 15]);
        let mut target = Recorder::default();
        play(&e.finish(), &mut target, 16, 16).unwrap();
        let lines = target.stroked[0]
            .iter()
            .filter(|s| matches!(s, Segment::Line(_)))
            .count();
        assert_eq!(lines, 2, "{:?}", target.stroked[0]);
    }

    #[test]
    fn hatched_fills_end_with_too_large_past_the_work_limit() {
        let mut e = Emf::new(64);
        e.null_pen();
        e.rec(39, &[1, 2, 0x00FF_0000, 0]);
        e.rec(37, &[1]);
        for _ in 0..100 {
            e.rec(43, &[0, 0, 10, 10]);
        }
        let file = e.finish();
        let tight = Limits {
            max_work: 1000,
            ..Limits::default()
        };
        assert_eq!(
            decode_metafile(&file, 64, 64, &tight).err(),
            Some(Error::TooLarge)
        );
        assert!(decode_metafile(&file, 64, 64, &Limits::default()).is_ok());
    }

    #[test]
    fn ext_text_out_reaches_the_target_with_font_and_advances() {
        let mut target = Recorder::default();
        play(&text_file(), &mut target, 100, 100).unwrap();
        let (text, face, size, advances, origin, h, v) = &target.texts[0];
        assert_eq!(text, "Hi");
        assert_eq!(face, "Arial");
        assert_eq!(*size, 20.0);
        assert_eq!(advances.as_deref(), Some(&[12.0, 9.0][..]));
        assert_eq!((origin.x, origin.y), (10.0, 50.0));
        assert_eq!((*h, *v), (HAlign::Left, VAlign::Baseline));
    }

    fn placeable(inner: &[u8], side: i16) -> Vec<u8> {
        let mut out = 0x9AC6_CDD7_u32.to_le_bytes().to_vec();
        out.extend_from_slice(&[0, 0]);
        for v in [0, 0, side, side] {
            out.extend_from_slice(&i16::to_le_bytes(v));
        }
        out.extend_from_slice(&96_u16.to_le_bytes());
        out.extend_from_slice(&[0; 6]);
        out.extend_from_slice(&[1, 0, 9, 0, 0, 3]);
        out.extend_from_slice(&[0; 12]);
        out.extend_from_slice(inner);
        out.extend_from_slice(&[3, 0, 0, 0, 0, 0]);
        out
    }

    fn wmf_rec(function: u16, params: &[i16]) -> Vec<u8> {
        let mut out = (3 + params.len() as u32).to_le_bytes().to_vec();
        out.extend_from_slice(&function.to_le_bytes());
        out.extend(params.iter().flat_map(|p| p.to_le_bytes()));
        out
    }

    #[test]
    fn wmf_rectangle_with_window_scaling() {
        let mut inner = Vec::new();
        inner.extend(wmf_rec(0x020C, &[1000, 1000])); // window ext: y, x
        inner.extend(wmf_rec(0x02FC, &[0, 0x00FF, 0, 0])); // style, colour (red, 0), hatch
        inner.extend(wmf_rec(0x012D, &[0]));
        inner.extend(wmf_rec(0x041B, &[750, 750, 250, 250])); // bottom, right, top, left
        let bytes = placeable(&inner, 1000);
        assert_eq!(sniff(&bytes), Some(Format::Wmf));
        let image = render(&bytes, 16);
        assert_eq!(px(&image, 8, 8), [255, 0, 0, 255]);
        assert_eq!(px(&image, 2, 2), CLEAR);
        assert_eq!(natural_size(&bytes), Ok((1000 * 96 / 96, 1000)));
    }

    #[test]
    fn wmf_objects_take_the_lowest_free_slot() {
        let mut inner = Vec::new();
        inner.extend(wmf_rec(0x020C, &[16, 16]));
        inner.extend(wmf_rec(0x02FC, &[0, 0x00FF, 0, 0])); // slot 0 red
        inner.extend(wmf_rec(0x02FC, &[0, 0, 0xFF, 0])); // slot 1 blue (b, 0)
        inner.extend(wmf_rec(0x01F0, &[0])); // delete 0
        inner.extend(wmf_rec(0x02FC, &[0, 0xFF00_u16 as i16, 0, 0])); // lands in slot 0, green
        inner.extend(wmf_rec(0x012D, &[0]));
        inner.extend(wmf_rec(0x041B, &[16, 16, 0, 0]));
        let image = render(&placeable(&inner, 16), 16);
        assert_eq!(px(&image, 8, 8), [0, 255, 0, 255]);
    }

    /// A WMF record whose parameters are raw bytes, an even number of them.
    fn wmf_bytes(function: u16, params: &[u8]) -> Vec<u8> {
        let mut out = (3 + params.len() as u32 / 2).to_le_bytes().to_vec();
        out.extend_from_slice(&function.to_le_bytes());
        out.extend_from_slice(params);
        out
    }

    #[test]
    fn wmf_short_font_record_still_takes_its_slot() {
        let mut inner = Vec::new();
        inner.extend(wmf_rec(0x020C, &[16, 16]));
        // a font whose record ends right after the face name
        let mut font = Vec::new();
        for v in [-10_i16, 0, 0, 0, 400, 0, 0, 0, 0] {
            font.extend_from_slice(&v.to_le_bytes());
        }
        font.extend_from_slice(b"Arial\0");
        inner.extend(wmf_bytes(0x02FB, &font));
        inner.extend(wmf_rec(0x02FC, &[0, 0x00FF, 0, 0])); // slot 1, red
        inner.extend(wmf_rec(0x012D, &[1]));
        inner.extend(wmf_rec(0x041B, &[16, 16, 0, 0]));
        let image = render(&placeable(&inner, 16), 16);
        assert_eq!(px(&image, 8, 8), [255, 0, 0, 255]);
    }

    #[test]
    fn wmf_dib_pattern_brush_uses_its_bitmap_for_every_style_but_pattern() {
        let dib = Dib1 {
            pixels: rows(&[&[255, 0, 0]]),
            ..Dib1::default()
        }
        .dib();
        for (style, want) in [
            (0_i16, BLUE),
            (5, BLUE),
            (6, BLUE),
            (3, [128, 128, 128, 255]),
        ] {
            let mut params = style.to_le_bytes().to_vec();
            params.extend_from_slice(&[0, 0]);
            params.extend_from_slice(&dib);
            let mut inner = Vec::new();
            inner.extend(wmf_rec(0x020C, &[16, 16]));
            inner.extend(wmf_bytes(0x0142, &params));
            inner.extend(wmf_rec(0x012D, &[0]));
            inner.extend(wmf_rec(0x041B, &[16, 16, 0, 0]));
            let image = render(&placeable(&inner, 16), 16);
            assert_eq!(px(&image, 8, 8), want, "style {style}");
        }
    }

    #[test]
    fn wmf_dib_stretch_blt_without_a_bitmap_fills_with_the_brush() {
        let mut inner = Vec::new();
        inner.extend(wmf_rec(0x020C, &[16, 16]));
        inner.extend(wmf_rec(0x02FC, &[0, 0x00FF, 0, 0]));
        inner.extend(wmf_rec(0x012D, &[0]));
        // PATCOPY, source height, width, y, x, reserved, then the destination height, width, y, x
        inner.extend(wmf_rec(
            0x0B41,
            &[0x0021, 0x00F0, 0, 0, 0, 0, 0, 16, 16, 0, 0],
        ));
        let image = render(&placeable(&inner, 16), 16);
        assert_eq!(px(&image, 8, 8), [255, 0, 0, 255]);
    }

    #[test]
    fn wmf_without_a_placeable_header_takes_the_first_window_records() {
        let mut inner = Vec::new();
        inner.extend(wmf_rec(0x020C, &[50, 100]));
        inner.extend(wmf_rec(0x020B, &[7, 9]));
        inner.extend(wmf_rec(0x020C, &[10, 10]));
        let bytes = placeable(&inner, 0)[22..].to_vec();
        assert_eq!(natural_size(&bytes), Ok((100, 50)));
    }

    #[test]
    fn wmf_without_a_placeable_header_takes_its_window() {
        let mut inner = Vec::new();
        inner.extend(wmf_rec(0x020C, &[50, 100]));
        let mut bytes = placeable(&inner, 0)[22..].to_vec();
        bytes.truncate(bytes.len());
        assert_eq!(sniff(&bytes), Some(Format::Wmf));
        assert_eq!(natural_size(&bytes), Ok((100, 50)));
    }

    #[test]
    fn sniff_names_both_formats_and_decode_reads_them() {
        let emf = Emf::new(16).finish();
        assert_eq!(sniff(&emf), Some(Format::Emf));
        let image = decode(&emf, &Limits::default()).unwrap();
        assert_eq!((image.width, image.height), (natural_size(&emf).unwrap()));
        let tight = Limits {
            max_side: 8,
            ..Limits::default()
        };
        let small = decode(&emf, &tight).unwrap();
        assert!(small.width <= 8 && small.height <= 8);
        assert_eq!(
            play(b"nope", &mut Recorder::default(), 4, 4),
            Err(Error::NotAnImage)
        );
        assert_eq!(
            play(&emf, &mut Recorder::default(), 0, 4),
            Err(Error::Damaged)
        );
    }

    #[test]
    fn a_huge_polygon_count_is_refused_not_allocated() {
        let mut e = Emf::new(16);
        let mut body = le(&[0, 0, 15, 15]);
        body.extend_from_slice(&0xFFFF_FFF0_u32.to_le_bytes());
        e.raw(86, &body);
        let image = render(&e.finish(), 16);
        assert_eq!(image.pixels.iter().filter(|&&b| b != 0).count(), 0);
    }

    fn sample_files() -> Vec<Vec<u8>> {
        let mut inner = Vec::new();
        inner.extend(wmf_rec(0x020C, &[16, 16]));
        inner.extend(wmf_rec(0x02FC, &[0, 0x00FF, 0, 0]));
        inner.extend(wmf_rec(0x012D, &[0]));
        inner.extend(wmf_rec(0x0324, &[3, 0, 0, 16, 0, 16, 16]));
        inner.extend(wmf_rec(0x041B, &[16, 16, 0, 0]));
        vec![text_file(), two_squares(2), placeable(&inner, 16)]
    }

    #[test]
    fn truncated_and_corrupted_files_never_panic() {
        let mut gradient = Emf::new(16);
        gradient.rec(59, &[]);
        gradient.rec(43, &[0, 0, 8, 8]);
        gradient.rec(60, &[]);
        gradient.rec(63, &[0, 0, 8, 8]);
        let mut files = sample_files();
        files.push(gradient.finish());
        for file in files {
            for cut in 0..file.len() {
                let _ = decode_metafile(&file[..cut], 8, 8, &Limits::default());
                let _ = natural_size(&file[..cut]);
            }
            for at in 0..file.len() {
                for value in [0x00, 0xFF, 0x7F, 0x80] {
                    let mut copy = file.clone();
                    copy[at] = value;
                    let _ = decode_metafile(&copy, 8, 8, &Limits::default());
                }
            }
        }
    }
}
