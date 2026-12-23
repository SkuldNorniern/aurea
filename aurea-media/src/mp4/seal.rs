//! How the packets of a track are encrypted, as ISO/IEC 23001-7 has it.

use alloc::vec::Vec;

use super::boxes::{Boxes, Name, find, find_in, u16_at, u32_at};
use super::codec::inner_boxes;
use super::fragments::{Layout, MAX_SAMPLES};
use crate::seal::{KeyId, Mode, Seal};
use crate::{Error, Track};

/// What a description of packets tells of their encryption.
#[derive(Clone, Debug)]
pub(super) struct Lock {
    pub(super) id: KeyId,
    mode: Mode,
    /// The bytes of a start that each packet has for itself.
    start_len: usize,
    /// The start of the others.
    start: [u8; 16],
}

/// The name that a description would have without encryption.
pub(super) fn plain_name(name: Name, data: &[u8], track: Track) -> Name {
    let is_sealed = matches!(&name, b"encv" | b"enca");
    let inner = inner_boxes(data, track).ok().filter(|_| is_sealed);
    let told = inner.and_then(|inner| find_in(inner, &[b"sinf", b"frma"]));
    told.and_then(|told| told.first_chunk().copied())
        .unwrap_or(name)
}

impl Lock {
    /// For each description of a track, in order. `None` for one that is not encrypted.
    pub(super) fn read_all(track: &[u8], kind: Track) -> Result<Vec<Option<Self>>, Error> {
        let kinds = find_in(track, &[b"mdia", b"minf", b"stbl", b"stsd"]);
        let kinds = kinds.and_then(|kinds| kinds.get(8..)).unwrap_or(&[]);
        let locks = Boxes(kinds).map(|(name, data)| match &name {
            b"encv" | b"enca" => {
                let sealed = find(inner_boxes(data, kind)?, b"sinf").ok_or(Error::Damaged)?;
                Self::read(sealed)
            }
            _ => Ok(None),
        });
        locks.collect()
    }

    fn read(sealed: &[u8]) -> Result<Option<Self>, Error> {
        let scheme = find(sealed, b"schm").and_then(|scheme| scheme.get(4..8));
        let about = find_in(sealed, &[b"schi", b"tenc"]).ok_or(Error::Unsupported)?;
        let (about, rest) = about.split_first_chunk::<24>().ok_or(Error::Damaged)?;
        let [version, _, _, _, _, pattern, is_sealed, start_len, id @ ..] = *about;
        if is_sealed == 0 {
            return Ok(None);
        }
        let mode = match scheme {
            Some(b"cenc") => Mode::Counter,
            Some(b"cbcs") if version > 0 => Mode::Chain {
                sealed: pattern >> 4,
                clear: pattern & 0xF,
            },
            _ => return Err(Error::Unsupported),
        };
        if !matches!(start_len, 0 | 8 | 16) {
            return Err(Error::Damaged);
        }
        let mut start = [0; 16];
        if start_len == 0 {
            let told = rest.split_first();
            let told = told.and_then(|(len, rest)| rest.get(..usize::from(*len)));
            start = padded(told.ok_or(Error::Damaged)?)?;
        }
        Ok(Some(Self {
            id,
            mode,
            start_len: start_len.into(),
            start,
        }))
    }

    /// The seals of `count` packets, from the `senc` of their fragment.
    fn seals(&self, table: Option<&[u8]>, count: usize) -> Result<Vec<Option<Seal>>, Error> {
        let seal = |start, parts| {
            Some(Seal {
                id: self.id,
                mode: self.mode,
                start,
                parts,
            })
        };
        let Some(table) = table else {
            // they all have the same start, or it is told in a way that is not read
            return if self.start_len == 0 {
                Ok((0..count).map(|_| seal(self.start, Vec::new())).collect())
            } else {
                Err(Error::Unsupported)
            };
        };
        let has_parts = u32_at(table, 0).ok_or(Error::Damaged)? & 2 != 0;
        let mut rest = table.get(8..).ok_or(Error::Damaged)?;
        let mut seals = Vec::new();
        for _ in 0..count {
            let start = take(&mut rest, self.start_len)?;
            let start = if start.is_empty() {
                self.start
            } else {
                padded(start)?
            };
            let mut parts = Vec::new();
            if has_parts {
                let count = u16_at(take(&mut rest, 2)?, 0).ok_or(Error::Damaged)?;
                let told = take(&mut rest, usize::from(count) * 6)?.as_chunks::<6>().0;
                let part = |[a, b, c, d, e, f]: &[u8; 6]| {
                    let clear = u16::from_be_bytes([*a, *b]);
                    (clear.into(), u32::from_be_bytes([*c, *d, *e, *f]))
                };
                parts.extend(told.iter().map(part));
            }
            seals.push(seal(start, parts));
        }
        Ok(seals)
    }
}

/// The seals of the packets that `layout` finds in a `moof`, in the same order. Empty when none
/// of `locks` is one.
pub(super) fn read_seals(
    data: &[u8],
    layout: &Layout,
    locks: &[Option<Lock>],
) -> Result<Vec<Option<Seal>>, Error> {
    let mut seals = Vec::new();
    if locks.iter().all(Option::is_none) {
        return Ok(seals);
    }
    for (part, head) in layout.parts(data) {
        // keys that change inside of a fragment
        let mut groups = Boxes(part).filter(|(name, _)| name == b"sbgp");
        if groups.any(|(_, group)| group.get(4..8) == Some(b"seig")) {
            return Err(Error::Unsupported);
        }
        let runs = Boxes(part).filter(|(name, _)| name == b"trun");
        let count = runs.fold(0_usize, |count, (_, run)| {
            count.saturating_add(u32_at(run, 4).unwrap_or(0) as usize)
        });
        if count > MAX_SAMPLES || seals.len() > MAX_SAMPLES {
            return Err(Error::TooLarge);
        }
        let lock = locks.get(layout.description(head)).and_then(Option::as_ref);
        match lock {
            Some(lock) => seals.extend(lock.seals(find(part, b"senc"), count)?),
            None => seals.extend((0..count).map(|_| None)),
        }
    }
    Ok(seals)
}

/// Takes the first `len` bytes off.
fn take<'a>(rest: &mut &'a [u8], len: usize) -> Result<&'a [u8], Error> {
    let (taken, after) = rest.split_at_checked(len).ok_or(Error::Damaged)?;
    *rest = after;
    Ok(taken)
}

/// A start of 8 bytes counts from 0 after them.
fn padded(start: &[u8]) -> Result<[u8; 16], Error> {
    let mut out = [0; 16];
    let place = out.get_mut(..start.len()).ok_or(Error::Damaged)?;
    place.copy_from_slice(start);
    Ok(out)
}
