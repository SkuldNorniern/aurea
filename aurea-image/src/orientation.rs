//! The EXIF note of how the camera was held.

use crate::turn::{mirror, turned};
use crate::{Error, Format, Image, jpeg, png, sniff, webp};

/// How a photo has to be turned to stand upright, from the EXIF data of a JPEG, PNG or WebP.
///
/// Phones store photos as the sensor saw them and note the turn. [`decode`](crate::decode) gives
/// the stored pixels, [`decode_upright`](crate::decode_upright) turns them. With
/// [`Frames`](crate::Frames), read it once and apply it to each frame.
///
/// ```
/// use aurea_image::{encode_png, Image, Orientation};
///
/// let mut image = Image::new((1, 1), vec![0, 0, 255, 255]);
/// let orientation = Orientation::read(&encode_png(&image).unwrap());
/// assert_eq!(orientation, Orientation::default());
/// orientation.apply(&mut image).unwrap();
/// assert_eq!((image.width, image.height), (1, 1));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Orientation {
    /// Left and right change places first.
    mirrored: bool,
    /// Then quarter turns to the left.
    turns: u8,
}

impl Orientation {
    /// Reads it from an image file. A file that has none, or a damaged one, is upright. The turn
    /// an AVIF asks for is part of its decoding, so it is upright too.
    #[must_use]
    pub fn read(bytes: &[u8]) -> Self {
        let exif = match sniff(bytes) {
            Some(Format::Jpeg) => jpeg::exif(bytes),
            Some(Format::Png) => png::exif(bytes),
            Some(Format::WebP) => webp::exif(bytes),
            _ => None,
        };
        exif.and_then(tag).map_or_else(Self::default, Self::of_tag)
    }

    fn of_tag(value: u16) -> Self {
        let (mirrored, turns) = match value {
            2 => (true, 0),
            3 => (false, 2),
            4 => (true, 2),
            5 => (true, 1),
            6 => (false, 3),
            7 => (true, 3),
            8 => (false, 1),
            _ => (false, 0),
        };
        Self { mirrored, turns }
    }

    /// Whether width and height change places.
    #[must_use]
    pub const fn swaps_sides(self) -> bool {
        self.turns % 2 == 1
    }

    /// Turns `image` upright. Gives [`Error::Damaged`] when a side is zero or its
    /// pixels are not `width * height * 4` bytes, and [`Error::TooLarge`] when there is no memory to turn them.
    pub fn apply(self, image: &mut Image) -> Result<(), Error> {
        let size = (image.width as usize, image.height as usize);
        let len = size.0.checked_mul(size.1).and_then(|n| n.checked_mul(4));
        if len != Some(image.pixels.len()) || image.pixels.is_empty() {
            return Err(Error::Damaged);
        }
        // turned first: only that can fail, and then the image is as it was
        let across = !self.swaps_sides();
        let size = turned(&mut image.pixels, size, self.turns)?;
        if self.mirrored {
            mirror(&mut image.pixels, size, across);
        }
        if self.swaps_sides() {
            (image.width, image.height) = (image.height, image.width);
        }
        Ok(())
    }
}

/// The orientation tag in the first directory of EXIF data, a TIFF file.
fn tag(exif: &[u8]) -> Option<u16> {
    // some writers leave the JPEG prefix on elsewhere too
    let tiff = exif.strip_prefix(b"Exif\0\0").unwrap_or(exif);
    let big = match tiff.get(..4)? {
        b"II*\0" => false,
        b"MM\0*" => true,
        _ => return None,
    };
    let short = |at: usize| {
        let bytes = *tiff.get(at..)?.first_chunk()?;
        Some(if big {
            u16::from_be_bytes(bytes)
        } else {
            u16::from_le_bytes(bytes)
        })
    };
    let bytes = *tiff.get(4..)?.first_chunk()?;
    let start = usize::try_from(if big {
        u32::from_be_bytes(bytes)
    } else {
        u32::from_le_bytes(bytes)
    })
    .ok()?;
    let entries = start.checked_add(2)?;
    (0..usize::from(short(start)?))
        .map_while(|index| entries.checked_add(index * 12))
        .find(|&entry| short(entry) == Some(0x0112))
        .and_then(|entry| short(entry.checked_add(8)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode_png;
    use alloc::vec::Vec;

    /// EXIF data with a width, then the orientation `value`.
    fn exif(value: u16, big: bool) -> Vec<u8> {
        let short = |v: u16| {
            if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let long = |v: u32| {
            if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let mut out = if big { b"MM\0*" } else { b"II*\0" }.to_vec();
        out.extend(long(8));
        out.extend(short(2));
        for (tag, value) in [(0x0100, 3), (0x0112, value)] {
            out.extend(short(tag));
            out.extend(short(3));
            out.extend(long(1));
            out.extend(short(value));
            out.extend(short(0));
        }
        out.extend(long(0));
        out
    }

    /// A picture 3 by 2 with a letter for each pixel.
    fn letters() -> Image {
        let pixels = b"abcdef".iter().flat_map(|&letter| [letter; 4]);
        Image::new((3, 2), pixels.collect())
    }

    #[test]
    fn each_value_stands_upright() {
        // the first row and column of the stored picture go where the EXIF standard says
        let upright: [(u16, &[&[u8]]); 8] = [
            (1, &[b"abc", b"def"]),
            (2, &[b"cba", b"fed"]),
            (3, &[b"fed", b"cba"]),
            (4, &[b"def", b"abc"]),
            (5, &[b"ad", b"be", b"cf"]),
            (6, &[b"da", b"eb", b"fc"]),
            (7, &[b"fc", b"eb", b"da"]),
            (8, &[b"cf", b"be", b"ad"]),
        ];
        for (value, rows) in upright {
            for big in [false, true] {
                let mut image = letters();
                let value = tag(&exif(value, big)).unwrap();
                Orientation::of_tag(value).apply(&mut image).unwrap();
                let shown: Vec<u8> = image.pixels.iter().copied().step_by(4).collect();
                let shown: Vec<&[u8]> = shown.chunks(image.width as usize).collect();
                assert_eq!(shown, rows, "{value}");
                assert_eq!(image.height as usize, rows.len());
            }
        }
    }

    #[test]
    fn found_in_each_format() {
        let sideways = Orientation::of_tag(6);
        let exif = exif(6, true);
        let len = |extra: usize| u32::try_from(exif.len() + extra).unwrap();

        let mut jpeg = b"\xFF\xD8\xFF\xE0\0\x04ab\xFF\xE1".to_vec();
        jpeg.extend(&len(8).to_be_bytes()[2..]);
        jpeg.extend(b"Exif\0\0");
        jpeg.extend(&exif);
        jpeg.extend(b"\xFF\xDA");
        assert_eq!(Orientation::read(&jpeg), sideways);

        let mut png = encode_png(&letters()).unwrap();
        let end = png.len() - 12;
        let mut chunk = len(0).to_be_bytes().to_vec();
        chunk.extend(b"eXIf");
        chunk.extend(&exif);
        chunk.extend([0; 4]);
        png.splice(end..end, chunk);
        assert_eq!(Orientation::read(&png), sideways);

        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\x0A\0\0\0\x08\0\0\0\0\0\0\0\0\0EXIF".to_vec();
        webp.extend(len(0).to_le_bytes());
        webp.extend(&exif);
        let riff = u32::try_from(webp.len() - 8).unwrap();
        webp[4..8].copy_from_slice(&riff.to_le_bytes());
        assert_eq!(Orientation::read(&webp), sideways);
    }

    #[test]
    fn damaged_exif_is_upright() {
        let whole = exif(6, false);
        for cut in 0..30 {
            assert_eq!(tag(&whole[..cut]), None, "{cut}");
        }
        assert_eq!(tag(b"II*\0\xFF\xFF\xFF\xFF"), None);
        assert_eq!(Orientation::of_tag(9), Orientation::default());
    }
}
