//! Icon files for each platform, made from one square master picture.

use aurea_image::{Image as Pixels, Limits, decode, encode_png};
use std::error::Error;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// A picture as straight-alpha RGBA: `width * height * 4` bytes, rows top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// Pixels per row.
    pub width: u32,
    /// Rows.
    pub height: u32,
    /// Red, green, blue and alpha of each pixel.
    pub rgba: Vec<u8>,
}

const ICO_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];
/// The entries `iconutil -c icns` writes, in its order: 16 and 32 as ARGB, the rest PNG, the @2x
/// sizes in `ic10` to `ic14`.
const ICNS_TYPES: [(&[u8; 4], u32); 10] = [
    (b"ic04", 16),
    (b"ic05", 32),
    (b"ic07", 128),
    (b"ic08", 256),
    (b"ic09", 512),
    (b"ic10", 1024),
    (b"ic11", 32),
    (b"ic12", 64),
    (b"ic13", 256),
    (b"ic14", 512),
];
/// The entries [`argb`] holds; PNG in the small ones is unpacked wrong by `iconutil`.
const ICNS_ARGB: [&[u8; 4]; 2] = [b"ic04", b"ic05"];
const ANDROID: [(&str, u32); 5] = [
    ("mdpi", 48),
    ("hdpi", 72),
    ("xhdpi", 96),
    ("xxhdpi", 144),
    ("xxxhdpi", 192),
];
const CONTENTS_JSON: &str = r#"{
  "images" : [
    {
      "filename" : "AppIcon.png",
      "idiom" : "universal",
      "platform" : "ios",
      "size" : "1024x1024"
    }
  ],
  "info" : {
    "author" : "xcode",
    "version" : 1
  }
}
"#;

/// The file a master icon at `path` is read from: `path`, or `path` with a `.png` extension if
/// there is no file at `path`.
pub fn master_file(path: &Path) -> PathBuf {
    if path.exists() {
        path.to_path_buf()
    } else {
        path.with_extension("png")
    }
}

/// The master icon at [`master_file`] of `path`. Errors unless the picture is square. Any PNG, JPEG, GIF or WebP works, made RGBA, opaque when
/// it has no alpha.
///
/// ```no_run
/// use aurea_build::icons;
/// use std::path::Path;
///
/// let master = icons::load_master(Path::new("icon.png")).unwrap();
/// assert_eq!(master.width, master.height);
/// ```
pub fn load_master(path: &Path) -> io::Result<Image> {
    let bytes = fs::read(master_file(path))?;
    let image = decode(&bytes, &Limits::default()).map_err(|e| invalid(format!("{e:?}")))?;
    if image.width != image.height {
        return Err(invalid("master icon is not square"));
    }
    Ok(Image {
        width: image.width,
        height: image.height,
        rgba: image.pixels,
    })
}

/// `image` box-filtered to `size` by `size` pixels, averaged in premultiplied alpha. Enlarging
/// repeats pixels at the edges of the source pixels they cover.
///
/// ```
/// use aurea_build::icons::{Image, resize};
///
/// let red = Image { width: 2, height: 2, rgba: [255, 0, 0, 255].repeat(4) };
/// let small = resize(&red, 1);
/// assert_eq!((small.width, small.height), (1, 1));
/// assert_eq!(small.rgba, [255, 0, 0, 255]);
/// ```
pub fn resize(image: &Image, size: u32) -> Image {
    let dst = u64::from(size);
    if image.width == 0 || image.height == 0 {
        return Image {
            width: size,
            height: size,
            rgba: vec![0; to_usize(dst * dst * 4)],
        };
    }
    let (sw, sh) = (u64::from(image.width), u64::from(image.height));
    let total = sw * sh;
    let stride = to_usize(sw) * 4;
    let xs = spans(sw, dst);
    let mut rgba = Vec::with_capacity(to_usize(dst * dst * 4));
    for rows in spans(sh, dst) {
        for cols in &xs {
            let mut color = [0u64; 3];
            let mut alpha = 0u64;
            for (sy, wy) in &rows {
                for (sx, wx) in cols {
                    let weight = wx * wy;
                    let index = sy * stride + sx * 4;
                    let p = &image.rgba[index..index + 4];
                    let a = u64::from(p[3]) * weight;
                    alpha += a;
                    for (acc, &c) in color.iter_mut().zip(p) {
                        *acc += u64::from(c) * a;
                    }
                }
            }
            rgba.extend(color.map(|c| unmultiply(c, alpha)));
            rgba.push(u8_of((alpha + total / 2) / total));
        }
    }
    Image {
        width: size,
        height: size,
        rgba,
    }
}

/// `image` as a PNG file. Empty if `rgba` does not hold `width * height` pixels.
///
/// ```
/// use aurea_build::icons::{Image, png};
///
/// let red = Image { width: 2, height: 2, rgba: [255, 0, 0, 255].repeat(4) };
/// assert_eq!(&png(&red)[1..4], b"PNG");
/// let short = Image { width: 2, height: 2, rgba: vec![0; 3] };
/// assert!(png(&short).is_empty());
/// ```
pub fn png(image: &Image) -> Vec<u8> {
    encode_png(&Pixels {
        width: image.width,
        height: image.height,
        pixels: image.rgba.clone(),
    })
    .unwrap_or_default()
}

/// `image` as a Windows `.ico`, with a PNG entry for each of 16, 20, 24, 32, 40, 48, 64 and 256
/// pixels.
///
/// ```
/// use aurea_build::icons::{Image, ico};
///
/// let red = Image { width: 2, height: 2, rgba: [255, 0, 0, 255].repeat(4) };
/// let file = ico(&red);
/// assert_eq!(&file[..4], &[0, 0, 1, 0]);
/// assert_eq!(u16::from_le_bytes([file[4], file[5]]), 8);
/// ```
pub fn ico(image: &Image) -> Vec<u8> {
    let entries: Vec<(u32, Vec<u8>)> = ICO_SIZES
        .iter()
        .map(|&size| (size, png(&resize(image, size))))
        .collect();
    let mut out = vec![0, 0, 1, 0];
    out.extend(u16_of(entries.len()).to_le_bytes());
    let mut offset = 6 + 16 * entries.len();
    for (size, data) in &entries {
        let dim = if *size == 256 {
            0
        } else {
            u8_of(u64::from(*size))
        };
        out.extend([dim, dim, 0, 0]);
        out.extend(1u16.to_le_bytes());
        out.extend(32u16.to_le_bytes());
        out.extend(u32_of(data.len()).to_le_bytes());
        out.extend(u32_of(offset).to_le_bytes());
        offset += data.len();
    }
    for (_, data) in entries {
        out.extend(data);
    }
    out
}

/// `image` as a macOS `.icns` with the entries Apple's `iconutil` writes: 16 to 1024 pixels at 1x
/// and @2x.
///
/// ```
/// use aurea_build::icons::{Image, icns};
///
/// let red = Image { width: 2, height: 2, rgba: [255, 0, 0, 255].repeat(4) };
/// let file = icns(&red);
/// assert_eq!(&file[..4], b"icns");
/// ```
pub fn icns(image: &Image) -> Vec<u8> {
    let mut body = Vec::new();
    for (kind, size) in ICNS_TYPES {
        let small = resize(image, size);
        let data = if ICNS_ARGB.contains(&kind) {
            argb(&small)
        } else {
            png(&small)
        };
        body.extend_from_slice(kind);
        body.extend(u32_of(data.len() + 8).to_be_bytes());
        body.extend(data);
    }
    let mut out = b"icns".to_vec();
    out.extend(u32_of(body.len() + 8).to_be_bytes());
    out.extend(body);
    out
}

/// Writes `image` as `mipmap-*/ic_launcher.png` in the Android resource folder `res_dir`, at 48
/// pixels for `mdpi` up to 192 for `xxxhdpi`.
///
/// ```no_run
/// use aurea_build::icons;
/// use std::path::Path;
///
/// let master = icons::load_master(Path::new("icon.png")).unwrap();
/// icons::android(&master, Path::new("app/src/main/res")).unwrap();
/// ```
pub fn android(image: &Image, res_dir: &Path) -> io::Result<()> {
    for (density, size) in ANDROID {
        let dir = res_dir.join(format!("mipmap-{density}"));
        fs::create_dir_all(&dir)?;
        write_if_changed(&dir.join("ic_launcher.png"), &png(&resize(image, size)))?;
    }
    Ok(())
}

/// Writes `image` at 1024 pixels as `AppIcon.png`, with its `Contents.json`, in `appiconset_dir`.
///
/// ```no_run
/// use aurea_build::icons;
/// use std::path::Path;
///
/// let master = icons::load_master(Path::new("icon.png")).unwrap();
/// icons::ios(&master, Path::new("App/Assets.xcassets/AppIcon.appiconset")).unwrap();
/// ```
pub fn ios(image: &Image, appiconset_dir: &Path) -> io::Result<()> {
    fs::create_dir_all(appiconset_dir)?;
    write_if_changed(
        &appiconset_dir.join("AppIcon.png"),
        &png(&resize(image, 1024)),
    )?;
    write_if_changed(
        &appiconset_dir.join("Contents.json"),
        CONTENTS_JSON.as_bytes(),
    )
}

/// Writes `bytes` to `path` unless the file already holds them, so build tools see no change.
fn write_if_changed(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    fs::write(path, bytes)
}

fn invalid<E: Into<Box<dyn Error + Send + Sync>>>(error: E) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

/// For each of `dst` output pixels, the source pixels it covers and how much of each, in units of
/// 1/`dst` source pixel, so the overlaps of one output pixel sum to `src`.
fn spans(src: u64, dst: u64) -> Vec<Vec<(usize, u64)>> {
    (0..dst)
        .map(|i| {
            let (start, end) = (i * src, (i + 1) * src);
            (start / dst..=end.saturating_sub(1) / dst)
                .map(|j| {
                    let overlap = end.min((j + 1) * dst) - start.max(j * dst);
                    (to_usize(j), overlap)
                })
                .collect()
        })
        .collect()
}

/// A channel of straight color from its alpha-weighted sum.
fn unmultiply(sum: u64, alpha: u64) -> u8 {
    (sum + alpha / 2).checked_div(alpha).map_or(0, u8_of)
}

fn to_usize(value: u64) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

fn u8_of(value: u64) -> u8 {
    u8::try_from(value).unwrap_or(u8::MAX)
}

fn u16_of(value: usize) -> u16 {
    u16::try_from(value).unwrap_or(u16::MAX)
}

/// An `ARGB` icns entry: the alpha plane, then red, green and blue, each run-length packed.
fn argb(image: &Image) -> Vec<u8> {
    let mut out = b"ARGB".to_vec();
    let mut plane = Vec::with_capacity(image.rgba.len() / 4);
    for channel in [3, 0, 1, 2] {
        plane.clear();
        plane.extend(image.rgba.iter().skip(channel).step_by(4));
        pack(&plane, &mut out);
    }
    out
}

/// icns run-length packing: a byte under 0x80 is followed by that many plus one bytes as they are,
/// one from 0x80 by one byte repeated that many minus 0x80 plus 3 times.
// runs are at most 130 bytes and literals 128, so the counts fit a byte
#[allow(clippy::cast_possible_truncation)]
fn pack(bytes: &[u8], out: &mut Vec<u8>) {
    let run_at = |i: usize| {
        let b = bytes[i];
        bytes[i..].iter().take(130).take_while(|&&c| c == b).count()
    };
    let mut i = 0;
    while i < bytes.len() {
        let run = run_at(i);
        if run >= 3 {
            out.extend([(run - 3 + 0x80) as u8, bytes[i]]);
            i += run;
            continue;
        }
        let start = i;
        while i < bytes.len() && i - start < 128 && (i == start || run_at(i) < 3) {
            i += 1;
        }
        out.push((i - start - 1) as u8);
        out.extend(&bytes[start..i]);
    }
}

fn u32_of(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::iter::repeat_n;
    use std::process;

    fn solid(size: u32, pixel: [u8; 4]) -> Image {
        Image {
            width: size,
            height: size,
            rgba: pixel.repeat(to_usize(u64::from(size * size))),
        }
    }

    fn decode(data: &[u8]) -> Option<Image> {
        let image = super::decode(data, &Limits::default()).ok()?;
        Some(Image {
            width: image.width,
            height: image.height,
            rgba: image.pixels,
        })
    }

    fn be32(b: &[u8]) -> usize {
        to_usize(u64::from(u32::from_be_bytes([b[0], b[1], b[2], b[3]])))
    }

    fn le32(b: &[u8]) -> usize {
        to_usize(u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]])))
    }

    #[test]
    fn resize_keeps_a_solid_color() {
        let pixel = [10, 20, 30, 128];
        let down = resize(&solid(64, pixel), 16);
        let up = resize(&solid(64, pixel), 100);
        assert_eq!((down.width, down.height), (16, 16));
        assert!(down.rgba.as_chunks::<4>().0.iter().all(|p| *p == pixel));
        assert!(up.rgba.as_chunks::<4>().0.iter().all(|p| *p == pixel));
    }

    #[test]
    fn ico_has_a_png_entry_per_size() {
        let data = ico(&solid(64, [1, 2, 3, 255]));
        assert_eq!(&data[..4], &[0, 0, 1, 0]);
        let count = usize::from(u16::from_le_bytes([data[4], data[5]]));
        assert_eq!(count, ICO_SIZES.len());
        for (i, &size) in ICO_SIZES.iter().enumerate() {
            let entry = &data[6 + 16 * i..][..16];
            let dim = if entry[0] == 0 {
                256
            } else {
                u32::from(entry[0])
            };
            assert_eq!(dim, size);
            let (len, offset) = (le32(&entry[8..]), le32(&entry[12..]));
            let decoded = decode(&data[offset..offset + len]);
            assert_eq!(decoded.map(|i| i.width), Some(size));
        }
    }

    /// icns run-length unpacking, as Apple's readers do it.
    fn unpack(mut packed: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        while let [head, rest @ ..] = packed {
            if *head < 0x80 {
                let n = usize::from(*head) + 1;
                out.extend(&rest[..n]);
                packed = &rest[n..];
            } else {
                out.extend(repeat_n(rest[0], usize::from(*head) - 0x80 + 3));
                packed = &rest[1..];
            }
        }
        out
    }

    #[test]
    fn packing_unpacks_to_the_same_bytes() {
        let mut bytes: Vec<u8> = (0..400u32).map(|i| (i * 7 % 13) as u8).collect();
        bytes.extend([9; 300]);
        bytes.extend([1, 1, 2, 2, 3, 3, 3]);
        for len in [0, 1, 2, 3, 129, 130, 131, bytes.len()] {
            let mut packed = Vec::new();
            pack(&bytes[..len], &mut packed);
            assert_eq!(unpack(&packed), &bytes[..len]);
        }
    }

    #[test]
    fn icns_length_matches_the_bytes() {
        let data = icns(&solid(64, [1, 2, 3, 255]));
        assert_eq!(&data[..4], b"icns");
        assert_eq!(be32(&data[4..]), data.len());
        let mut at = 8;
        for (kind, size) in ICNS_TYPES {
            assert_eq!(&data[at..at + 4], kind);
            let len = be32(&data[at + 4..]);
            let entry = &data[at + 8..at + len];
            if ICNS_ARGB.contains(&kind) {
                // alpha, red, green, blue planes
                let pixels = (size * size) as usize;
                let planes = [255, 1, 2, 3].map(|c| vec![c; pixels]).concat();
                assert_eq!(&entry[..4], b"ARGB");
                assert_eq!(unpack(&entry[4..]), planes);
            } else {
                assert_eq!(decode(entry).map(|i| i.width), Some(size));
            }
            at += len;
        }
        assert_eq!(at, data.len());
    }

    #[test]
    fn png_roundtrips_size_and_pixels() {
        let image = solid(64, [9, 8, 7, 200]);
        assert_eq!(decode(&png(&image)), Some(image));
    }

    #[test]
    fn master_loads_without_extension_and_rejects_rectangles() {
        let dir = env::temp_dir().join(format!("aurea-icons-{}", process::id()));
        fs::create_dir_all(&dir).expect("temp dir");
        fs::write(dir.join("square.png"), png(&solid(64, [5, 5, 5, 255]))).expect("write");
        let wide = Image {
            width: 64,
            height: 32,
            rgba: vec![0; 64 * 32 * 4],
        };
        fs::write(dir.join("wide.png"), png(&wide)).expect("write");
        let loaded = load_master(&dir.join("square")).map(|i| (i.width, i.height));
        assert_eq!(loaded.ok(), Some((64, 64)));
        assert!(load_master(&dir.join("wide")).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
