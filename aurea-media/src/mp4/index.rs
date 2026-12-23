//! The index that some files have before their fragments, for loading just some of them.

use alloc::vec::Vec;

use super::boxes::{header, pair, u16_at, u32_at, u64_at};
use crate::Error;
use crate::clock::time_of;
use crate::load::Indexed;

/// When the fragments play that the `sidx` box in `bytes` tells, and where they are. `bytes` are
/// at `at` in the file.
pub(crate) fn read_index(bytes: &[u8], at: u64) -> Result<Vec<Indexed>, Error> {
    let mut rest = bytes;
    let mut at = at;
    let data = loop {
        let (name, used, len) = header(rest).ok_or(Error::Damaged)?;
        let len = len.unwrap_or(rest.len() as u64);
        let size = usize::try_from(len).map_err(|_| Error::Damaged)?;
        let (whole, after) = rest.split_at_checked(size).ok_or(Error::Damaged)?;
        at = at.checked_add(len).ok_or(Error::Damaged)?;
        rest = after;
        if &name == b"sidx" {
            break &whole[used..];
        }
    };
    read_parts(data, at).ok_or(Error::Damaged)
}

/// `at` is where the box ends. It gives those before the first that is an index of more.
fn read_parts(data: &[u8], at: u64) -> Option<Vec<Indexed>> {
    let rate = u32_at(data, 8).filter(|rate| *rate > 0)?;
    let is_long = *data.first()? > 0;
    let (mut time, first, table) = if is_long {
        (u64_at(data, 12)?, u64_at(data, 20)?, 28)
    } else {
        (u32_at(data, 12)?.into(), u32_at(data, 16)?.into(), 20)
    };
    let mut at = at.checked_add(first)?;
    let count = u16_at(data, table + 2)?;
    let (entries, _) = data.get(table + 4..)?.as_chunks::<12>();
    let entries = entries.get(..count.into())?.iter();
    let numbers =
        entries.map(|[a, b, c, d, e, f, g, h, ..]| pair([*a, *b, *c, *d, *e, *f, *g, *h]));
    let mut parts = Vec::new();
    for (len, length) in numbers.take_while(|(len, _)| len >> 31 == 0) {
        let end = time.checked_add(length.into())?;
        let next = at.checked_add(len.into())?;
        parts.push(Indexed {
            time: time_of(time, rate)..time_of(end, rate),
            range: at..next,
        });
        (time, at) = (end, next);
    }
    Some(parts)
}
