//! Decodes PNG, JPEG, GIF, WebP, AVIF, BMP, ICO/CUR and, with the `metafile` feature, WMF and EMF
//! into straight RGBA8 under caps the caller states.
//!
//! [`decode`] reads a still image, [`decode_upright`] also turns a photo as its EXIF data says,
//! [`decode_animation`] reads every frame of a GIF, APNG,
//! animated WebP or AVIF, [`Frames`] reads them one at a time, [`decode_icon_entries`] reads every image of an ICO or CUR, and [`encode_png`]
//! and [`encode_bmp`] write an [`Image`] back out. Set the caps in [`Limits`].
//!
//! Sizes are checked against [`Limits`] before memory is reserved for them, so a file cannot
//! make the decoder allocate more than the caller allowed. The crate is `no_std` and needs `alloc`.

#![no_std]

extern crate alloc;

#[cfg(test)]
extern crate std;

mod anim;
mod avif;
mod bmp;
mod frames;
mod gif;
mod ico;
mod jpeg;
#[cfg(feature = "metafile")]
pub mod metafile;
mod metasniff;
mod orientation;
mod png;
mod turn;
mod webp;

use alloc::vec::Vec;
use aurea_video::Error as Video;
use presso::Error as Compress;

pub use frames::Frames;
pub use ico::IconEntry;
pub use orientation::Orientation;

/// Caps applied before an image is decoded. The default allows a 32 MiB file, sides up to 16384
/// pixels, and 16384 x 16384 pixels, which is 1 GiB of RGBA8. An animation may also hold 4096
/// frames and 1 GiB of RGBA8 across them. A metafile may touch 2^32 pixels in drawing.
///
/// ```
/// use aurea_image::Limits;
///
/// // Refuse anything over 4096 pixels a side, keep the other defaults.
/// let limits = Limits::default().max_side(4096);
/// assert_eq!(limits.max_side, 4096);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// Longest encoded file accepted, in bytes.
    pub max_bytes: usize,
    /// Largest width or height accepted, in pixels.
    pub max_side: u32,
    /// Largest width times height accepted.
    pub max_pixels: u64,
    /// Most frames an animation may hold, and most images an ICO or CUR may hold.
    pub max_frames: usize,
    /// Most RGBA8 bytes an animation may hold across all its frames, and [`decode_icon_entries`]
    /// across all images.
    pub max_total_bytes: usize,
    /// Most pixels a metafile may touch when it is drawn, summed over its fills, strokes and
    /// bitmaps. A file that asks for more ends with [`Error::TooLarge`].
    pub max_work: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_bytes: 32 * 1024 * 1024,
            max_side: 16_384,
            max_pixels: 16_384 * 16_384,
            max_frames: 4096,
            max_total_bytes: 1024 * 1024 * 1024,
            max_work: 1 << 32,
        }
    }
}

impl Limits {
    /// Sets the longest encoded file accepted, in bytes.
    #[must_use]
    pub const fn max_bytes(mut self, bytes: usize) -> Self {
        self.max_bytes = bytes;
        self
    }

    /// Sets the largest width or height accepted, in pixels.
    #[must_use]
    pub const fn max_side(mut self, side: u32) -> Self {
        self.max_side = side;
        self
    }

    /// Sets the largest width times height accepted.
    #[must_use]
    pub const fn max_pixels(mut self, pixels: u64) -> Self {
        self.max_pixels = pixels;
        self
    }

    /// Sets the most frames an animation, or images an ICO or CUR, may hold.
    #[must_use]
    pub const fn max_frames(mut self, frames: usize) -> Self {
        self.max_frames = frames;
        self
    }

    /// Sets the most RGBA8 bytes an animation or icon may hold across its images.
    #[must_use]
    pub const fn max_total_bytes(mut self, bytes: usize) -> Self {
        self.max_total_bytes = bytes;
        self
    }

    /// Sets the most pixels a metafile may touch when it is drawn.
    #[must_use]
    pub const fn max_work(mut self, work: u64) -> Self {
        self.max_work = work;
        self
    }

    /// Checks a `width` by `height` image against the caps and returns its RGBA8 size.
    fn rgba_len(&self, width: u32, height: u32) -> Result<usize, Error> {
        if width == 0 || height == 0 {
            return Err(Error::Damaged);
        }
        if width > self.max_side || height > self.max_side {
            return Err(Error::TooLarge);
        }
        let pixels = u64::from(width) * u64::from(height);
        if pixels > self.max_pixels {
            return Err(Error::TooLarge);
        }
        pixels
            .checked_mul(4)
            .and_then(|bytes| usize::try_from(bytes).ok())
            .ok_or(Error::TooLarge)
    }
}

/// A vector of `n` copies of `fill`, or `TooLarge` when the memory is not there.
pub(crate) fn filled<T: Clone>(n: usize, fill: T) -> Result<Vec<T>, Error> {
    let mut out = Vec::new();
    out.try_reserve_exact(n).map_err(|_| Error::TooLarge)?;
    out.resize(n, fill);
    Ok(out)
}

/// A copy of `pixels`, or `TooLarge` when the memory is not there.
pub(crate) fn copied(pixels: &[u8]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    out.try_reserve_exact(pixels.len())
        .map_err(|_| Error::TooLarge)?;
    out.extend_from_slice(pixels);
    Ok(out)
}

/// Why an image was not decoded.
///
/// ```
/// use aurea_image::{decode, Error, Limits};
///
/// assert_eq!(decode(b"hello", &Limits::default()), Err(Error::NotAnImage));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// Larger than the [`Limits`] allow, or its pixels could not be allocated. An animation over
    /// [`Limits::max_total_bytes`] also gives this.
    TooLarge,
    /// An animation with more frames, or an ICO or CUR with more images, than
    /// [`Limits::max_frames`] allows. [`decode`] and [`decode_into`] give this for an ICO or CUR.
    TooManyFrames,
    /// Not a PNG, JPEG, GIF, WebP, AVIF, BMP or ICO/CUR file.
    NotAnImage,
    /// A valid image in a feature this decoder does not read, such as arithmetic-coded or lossless
    /// JPEG.
    Unsupported,
    /// Truncated, internally inconsistent, or with a zero width or height.
    Damaged,
}

impl From<Compress> for Error {
    fn from(error: Compress) -> Self {
        match error {
            Compress::Unsupported => Self::Unsupported,
            Compress::TooLarge => Self::TooLarge,
            // a kind added later reads as damaged input
            _ => Self::Damaged,
        }
    }
}

impl From<Video> for Error {
    fn from(error: Video) -> Self {
        match error {
            Video::Unsupported => Self::Unsupported,
            Video::TooLarge => Self::TooLarge,
            // a kind added later reads as damaged input
            _ => Self::Damaged,
        }
    }
}

/// A decoded image: `width * height` pixels, four bytes each, top row first, straight alpha.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Image {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Pixel data as R, G, B, A bytes, `width * height * 4` long.
    pub pixels: Vec<u8>,
}

impl Image {
    /// An image `(width, height)` pixels large from RGBA bytes, `width * height * 4` of them.
    pub fn new((width, height): (u32, u32), pixels: Vec<u8>) -> Self {
        Self {
            width,
            height,
            pixels,
        }
    }
}

impl Frame {
    /// A frame showing `image` for `delay_ms` milliseconds.
    pub fn new(image: Image, delay_ms: u32) -> Self {
        Self { image, delay_ms }
    }
}

/// One frame of an animation: the full canvas after the frame is drawn, and how long it stays.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Frame {
    /// The canvas as shown for this frame, the size of the logical screen.
    pub image: Image,
    /// How long the frame stays on screen, in milliseconds. GIF stores hundredths of a second,
    /// so this is a multiple of 10 there. Zero when the file gives no delay.
    pub delay_ms: u32,
}

/// Every frame of an animated file, in display order.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Animation {
    /// Frames in display order. A still image is one frame with a delay of zero.
    pub frames: Vec<Frame>,
    /// Times the animation repeats after its first play, from the GIF NETSCAPE2.0 (or ANIMEXTS1.0)
    /// extension, the APNG `acTL` play count, the WebP `ANIM` loop count or the AVIF edit list. `Some(0)` loops
    /// forever. `None` means the file plays once.
    pub loop_count: Option<u16>,
}

/// The encoding of a file, told apart by its leading bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Format {
    /// Portable Network Graphics, every colour type and bit depth. [`decode`] reads the default
    /// image of an animated PNG (APNG); [`decode_animation`] reads all its frames.
    Png,
    /// JPEG. Baseline or progressive Huffman coding only.
    Jpeg,
    /// Graphics Interchange Format. [`decode`] reads the first frame; [`decode_animation`]
    /// reads all.
    Gif,
    /// WebP: lossless (VP8L) or lossy (VP8) with optional alpha. [`decode`] reads the first frame
    /// of an animation; [`decode_animation`] reads all.
    WebP,
    /// AVIF: 8, 10 and 12 bits, grids and alpha. [`decode`] reads the still image, turned and cut as
    /// the file asks, or the first frame when there is only an animation; [`decode_animation`]
    /// reads all. HDR is not mapped to what a screen shows.
    Avif,
    /// Windows or OS/2 bitmap: palette, 16, 24 and 32-bit, bit masks, RLE8 and RLE4. [`encode_bmp`]
    /// writes it.
    Bmp,
    /// Windows icon or cursor (ICO and CUR). [`decode`] reads the largest image;
    /// [`decode_icon_entries`] reads all.
    Ico,
    /// Windows Metafile, plain or placeable. Drawn when the `metafile` feature is on, at its
    /// natural size by [`decode`]; otherwise [`decode`] gives [`Error::Unsupported`].
    Wmf,
    /// Enhanced Metafile, read like [`Format::Wmf`].
    Emf,
}

/// The format `bytes` starts with, or `None` when it starts with none of them.
///
/// Only the first 22 bytes are read, or the first box of an AVIF, so a damaged file still sniffs by
/// its signature. An ICO or CUR is told apart by a sane directory, since its signature is only six
/// bytes.
///
/// ```
/// use aurea_image::{sniff, Format};
///
/// assert_eq!(sniff(b"GIF89a\x01\x00"), Some(Format::Gif));
/// assert_eq!(sniff(b"hello"), None);
/// ```
#[must_use]
pub fn sniff(bytes: &[u8]) -> Option<Format> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(Format::Png)
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        Some(Format::Jpeg)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(Format::Gif)
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some(Format::WebP)
    } else if avif::sniff(bytes) {
        Some(Format::Avif)
    } else if bmp::sniff(bytes) {
        Some(Format::Bmp)
    } else if ico::sniff(bytes) {
        Some(Format::Ico)
    } else {
        metasniff::sniff(bytes)
    }
}

/// Encodes `image` as a 32-bit BMP: a V4 header, `BI_BITFIELDS` masks with alpha, rows bottom
/// first. Gives [`Error::Damaged`] when a side is zero or `pixels` is not `width * height * 4`
/// bytes, and [`Error::TooLarge`] past what a BMP can hold. An image whose alpha is zero
/// everywhere reads back opaque.
///
/// ```
/// use aurea_image::{decode, encode_bmp, Image, Limits};
///
/// let image = Image::new((1, 1), vec![0, 0, 255, 128]);
/// let bmp = encode_bmp(&image).unwrap();
/// assert_eq!(decode(&bmp, &Limits::default()).unwrap(), image);
/// ```
pub fn encode_bmp(image: &Image) -> Result<Vec<u8>, Error> {
    bmp::encode(image)
}

/// Decodes every image of an ICO or CUR in file order, each a PNG or a DIB with its AND mask
/// applied. Gives [`Error::TooManyFrames`] past [`Limits::max_frames`] entries and
/// [`Error::TooLarge`] past [`Limits::max_total_bytes`] of RGBA8 across them, and
/// [`Error::NotAnImage`] for any other file.
///
/// ```
/// use aurea_image::{decode_icon_entries, Error, Limits};
///
/// assert_eq!(
///     decode_icon_entries(b"GIF89a", &Limits::default()),
///     Err(Error::NotAnImage)
/// );
/// ```
pub fn decode_icon_entries(bytes: &[u8], limits: &Limits) -> Result<Vec<IconEntry>, Error> {
    if bytes.len() > limits.max_bytes {
        return Err(Error::TooLarge);
    }
    ico::decode_entries(bytes, limits)
}

/// Encodes `image` as an 8-bit RGBA PNG: each row filtered, then deflated, so the file is usually
/// much smaller than the pixels. Gives [`Error::Damaged`] when a side is zero or `pixels` is not
/// `width * height * 4` bytes.
///
/// ```
/// use aurea_image::{encode_png, Image};
///
/// let image = Image::new((1, 1), vec![0, 0, 255, 255]);
/// let png = encode_png(&image).unwrap();
/// assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
/// ```
pub fn encode_png(image: &Image) -> Result<Vec<u8>, Error> {
    png::encode(image)
}

/// Decodes `bytes` into a new [`Image`]. For a GIF or animated WebP this is the first frame, and
/// for an APNG or animated AVIF the default image. The frames after it are not read, so damage there shows only in
/// [`decode_animation`].
///
/// Errors are the same as [`decode_into`].
///
/// ```
/// use aurea_image::{decode, encode_png, Image, Limits};
///
/// let image = Image::new((2, 1), vec![255, 0, 0, 255, 0, 0, 255, 128]);
/// let png = encode_png(&image).unwrap();
/// let back = decode(&png, &Limits::default()).unwrap();
/// assert_eq!(back, image);
/// ```
pub fn decode(bytes: &[u8], limits: &Limits) -> Result<Image, Error> {
    let mut pixels = Vec::new();
    let (width, height) = decode_into(bytes, limits, &mut pixels)?;
    Ok(Image {
        width,
        height,
        pixels,
    })
}

/// [`decode`] for PNG alone, so an app that reads nothing else does not carry the other decoders.
/// Gives [`Error::NotAnImage`] for any other format.
///
/// ```
/// use aurea_image::{decode_png, encode_png, Error, Image, Limits};
///
/// let image = Image::new((1, 1), vec![0, 0, 255, 255]);
/// let png = encode_png(&image).unwrap();
/// assert_eq!(decode_png(&png, &Limits::default()).unwrap(), image);
/// assert_eq!(decode_png(b"GIF89a", &Limits::default()), Err(Error::NotAnImage));
/// ```
pub fn decode_png(bytes: &[u8], limits: &Limits) -> Result<Image, Error> {
    let mut pixels = Vec::new();
    let (width, height) = decode_png_into(bytes, limits, &mut pixels)?;
    Ok(Image {
        width,
        height,
        pixels,
    })
}

/// [`decode_into`] for PNG alone, as [`decode_png`].
pub fn decode_png_into(
    bytes: &[u8],
    limits: &Limits,
    pixels: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    if bytes.len() > limits.max_bytes {
        return Err(Error::TooLarge);
    }
    if sniff(bytes) != Some(Format::Png) {
        return Err(Error::NotAnImage);
    }
    png::decode(bytes, limits, pixels)
}

/// Decodes `bytes` like [`decode`], then turns the image as the [`Orientation`] in its EXIF data
/// says. For photos from a phone or camera.
///
/// Errors are the same as [`decode_into`].
///
/// ```
/// use aurea_image::{decode_upright, encode_png, Image, Limits};
///
/// // no EXIF data, so it stays as it is
/// let image = Image::new((2, 1), vec![255, 0, 0, 255, 0, 0, 255, 128]);
/// let png = encode_png(&image).unwrap();
/// assert_eq!(decode_upright(&png, &Limits::default()).unwrap(), image);
/// ```
pub fn decode_upright(bytes: &[u8], limits: &Limits) -> Result<Image, Error> {
    let mut image = decode(bytes, limits)?;
    Orientation::read(bytes).apply(&mut image)?;
    Ok(image)
}

/// Decodes `bytes` into `pixels`, reusing its allocation when it is large enough. A WMF, an EMF and
/// an animated WebP are drawn into a new allocation that replaces it. Returns the width and height
/// in pixels. On error `pixels` holds unspecified contents.
///
/// Use it to decode many images into one buffer.
///
/// ```
/// use aurea_image::{decode_into, encode_png, Image, Limits};
///
/// let limits = Limits::default();
/// let mut pixels = Vec::new();
/// for colour in [[255, 0, 0, 255], [0, 0, 255, 255]] {
///     let image = Image::new((1, 1), colour.to_vec());
///     let png = encode_png(&image).unwrap();
///     let size = decode_into(&png, &limits, &mut pixels).unwrap();
///     assert_eq!(size, (1, 1));
///     assert_eq!(pixels, colour);
/// }
/// ```
pub fn decode_into(
    bytes: &[u8],
    limits: &Limits,
    pixels: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    if bytes.len() > limits.max_bytes {
        return Err(Error::TooLarge);
    }
    match sniff(bytes).ok_or(Error::NotAnImage)? {
        Format::Png => png::decode(bytes, limits, pixels),
        Format::Jpeg => jpeg::decode(bytes, limits, pixels),
        Format::Gif => gif::decode(bytes, limits, pixels),
        Format::WebP => webp::decode(bytes, limits, pixels),
        Format::Avif => avif::decode(bytes, limits, pixels),
        Format::Bmp => bmp::decode(bytes, limits, pixels),
        Format::Ico => ico::decode(bytes, limits, pixels),
        Format::Wmf | Format::Emf => decode_metafile_into(bytes, limits, pixels),
    }
}

/// Decodes every frame of `bytes`. A GIF, APNG, animated WebP or AVIF gives one [`Frame`] for each
/// frame in the file, the whole canvas after blending and disposal. A still image is one frame
/// with a delay of zero. A frame that clears its area leaves it transparent black, not the
/// file's background colour. An APNG's default image is skipped when it is not its first frame.
///
/// [`Frames`] gives them one at a time instead, for a file whose frames together take too much
/// memory.
///
/// ```
/// use aurea_image::{decode_animation, Limits};
///
/// // A 1x1 GIF with one frame and no loop extension.
/// const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\xff\xff\xff\x00\x00\x00\
///     !\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";
///
/// let animation = decode_animation(GIF, &Limits::default()).unwrap();
/// assert_eq!(animation.frames.len(), 1);
/// assert_eq!(animation.frames[0].image.pixels, [0, 0, 0, 0]);
/// assert_eq!(animation.loop_count, None);
/// ```
pub fn decode_animation(bytes: &[u8], limits: &Limits) -> Result<Animation, Error> {
    let mut reader = Frames::new(bytes, limits)?;
    let mut frames = Vec::new();
    let mut held = 0usize;
    for frame in &mut reader {
        let frame: Frame = frame?;
        held = held.saturating_add(frame.image.pixels.len());
        if held > limits.max_total_bytes {
            return Err(Error::TooLarge);
        }
        frames.push(frame);
    }
    Ok(Animation {
        frames,
        loop_count: reader.loop_count(),
    })
}

#[cfg(feature = "metafile")]
fn decode_metafile_into(
    bytes: &[u8],
    limits: &Limits,
    pixels: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    metafile::decode_into(bytes, limits, pixels)
}

#[cfg(not(feature = "metafile"))]
fn decode_metafile_into(
    _bytes: &[u8],
    _limits: &Limits,
    _pixels: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    Err(Error::Unsupported)
}
