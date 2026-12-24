//! AVIF: pictures of AV1 in an ISO media file. This finds the picture, puts the cells of a grid
//! together, and adds its alpha.

mod boxes;
mod items;
mod place;

use self::boxes::Reader;
use self::items::{Items, Property};
use crate::{Error, Limits};
use alloc::vec::Vec;
use aurea_video::av1::{Still, decode_still, decode_stills};

/// Whether the file says it is AVIF, first of all or among others.
pub(crate) fn sniff(bytes: &[u8]) -> bool {
    let Ok(Some((b"ftyp", mut brands))) = Reader(bytes).next_box() else {
        return false;
    };
    let is_avif = |brand: &[u8]| matches!(brand, b"avif" | b"avis");
    let major = brands.take(4).is_ok_and(is_avif);
    // after the version of the major one
    major
        || (brands.take(4).is_ok()
            && brands
                .0
                .as_chunks::<4>()
                .0
                .iter()
                .any(|brand| is_avif(brand)))
}

pub(crate) fn decode(
    bytes: &[u8],
    limits: &Limits,
    pixels: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    let file = File {
        bytes,
        items: find_items(bytes)?,
        limits,
    };
    let item = file.items.primary();
    let still = file.still(item)?;
    still.to_rgba(pixels)?;
    if let Some(alpha) = file.items.alpha_of(item) {
        let scaled = file.items.references(b"prem", item).contains(&alpha);
        add_alpha(pixels, &still, &file.still(alpha)?, scaled)?;
    }
    let (width, height) = still.size();
    let mut size = (width as usize, height as usize);
    for property in file.items.properties(item)? {
        if let Property::Place(place) = property {
            size = place.apply(pixels, size)?;
        }
    }
    let side = |len: usize| u32::try_from(len).map_err(|_| Error::TooLarge);
    Ok((side(size.0)?, side(size.1)?))
}

fn find_items(bytes: &[u8]) -> Result<Items<'_>, Error> {
    let mut boxes = Reader(bytes);
    while let Some((kind, content)) = boxes.next_box()? {
        if kind == b"meta" {
            return Items::read(content);
        }
    }
    // only a sequence of pictures
    Err(Error::Unsupported)
}

struct File<'a> {
    bytes: &'a [u8],
    items: Items<'a>,
    limits: &'a Limits,
}

impl File<'_> {
    /// The picture of an item, coded or put together, in the colours the file gives it.
    fn still(&self, item: u32) -> Result<Still, Error> {
        let still = match self.items.kind(item) {
            Some(b"av01") => self.coded(item)?,
            Some(b"grid") => self.grid(item)?,
            Some(_) => return Err(Error::Unsupported),
            None => return Err(Error::Damaged),
        };
        let color = self
            .items
            .properties(item)?
            .into_iter()
            .find_map(|own| match own {
                Property::Color(color) => Some(color),
                _ => None,
            });
        Ok(match color {
            Some(color) => still.with_color(color),
            None => still,
        })
    }

    /// The size a file gives an item.
    fn size(&self, item: u32) -> Result<(u32, u32), Error> {
        let mut properties = self.items.properties(item)?.into_iter();
        let size = properties.find_map(|own| match own {
            Property::Size(width, height) => Some((width, height)),
            _ => None,
        });
        let size = size.ok_or(Error::Damaged)?;
        self.limits.rgba_len(size.0, size.1)?;
        Ok(size)
    }

    fn coded(&self, item: u32) -> Result<Still, Error> {
        let size = self.size(item)?;
        let data = self.items.data(item, self.bytes)?;
        sized(decode_still(&data, self.limits.max_pixels)?, size)
    }

    fn grid(&self, item: u32) -> Result<Still, Error> {
        let data = self.items.data(item, self.bytes)?;
        let mut data = Reader(&data);
        let _version = data.u8()?;
        let wide = data.u8()? & 1 == 1;
        let [rows, columns] = [data.u8()?, data.u8()?].map(|less| usize::from(less) + 1);
        let size = (data.u16_or_u32(wide)?, data.u16_or_u32(wide)?);
        self.limits.rgba_len(size.0, size.1)?;
        let cells = self.items.references(b"dimg", item);
        if cells.len() != rows * columns {
            return Err(Error::Damaged);
        }
        // the last column and row show something, so all cells are not much more than the size
        let needed = |count: usize, part: u32, whole: u32| {
            (count as u64 - 1) * u64::from(part) < u64::from(whole)
        };
        let part = self.size(cells[0])?;
        if !needed(columns, part.0, size.0) || !needed(rows, part.1, size.1) {
            return Err(Error::Damaged);
        }
        let mut data = Vec::with_capacity(cells.len());
        for &cell in cells {
            if self.items.kind(cell) != Some(b"av01") {
                return Err(Error::Unsupported);
            }
            if self.size(cell)? != part {
                return Err(Error::Damaged);
            }
            data.push(self.items.data(cell, self.bytes)?);
        }
        let most = u64::from(part.0) * u64::from(part.1);
        let parts = decode_stills(&data, most.min(self.limits.max_pixels))?;
        let parts = parts.into_iter().map(|still| sized(still, part));
        let parts = parts.collect::<Result<Vec<_>, _>>()?;
        Ok(Still::join(&parts, columns, size)?)
    }
}

/// `still` if it has the size the file gives it.
fn sized(still: Still, size: (u32, u32)) -> Result<Still, Error> {
    if still.size() != size {
        // a layer smaller than the picture, those after it are not read
        return Err(Error::Unsupported);
    }
    Ok(still)
}

/// Takes luma of `alpha` as the alpha of `pixels`. When `scaled` their colours are times it
/// already, which is taken back.
fn add_alpha(pixels: &mut [u8], still: &Still, alpha: &Still, scaled: bool) -> Result<(), Error> {
    if alpha.size() != still.size() {
        return Err(Error::Damaged);
    }
    let unit = 1 << (alpha.depth() - 8);
    let (none, range) = if alpha.color().full_range {
        (0, 256 * unit - 1)
    } else {
        (16 * unit, 219 * unit)
    };
    let pixels = pixels.as_chunks_mut::<4>().0;
    for (pixel, &sample) in pixels.iter_mut().zip(alpha.rows(0).flatten()) {
        let over = u32::from(sample).saturating_sub(none).min(range);
        // at most 255
        #[allow(clippy::cast_possible_truncation)]
        let part = |value: u32, of: u32| ((value * 255 + of / 2) / of).min(255) as u8;
        let alpha = part(over, range);
        if scaled && alpha > 0 {
            for color in &mut pixel[..3] {
                *color = part((*color).into(), alpha.into());
            }
        }
        pixel[3] = alpha;
    }
    Ok(())
}
