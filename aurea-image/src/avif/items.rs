//! The `meta` box: what items the file has, where they are, and what is known about them.

use super::boxes::Reader;
use super::place::Place;
use crate::Error;
use alloc::borrow::Cow;
use alloc::vec::Vec;
use aurea_video::av1::Color;

/// Most entries of a list. They are searched from the front, for each item.
const MOST: usize = 1 << 14;

/// What the file says about its items.
#[derive(Default)]
pub(super) struct Items<'a> {
    primary: u32,
    kinds: Vec<(u32, &'a [u8])>,
    locations: Vec<Location>,
    references: Vec<Reference<'a>>,
    properties: Vec<Property<'a>>,
    /// The item, the place of the property counted from 1, and whether it has to be understood.
    associations: Vec<(u32, usize, bool)>,
    /// Data kept in the box itself.
    data: &'a [u8],
}

struct Location {
    item: u32,
    /// Whether it is in [`Items::data`], not in the file.
    inside: bool,
    /// Where the parts start, and their bytes. 0 for all there are.
    parts: Vec<(u64, u64)>,
}

struct Reference<'a> {
    kind: &'a [u8],
    from: u32,
    to: Vec<u32>,
}

#[derive(Clone, Copy)]
pub(super) enum Property<'a> {
    Size(u32, u32),
    Color(Color),
    /// What an auxiliary picture is for.
    Role(&'a [u8]),
    Place(Place),
    /// Which of its layers it is.
    Layer(u16),
    /// The set of layers it is the last of.
    Point(u8),
    /// Known, and nothing to do for.
    Known,
    Unknown,
}

impl<'a> Items<'a> {
    pub(super) fn read(mut meta: Reader<'a>) -> Result<Self, Error> {
        let mut items = Self::default();
        meta.version()?;
        while let Some((kind, mut content)) = meta.next_box()? {
            match kind {
                b"pitm" => {
                    let (version, _) = content.version()?;
                    items.primary = content.u16_or_u32(version > 0)?;
                }
                b"iinf" => items.read_kinds(content)?,
                b"iloc" => items.read_locations(content)?,
                b"iref" => items.read_references(content)?,
                b"iprp" => items.read_properties(content)?,
                b"idat" => items.data = content.0,
                _ => {}
            }
        }
        let most = [
            items.kinds.len(),
            items.locations.len(),
            items.references.len(),
            items.associations.len(),
        ];
        if most.iter().any(|&len| len > MOST) {
            return Err(Error::Unsupported);
        }
        Ok(items)
    }

    fn read_kinds(&mut self, mut content: Reader<'a>) -> Result<(), Error> {
        let (version, _) = content.version()?;
        content.u16_or_u32(version > 0)?;
        while let Some((kind, mut entry)) = content.next_box()? {
            let (version, _) = entry.version()?;
            if kind == b"infe" && version >= 2 {
                let item = entry.u16_or_u32(version > 2)?;
                let _protection = entry.u16()?;
                self.kinds.push((item, entry.take(4)?));
            }
        }
        Ok(())
    }

    fn read_locations(&mut self, mut content: Reader<'a>) -> Result<(), Error> {
        let (version, _) = content.version()?;
        let [sizes, more] = [content.u8()?, content.u8()?].map(usize::from);
        let index = if version > 0 { more & 15 } else { 0 };
        let (offset, length, base) = (sizes >> 4, sizes & 15, more >> 4);
        for _ in 0..content.u16_or_u32(version > 1)? {
            let item = content.u16_or_u32(version > 1)?;
            let method = if version > 0 { content.u16()? & 15 } else { 0 };
            // 0 for this file
            let elsewhere = content.u16()? != 0;
            let base = content.number(base)?;
            let count = content.u16()?;
            if count > 1 && index + offset + length == 0 {
                // many for no bytes at all
                return Err(Error::Damaged);
            }
            let mut parts = Vec::new();
            for _ in 0..count {
                content.take(index)?;
                let start = content.number(offset)?;
                let start = base.checked_add(start).ok_or(Error::Damaged)?;
                parts.push((start, content.number(length)?));
            }
            if method < 2 && !elsewhere {
                self.locations.push(Location {
                    item,
                    inside: method == 1,
                    parts,
                });
            }
        }
        Ok(())
    }

    fn read_references(&mut self, mut content: Reader<'a>) -> Result<(), Error> {
        let (version, _) = content.version()?;
        let wide = version > 0;
        while let Some((kind, mut entry)) = content.next_box()? {
            let from = entry.u16_or_u32(wide)?;
            let count = entry.u16()?;
            let to = (0..count).map(|_| entry.u16_or_u32(wide));
            self.references.push(Reference {
                kind,
                from,
                to: to.collect::<Result<_, _>>()?,
            });
        }
        Ok(())
    }

    fn read_properties(&mut self, mut content: Reader<'a>) -> Result<(), Error> {
        while let Some((kind, mut list)) = content.next_box()? {
            match kind {
                b"ipco" => {
                    while let Some((kind, property)) = list.next_box()? {
                        self.properties.push(Property::read(kind, property)?);
                    }
                }
                b"ipma" => self.read_associations(list)?,
                _ => {}
            }
        }
        Ok(())
    }

    fn read_associations(&mut self, mut content: Reader<'a>) -> Result<(), Error> {
        let (version, flags) = content.version()?;
        let wide = flags & 1 == 1;
        for _ in 0..content.u32()? {
            let item = content.u16_or_u32(version > 0)?;
            for _ in 0..content.u8()? {
                let place = if wide {
                    content.u16()?
                } else {
                    let short = u16::from(content.u8()?);
                    (short & 0x80) << 8 | short & 0x7F
                };
                let property = usize::from(place & 0x7FFF);
                self.associations
                    .push((item, property, place & 0x8000 != 0));
            }
        }
        Ok(())
    }

    pub(super) fn primary(&self) -> u32 {
        self.primary
    }

    pub(super) fn kind(&self, item: u32) -> Option<&'a [u8]> {
        let known = self.kinds.iter().find(|(id, _)| *id == item);
        known.map(|(_, kind)| *kind)
    }

    /// The bytes of an item. `file` is all of the file.
    pub(super) fn data(&self, item: u32, file: &'a [u8]) -> Result<Cow<'a, [u8]>, Error> {
        let location = self.locations.iter().find(|location| location.item == item);
        // kept in a way that is not read, or in another file
        let location = location.ok_or(Error::Unsupported)?;
        let whole = if location.inside { self.data } else { file };
        let part = |&(start, len): &(u64, u64)| {
            let start = usize::try_from(start).map_err(|_| Error::Damaged)?;
            let rest = whole.get(start..).ok_or(Error::Damaged)?;
            match usize::try_from(len).map_err(|_| Error::Damaged)? {
                0 => Ok(rest),
                len => rest.get(..len).ok_or(Error::Damaged),
            }
        };
        if let [only] = &location.parts[..] {
            return part(only).map(Cow::Borrowed);
        }
        let mut data = Vec::new();
        for at in &location.parts {
            let part = part(at)?;
            // parts can lie over each other, all of them are not more than the file
            if part.len() > file.len() - data.len().min(file.len()) {
                return Err(Error::Damaged);
            }
            data.try_reserve(part.len()).map_err(|_| Error::TooLarge)?;
            data.extend_from_slice(part);
        }
        Ok(Cow::Owned(data))
    }

    /// The properties of an item, in order. [`Error::Unsupported`] when it has one that has to be
    /// understood and is not.
    pub(super) fn properties(&self, item: u32) -> Result<Vec<Property<'a>>, Error> {
        let own = self.associations.iter().filter(|(id, ..)| *id == item);
        let known = own.map(|&(_, place, needed)| {
            let property = place.checked_sub(1).and_then(|at| self.properties.get(at));
            match property {
                None | Some(Property::Unknown) if needed => Err(Error::Unsupported),
                property => Ok(property.copied().unwrap_or(Property::Unknown)),
            }
        });
        known.collect()
    }

    /// The items `from` refers to as `kind`.
    pub(super) fn references(&self, kind: &[u8], from: u32) -> &[u32] {
        let found = self
            .references
            .iter()
            .find(|reference| reference.from == from && reference.kind == kind);
        found.map_or(&[], |reference| &reference.to)
    }

    /// The item with the alpha of another.
    pub(super) fn alpha_of(&self, item: u32) -> Option<u32> {
        let has_alpha = |from: u32| {
            let own = self.associations.iter().filter(|(id, ..)| *id == from);
            own.filter_map(|&(_, place, _)| self.properties.get(place.checked_sub(1)?))
                .any(is_alpha)
        };
        self.references
            .iter()
            .filter(|reference| reference.kind == b"auxl" && reference.to.contains(&item))
            .map(|reference| reference.from)
            .find(|&from| has_alpha(from))
    }
}

/// Whether a property tells that a picture is alpha.
pub(super) fn is_alpha(property: &Property<'_>) -> bool {
    const ROLES: [&[u8]; 2] = [
        b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha",
        b"urn:mpeg:hevc:2015:auxid:1",
    ];
    matches!(property, Property::Role(role) if ROLES.contains(role))
}

impl<'a> Property<'a> {
    pub(super) fn read(kind: &[u8], mut content: Reader<'a>) -> Result<Self, Error> {
        Ok(match kind {
            b"ispe" => {
                content.version()?;
                Self::Size(content.u32()?, content.u32()?)
            }
            b"colr" => match content.take(4)? {
                b"nclx" => {
                    let codes = [content.u16()?, content.u16()?, content.u16()?];
                    // those over a byte are not in use, 2 is for unknown
                    let [primaries, transfer, matrix] =
                        codes.map(|code| u8::try_from(code).unwrap_or(2));
                    let mut color = Color::default();
                    color.primaries = primaries;
                    color.transfer = transfer;
                    color.matrix = matrix;
                    color.full_range = content.u8()? & 0x80 != 0;
                    Self::Color(color)
                }
                _ => Self::Known,
            },
            b"auxC" => {
                content.version()?;
                let role = content.0.split(|&byte| byte == 0).next();
                Self::Role(role.unwrap_or_default())
            }
            b"clap" => Self::Place(Place::clean(&mut content)?),
            b"irot" => Self::Place(Place::Turned(content.u8()? & 3)),
            b"imir" => Self::Place(Place::Mirrored {
                across: content.u8()? & 1 == 1,
            }),
            b"lsel" => Self::Layer(content.u16()?),
            b"a1op" => Self::Point(content.u8()?),
            b"av1C" | b"pixi" | b"pasp" | b"a1lx" | b"clli" | b"mdcv" => Self::Known,
            _ => Self::Unknown,
        })
    }
}
