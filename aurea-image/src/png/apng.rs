//! APNG: the acTL, fcTL and fdAT chunks. Each frame's data goes through the still decoder, then
//! the frame is drawn on the canvas.

use super::{Chunks, Header, chunks, decode_pixels, parse_header};
use crate::anim::{Canvas, Dispose, Rect, repeats};
use crate::{Error, Frame, Image, Limits};
use alloc::vec::Vec;
use core::mem::take;

/// An fcTL chunk: where a frame goes and how it is drawn.
struct Control {
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    delay_ms: u32,
    dispose: Dispose,
    blend: bool,
}

fn be32(body: &[u8], at: usize) -> Result<u32, Error> {
    let bytes = body.get(at..at + 4).ok_or(Error::Damaged)?;
    Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn control(body: &[u8]) -> Result<Control, Error> {
    if body.len() < 26 {
        return Err(Error::Damaged);
    }
    let numerator = u32::from(u16::from_be_bytes([body[20], body[21]]));
    let denominator = u32::from(u16::from_be_bytes([body[22], body[23]]));
    // a zero denominator means hundredths
    let delay_ms = numerator * 1000 / if denominator == 0 { 100 } else { denominator };
    Ok(Control {
        width: be32(body, 4)?,
        height: be32(body, 8)?,
        x: be32(body, 12)?,
        y: be32(body, 16)?,
        delay_ms,
        dispose: match body[24] {
            0 => Dispose::Keep,
            1 => Dispose::Background,
            2 => Dispose::Previous,
            _ => return Err(Error::Damaged),
        },
        blend: match body[25] {
            0 => false,
            1 => true,
            _ => return Err(Error::Damaged),
        },
    })
}

/// Draws the frames of a PNG one after another. A PNG without animation is one frame of no delay.
pub(crate) struct Reader<'a> {
    chunks: Chunks<'a>,
    limits: Limits,
    header: Option<Header>,
    palette: &'a [u8],
    transparency: &'a [u8],
    plays: Option<u32>,
    /// The default image, shown only when no fcTL comes before its IDAT.
    default: Vec<u8>,
    /// The frame being read.
    current: Option<(Control, Vec<u8>)>,
    canvas: Option<Canvas>,
    pixels: Vec<u8>,
    shown: bool,
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8], limits: &Limits) -> Self {
        Self {
            chunks: chunks(bytes),
            limits: *limits,
            header: None,
            palette: &[],
            transparency: &[],
            plays: None,
            default: Vec::new(),
            current: None,
            canvas: None,
            pixels: Vec::new(),
            shown: false,
        }
    }

    pub fn loop_count(&self) -> Option<u16> {
        self.plays.and_then(repeats)
    }

    pub fn next_frame(&mut self) -> Result<Option<Frame>, Error> {
        while let Some(chunk) = self.chunks.next() {
            let (tag, body) = chunk?;
            if let Some((control, data)) = self.read(tag, body)? {
                return self.draw(&control, &data).map(Some);
            }
        }
        if let Some((control, data)) = self.current.take() {
            return self.draw(&control, &data).map(Some);
        }
        if self.shown {
            return Ok(None);
        }
        // not animated, or no frame follows its acTL: the default image alone
        self.shown = true;
        let header = self.header.ok_or(Error::Damaged)?;
        let data = take(&mut self.default);
        self.decode(header, &data)?;
        let image = Image::new((header.width, header.height), take(&mut self.pixels));
        Ok(Some(Frame { image, delay_ms: 0 }))
    }

    /// Takes one chunk in, and gives the frame it ends.
    fn read(&mut self, tag: &[u8], body: &'a [u8]) -> Result<Option<(Control, Vec<u8>)>, Error> {
        match tag {
            b"IHDR" if self.header.is_some() => return Err(Error::Damaged),
            b"IHDR" => self.header = Some(parse_header(body, &self.limits)?),
            b"PLTE" => self.palette = body,
            b"tRNS" => self.transparency = body,
            b"acTL" => self.plays = Some(be32(body, 4)?),
            b"fcTL" => {
                if self.header.is_none() || self.plays.is_none() {
                    return Err(Error::Damaged);
                }
                return Ok(self.current.replace((control(body)?, Vec::new())));
            }
            b"IDAT" => match &mut self.current {
                Some((_, data)) => data.extend_from_slice(body),
                None => self.default.extend_from_slice(body),
            },
            b"fdAT" => {
                let (_, data) = self.current.as_mut().ok_or(Error::Damaged)?;
                data.extend_from_slice(body.get(4..).ok_or(Error::Damaged)?);
            }
            _ => {}
        }
        Ok(None)
    }

    /// Decodes `data` into `pixels`.
    fn decode(&mut self, header: Header, data: &[u8]) -> Result<(), Error> {
        let (palette, transparency) = (self.palette, self.transparency);
        let pixels = &mut self.pixels;
        decode_pixels(header, palette, transparency, data, &self.limits, pixels)?;
        Ok(())
    }

    fn draw(&mut self, control: &Control, data: &[u8]) -> Result<Frame, Error> {
        let header = self.header.ok_or(Error::Damaged)?;
        // a frame larger than the canvas is damaged, not too large
        if control.width == 0
            || control.height == 0
            || control.width > header.width
            || control.height > header.height
        {
            return Err(Error::Damaged);
        }
        let sub = Header {
            width: control.width,
            height: control.height,
            ..header
        };
        self.decode(sub, data)?;
        let mut canvas = match self.canvas.take() {
            Some(canvas) => canvas,
            None => Canvas::new(header.width, header.height, &self.limits)?,
        };
        let rect = Rect {
            x: control.x as usize,
            y: control.y as usize,
            width: control.width as usize,
            height: control.height as usize,
        };
        canvas.draw(rect, &self.pixels, control.blend, control.dispose)?;
        self.shown = true;
        self.canvas.insert(canvas).frame(control.delay_ms)
    }
}

#[cfg(test)]
#[allow(clippy::cast_possible_truncation)]
mod tests {
    use super::*;
    use crate::{decode, decode_animation, encode_png};
    use alloc::vec;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const CLEAR: [u8; 4] = [0; 4];

    fn chunk(out: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(body);
        // the CRC is not checked
        out.extend_from_slice(&[0; 4]);
    }

    /// The IDAT payload of a PNG made by the encoder.
    fn idat(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
        let png = encode_png(&Image {
            width,
            height,
            pixels: pixels.to_vec(),
        })
        .unwrap();
        let mut data = Vec::new();
        for chunk in chunks(&png) {
            let (tag, body) = chunk.unwrap();
            if tag == b"IDAT" {
                data.extend_from_slice(body);
            }
        }
        data
    }

    struct Spec {
        w: u32,
        h: u32,
        x: u32,
        y: u32,
        delay: (u16, u16),
        dispose: u8,
        blend: u8,
        pixels: Vec<u8>,
    }

    fn fctl(seq: u32, f: &Spec) -> Vec<u8> {
        let mut body = Vec::new();
        for v in [seq, f.w, f.h, f.x, f.y] {
            body.extend_from_slice(&v.to_be_bytes());
        }
        body.extend_from_slice(&f.delay.0.to_be_bytes());
        body.extend_from_slice(&f.delay.1.to_be_bytes());
        body.extend_from_slice(&[f.dispose, f.blend]);
        body
    }

    /// A `w` by `h` canvas. The default image is `default` (all of IDAT) and `first_in_idat`
    /// says whether frame 0 shares it.
    fn apng(
        w: u32,
        h: u32,
        plays: u32,
        default: &[u8],
        first_in_idat: bool,
        frames: &[Spec],
    ) -> Vec<u8> {
        let mut file = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(&mut file, b"IHDR", &ihdr);
        let mut actl = (frames.len() as u32).to_be_bytes().to_vec();
        actl.extend_from_slice(&plays.to_be_bytes());
        chunk(&mut file, b"acTL", &actl);
        let mut seq = 0;
        for (i, f) in frames.iter().enumerate() {
            if i == 0 && first_in_idat {
                chunk(&mut file, b"fcTL", &fctl(seq, f));
                seq += 1;
                chunk(&mut file, b"IDAT", &idat(w, h, default));
            } else {
                if i == 0 {
                    chunk(&mut file, b"IDAT", &idat(w, h, default));
                }
                chunk(&mut file, b"fcTL", &fctl(seq, f));
                seq += 1;
                let mut body = seq.to_be_bytes().to_vec();
                body.extend_from_slice(&idat(f.w, f.h, &f.pixels));
                seq += 1;
                chunk(&mut file, b"fdAT", &body);
            }
        }
        chunk(&mut file, b"IEND", &[]);
        file
    }

    fn solid(n: usize, px: [u8; 4]) -> Vec<u8> {
        px.repeat(n)
    }

    fn spec(w: u32, h: u32, x: u32, y: u32, dispose: u8, blend: u8, px: [u8; 4]) -> Spec {
        Spec {
            w,
            h,
            x,
            y,
            delay: (1, 10),
            dispose,
            blend,
            pixels: solid((w * h) as usize, px),
        }
    }

    fn pixel(frame: &Frame, x: usize, y: usize) -> [u8; 4] {
        let at = (y * frame.image.width as usize + x) * 4;
        frame.image.pixels[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn frames_are_full_canvases_with_delays_and_loops() {
        let file = apng(
            2,
            1,
            3,
            &solid(2, RED),
            true,
            &[spec(2, 1, 0, 0, 0, 0, RED), spec(1, 1, 1, 0, 0, 0, BLUE)],
        );
        let animation = decode_animation(&file, &Limits::default()).unwrap();
        assert_eq!(animation.frames.len(), 2);
        assert_eq!(animation.loop_count, Some(2));
        assert_eq!(animation.frames[0].delay_ms, 100);
        assert_eq!(pixel(&animation.frames[1], 0, 0), RED);
        assert_eq!(pixel(&animation.frames[1], 1, 0), BLUE);
        assert_eq!(animation.frames[1].image.width, 2);
    }

    #[test]
    fn a_still_decode_does_not_read_later_frames() {
        let limits = Limits::default();
        let frames = [spec(1, 1, 0, 0, 0, 0, RED), spec(1, 1, 0, 0, 0, 0, BLUE)];
        let mut file = apng(1, 1, 0, &RED, true, &frames);
        file.truncate(file.len() - 20); // inside the second frame's fdAT
        assert_eq!(decode(&file, &limits).unwrap().pixels, RED);
        assert_eq!(decode_animation(&file, &limits), Err(Error::Damaged));
    }

    #[test]
    fn hidden_default_image_is_not_a_frame() {
        let file = apng(
            1,
            1,
            0,
            &solid(1, RED),
            false,
            &[spec(1, 1, 0, 0, 0, 0, BLUE)],
        );
        let limits = Limits::default();
        let animation = decode_animation(&file, &limits).unwrap();
        assert_eq!(animation.frames.len(), 1);
        assert_eq!(pixel(&animation.frames[0], 0, 0), BLUE);
        // the still decoder gives the default image
        let still = decode(&file, &limits).unwrap();
        assert_eq!(still.pixels, RED);
    }

    #[test]
    fn dispose_background_clears_the_area_for_the_next_frame() {
        let file = apng(
            2,
            1,
            0,
            &solid(2, RED),
            true,
            &[spec(2, 1, 0, 0, 1, 0, RED), spec(1, 1, 1, 0, 0, 0, BLUE)],
        );
        let animation = decode_animation(&file, &Limits::default()).unwrap();
        assert_eq!(pixel(&animation.frames[1], 0, 0), CLEAR);
        assert_eq!(pixel(&animation.frames[1], 1, 0), BLUE);
    }

    #[test]
    fn dispose_previous_restores_the_canvas() {
        let file = apng(
            2,
            1,
            0,
            &solid(2, RED),
            true,
            &[
                spec(2, 1, 0, 0, 0, 0, RED),
                spec(1, 1, 0, 0, 2, 0, BLUE),
                spec(1, 1, 1, 0, 0, 0, BLUE),
            ],
        );
        let animation = decode_animation(&file, &Limits::default()).unwrap();
        assert_eq!(pixel(&animation.frames[1], 0, 0), BLUE);
        assert_eq!(pixel(&animation.frames[2], 0, 0), RED);
        assert_eq!(pixel(&animation.frames[2], 1, 0), BLUE);
    }

    #[test]
    fn blend_over_mixes_by_alpha_and_source_replaces() {
        let half = [0, 0, 255, 128];
        let over = apng(
            1,
            1,
            0,
            &RED,
            true,
            &[spec(1, 1, 0, 0, 0, 0, RED), spec(1, 1, 0, 0, 0, 1, half)],
        );
        let animation = decode_animation(&over, &Limits::default()).unwrap();
        let mixed = pixel(&animation.frames[1], 0, 0);
        assert_eq!(mixed[3], 255);
        assert!(mixed[0].abs_diff(127) <= 1 && mixed[2].abs_diff(128) <= 1);
        let source = apng(
            1,
            1,
            0,
            &RED,
            true,
            &[spec(1, 1, 0, 0, 0, 0, RED), spec(1, 1, 0, 0, 0, 0, half)],
        );
        let animation = decode_animation(&source, &Limits::default()).unwrap();
        assert_eq!(pixel(&animation.frames[1], 0, 0), half);
    }

    #[test]
    fn frame_outside_the_canvas_is_damaged() {
        let file = apng(
            2,
            1,
            0,
            &solid(2, RED),
            true,
            &[spec(2, 1, 0, 0, 0, 0, RED), spec(1, 1, 2, 0, 0, 0, BLUE)],
        );
        assert_eq!(
            decode_animation(&file, &Limits::default()).err(),
            Some(Error::Damaged)
        );
    }

    #[test]
    fn frame_count_and_total_bytes_are_capped() {
        let frames = [spec(1, 1, 0, 0, 0, 0, RED), spec(1, 1, 0, 0, 0, 0, BLUE)];
        let file = apng(1, 1, 0, &RED, true, &frames);
        let few = Limits {
            max_frames: 1,
            ..Limits::default()
        };
        assert_eq!(
            decode_animation(&file, &few).err(),
            Some(Error::TooManyFrames)
        );
        let small = Limits {
            max_total_bytes: 4,
            ..Limits::default()
        };
        assert_eq!(decode_animation(&file, &small).err(), Some(Error::TooLarge));
    }

    #[test]
    fn a_second_header_is_damaged() {
        let mut file = apng(1, 1, 0, &RED, true, &[spec(1, 1, 0, 0, 0, 0, RED)]);
        file.truncate(file.len() - 12);
        let mut ihdr = 2u32.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&2u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(&mut file, b"IHDR", &ihdr);
        chunk(&mut file, b"IEND", &[]);
        assert_eq!(
            decode_animation(&file, &Limits::default()).err(),
            Some(Error::Damaged)
        );
    }

    #[test]
    fn plain_png_is_one_frame() {
        let png = encode_png(&Image {
            width: 1,
            height: 1,
            pixels: RED.to_vec(),
        })
        .unwrap();
        let animation = decode_animation(&png, &Limits::default()).unwrap();
        assert_eq!(animation.frames.len(), 1);
        assert_eq!(animation.loop_count, None);
    }
}
