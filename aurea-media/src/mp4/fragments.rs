//! Files in fragments: each has the tables of its own packets, some seconds of all tracks.

use alloc::vec::Vec;
use core::ops::Range;

use super::boxes::{Boxes, HEADER, find, find_in, header, u16_at, u32_at, u64_at};
use super::samples::{Sample, Samples};
use super::{MAX_DESCRIPTION, Movie};
use crate::Error;
use crate::source::{Source, load};

/// The most packets of a track in a fragment.
pub(super) const MAX_SAMPLES: usize = 1 << 20;

/// What holds for a packet that does not tell it.
#[derive(Clone, Copy, Debug, Default)]
struct Defaults {
    length: u32,
    size: u32,
    flags: u32,
}

/// The place of a fragment, and the tick of its first packet.
#[derive(Clone, Copy, Debug)]
struct Place {
    at: u64,
    start: i64,
}

impl Place {
    /// The one after this, which `entry` of a `sidx` is about, `None` when that is another table.
    fn after(self, entry: &[u8]) -> Option<Self> {
        let size = u32_at(entry, 0)?;
        let is_table = size >> 31 == 1;
        (!is_table).then_some(Self {
            at: self.at.checked_add(size.into())?,
            start: self.start.checked_add(u32_at(entry, 4)?.into())?,
        })
    }
}

/// A packet in the table of a fragment, its times in ticks of the track.
#[derive(Clone, Copy, Debug)]
pub(super) struct Packet {
    pub(super) at: u64,
    pub(super) len: u32,
    pub(super) decode: i64,
    pub(super) show: i64,
    pub(super) length: u32,
    pub(super) is_key: bool,
}

/// Takes the packets of a table one by one.
type Take<'a> = &'a mut dyn FnMut(Packet) -> Result<(), Error>;

/// What the tables of fragments need to know of a track.
#[derive(Clone, Copy, Debug)]
pub(super) struct Layout {
    track: u32,
    defaults: Defaults,
    /// The description of packets that do not tell theirs, from 1 on.
    description: u32,
}

/// The fragments of one track.
#[derive(Debug)]
pub(super) struct Fragments {
    layout: Layout,
    /// The packets the description of the file has.
    first: Samples,
    /// The next one.
    next: Place,
    /// Those found so far.
    known: Vec<Place>,
    /// Where to look for more, `None` when all are known.
    unknown: Option<Place>,
}

struct Fragment {
    samples: Samples,
    place: Place,
    after: Place,
}

impl Fragments {
    /// `None` when the file has none. `track` is the data of the track, whose tables gave `first`,
    /// and `rate` its ticks in a second.
    pub(super) fn read(
        source: &mut impl Source,
        movie: &Movie,
        track: &[u8],
        rate: u32,
        first: &Samples,
    ) -> Result<Option<Self>, Error> {
        let Some(layout) = Layout::read(&movie.data, track)? else {
            return Ok(None);
        };
        let next = Place {
            at: movie.end,
            start: first.end,
        };
        let mut fragments = Self {
            layout,
            first: first.clone(),
            next,
            known: Vec::new(),
            unknown: Some(next),
        };
        fragments.read_index(source, rate)?;
        Ok(Some(fragments))
    }

    /// The packets of the next fragment that has some, `None` after the last.
    pub(super) fn next(&mut self, source: &mut impl Source) -> Result<Option<Samples>, Error> {
        while let Some(found) = self.fragment(source, self.next)? {
            self.next = found.after;
            if !found.samples.all.is_empty() {
                return Ok(Some(found.samples));
            }
        }
        Ok(None)
    }

    /// The packets around `tick`, and the last key frame at or before it, or the first.
    pub(super) fn seek(
        &mut self,
        source: &mut impl Source,
        tick: i64,
    ) -> Result<(Samples, usize), Error> {
        while self.known.last().is_none_or(|last| last.start <= tick) && self.look(source)? {}
        let early = self.known.partition_point(|place| place.start <= tick);
        for place in (0..early).rev() {
            let place = self.known[place];
            if let Some(found) = self.fragment(source, place)?
                && let Some(key) = found.samples.key_until(tick)
            {
                self.next = found.after;
                return Ok((found.samples, key));
            }
        }
        // it is in the description, or before all there is
        let key = self.first.key_before(tick);
        self.next = match self.known.first() {
            Some(first) => *first,
            None => self.next,
        };
        Ok((self.first.clone(), key))
    }

    /// The tick the last fragment ends at. Those no table has are all looked at.
    pub(super) fn end(&mut self, source: &mut impl Source) -> Result<i64, Error> {
        let mut end = self.first.end;
        while let Some(place) = self.unknown {
            if !self.look(source)? {
                end = place.start;
            }
        }
        Ok(end)
    }

    /// Finds one more, or gives `false` after the last.
    fn look(&mut self, source: &mut impl Source) -> Result<bool, Error> {
        let Some(place) = self.unknown else {
            return Ok(false);
        };
        let found = self.fragment(source, place)?;
        self.unknown = found.as_ref().map(|found| found.after);
        self.known.extend(found.as_ref().map(|found| found.place));
        Ok(found.is_some())
    }

    /// Reads the table of fragments that some files start with. More can come after those in it.
    fn read_index(&mut self, source: &mut impl Source, rate: u32) -> Result<(), Error> {
        let mut at = self.next.at;
        while let Some(found) = find_next(source, at, &[*b"sidx", *b"moof"])?
            && found.name == *b"sidx"
        {
            let mut data = Vec::new();
            if !found.load(source, &mut data)? {
                break;
            }
            if let Some((places, after)) = self.index(&data, found.end, rate) {
                (self.known, self.unknown) = (places, Some(after));
                break;
            }
            at = found.end;
        }
        Ok(())
    }

    /// The places in a `sidx` that ends at `after`, and the one after them, `None` when it is for
    /// another track or lists other tables.
    fn index(&self, data: &[u8], after: u64, rate: u32) -> Option<(Vec<Place>, Place)> {
        let is_wide = *data.first()? == 1;
        if u32_at(data, 4)? != self.layout.track || u32_at(data, 8)? != rate {
            return None;
        }
        let (start, skipped, rest) = if is_wide {
            (u64_at(data, 12)?, u64_at(data, 20)?, 28)
        } else {
            (u32_at(data, 12)?.into(), u32_at(data, 16)?.into(), 20)
        };
        let count = usize::from(u16_at(data, rest + 2)?);
        let (entries, _) = data.get(rest + 4..)?.as_chunks::<12>();
        let mut next = Place {
            at: after.checked_add(skipped)?,
            start: i64::try_from(start).ok()?,
        };
        let mut places = Vec::new();
        for entry in entries.get(..count)? {
            places.push(next);
            next = next.after(entry)?;
        }
        Some((places, next))
    }

    /// The first fragment at or after `place`.
    fn fragment(&self, source: &mut impl Source, place: Place) -> Result<Option<Fragment>, Error> {
        let Some(found) = find_next(source, place.at, &[*b"moof"])? else {
            return Ok(None);
        };
        let mut data = Vec::new();
        if !found.load(source, &mut data)? {
            return Ok(None);
        }
        let samples = self.samples(&data, found.at, place.start)?;
        Ok(Some(Fragment {
            place: Place {
                at: found.at,
                start: samples.start,
            },
            after: Place {
                at: found.end,
                start: samples.end,
            },
            samples,
        }))
    }

    /// The packets of the track in the `moof` at `at`, which start at `start` unless it tells.
    fn samples(&self, data: &[u8], at: u64, start: i64) -> Result<Samples, Error> {
        let mut out = Samples::empty(start);
        let mut take = |packet: Packet| {
            if out.all.len() >= MAX_SAMPLES {
                return Err(Error::TooLarge);
            }
            if packet.is_key {
                out.add_key(u32::try_from(out.all.len()).map_err(|_| Error::TooLarge)?);
            }
            out.all.push(Sample {
                at: packet.at,
                time: packet.show,
                earliest: 0,
                len: packet.len,
            });
            Ok(())
        };
        let Range { start, end } = self.layout.packets(data, at, start, &mut take)?;
        (out.start, out.end) = (start, end);
        out.find_earliest();
        Ok(out)
    }
}

impl Layout {
    /// `None` when the file has no fragments. `track` is the data of the track in `movie`.
    pub(super) fn read(movie: &[u8], track: &[u8]) -> Result<Option<Self>, Error> {
        let Some(extended) = find(movie, b"mvex") else {
            return Ok(None);
        };
        let track = find(track, b"tkhd").and_then(|data| {
            let is_wide = *data.first()? == 1;
            u32_at(data, if is_wide { 20 } else { 12 })
        });
        let track = track.ok_or(Error::Damaged)?;
        let mut defaults = Boxes(extended)
            .filter(|(name, data)| name == b"trex" && u32_at(data, 4) == Some(track));
        let defaults = defaults.next().map(|(_, data)| data);
        let description = defaults.and_then(|data| u32_at(data, 8)).unwrap_or(1);
        let defaults = defaults.map(|data| Defaults {
            length: u32_at(data, 12).unwrap_or(0),
            size: u32_at(data, 16).unwrap_or(0),
            flags: u32_at(data, 20).unwrap_or(0),
        });
        Ok(Some(Self {
            track,
            defaults: defaults.unwrap_or_default(),
            description,
        }))
    }

    /// The parts of a `moof` that are about the track, each with its `tfhd`.
    pub(super) fn parts<'a>(&self, data: &'a [u8]) -> impl Iterator<Item = (&'a [u8], &'a [u8])> {
        let track = self.track;
        let parts = Boxes(data).filter(|(name, _)| name == b"traf");
        let parts = parts.filter_map(|(_, part)| Some((part, find(part, b"tfhd")?)));
        parts.filter(move |(_, head)| u32_at(head, 4) == Some(track))
    }

    /// Which description the packets have that a `tfhd` is for, from 0 on.
    pub(super) fn description(&self, head: &[u8]) -> usize {
        let flags = u32_at(head, 0).unwrap_or(0);
        let at = if flags & 1 == 0 { 8 } else { 16 };
        let told = u32_at(head, at).filter(|_| flags & 2 != 0);
        (told.unwrap_or(self.description) as usize).saturating_sub(1)
    }

    /// Gives `take` the packets of the track in the `moof` at `at`, and gives the ticks they are
    /// decoded in. They start at `start` unless it tells.
    pub(super) fn packets(
        &self,
        data: &[u8],
        at: u64,
        start: i64,
        take: Take<'_>,
    ) -> Result<Range<i64>, Error> {
        let mut ticks = start..start;
        let mut is_first = true;
        for (part, head) in self.parts(data) {
            if let Some(time) = find(part, b"tfdt").and_then(read_time)
                && is_first
            {
                ticks = time..time;
            }
            is_first = false;
            let (base, defaults) = self.read_head(head).ok_or(Error::Damaged)?;
            let base = base.unwrap_or(at);
            let mut next = base;
            for (_, run) in Boxes(part).filter(|(name, _)| name == b"trun") {
                next = read_run(run, (base, next), defaults, &mut ticks.end, take)?;
            }
        }
        Ok(ticks)
    }

    /// Where the offsets of a `tfhd` count from, when it tells, and what holds in it.
    fn read_head(&self, head: &[u8]) -> Option<(Option<u64>, Defaults)> {
        let flags = u32_at(head, 0)?;
        let mut fields = Fields { data: head, at: 8 };
        let base = if flags & 1 == 0 {
            None
        } else {
            let base = u64_at(head, 8)?;
            fields.at = 16;
            Some(base)
        };
        // which description
        fields.take(flags & 2 != 0, 0)?;
        let defaults = Defaults {
            length: fields.take(flags & 8 != 0, self.defaults.length)?,
            size: fields.take(flags & 0x10 != 0, self.defaults.size)?,
            flags: fields.take(flags & 0x20 != 0, self.defaults.flags)?,
        };
        Some((base, defaults))
    }
}

/// Numbers of which some are left out.
struct Fields<'a> {
    data: &'a [u8],
    at: usize,
}

impl Fields<'_> {
    /// The next one when it is there, or `other`.
    fn take(&mut self, is_there: bool, other: u32) -> Option<u32> {
        if !is_there {
            return Some(other);
        }
        let value = u32_at(self.data, self.at)?;
        self.at += 4;
        Some(value)
    }
}

/// Gives `each` the packets of a `trun`, which lie after each other from `next` on unless it tells another
/// place, counted from `base`, and gives where they end. The first is decoded at `tick`, which
/// moves on.
fn read_run(
    run: &[u8],
    (base, next): (u64, u64),
    defaults: Defaults,
    tick: &mut i64,
    each: Take<'_>,
) -> Result<u64, Error> {
    /// The bit of packets that need others.
    const NEEDS_OTHERS: u32 = 1 << 16;
    let flags = u32_at(run, 0).ok_or(Error::Damaged)?;
    let count = u32_at(run, 4).ok_or(Error::Damaged)? as usize;
    let mut fields = Fields { data: run, at: 8 };
    let mut take = |flag: u32, other| fields.take(flags & flag != 0, other).ok_or(Error::Damaged);
    let offset = take(1, 0)?.cast_signed();
    let mut at = if flags & 1 == 0 {
        next
    } else {
        base.saturating_add_signed(offset.into())
    };
    let first = take(4, defaults.flags)?;
    if count > MAX_SAMPLES {
        return Err(Error::TooLarge);
    }
    for nth in 0..count {
        let length = take(0x100, defaults.length)?;
        let len = take(0x200, defaults.size)?;
        let flags = take(0x400, if nth == 0 { first } else { defaults.flags })?;
        let later = take(0x800, 0)?.cast_signed();
        each(Packet {
            at,
            len,
            decode: *tick,
            show: tick.saturating_add(later.into()),
            length,
            is_key: flags & NEEDS_OTHERS == 0,
        })?;
        *tick = tick.saturating_add(length.into());
        at = at.saturating_add(len.into());
    }
    Ok(at)
}

/// The tick in a `tfdt`.
fn read_time(data: &[u8]) -> Option<i64> {
    if *data.first()? == 1 {
        i64::try_from(u64_at(data, 4)?).ok()
    } else {
        Some(u32_at(data, 4)?.into())
    }
}

/// A box in the file.
struct Found {
    name: [u8; 4],
    at: u64,
    /// Where its data starts.
    start: u64,
    end: u64,
}

impl Found {
    /// Reads its data. `false` when the file ends in it.
    fn load(&self, source: &mut impl Source, data: &mut Vec<u8>) -> Result<bool, Error> {
        let len = self.end - self.start;
        load(source, self.start, len, MAX_DESCRIPTION, data)
    }
}

/// The first box from `at` on that has one of `names`. `None` when the file ends, or a box goes on
/// to its end.
fn find_next(
    source: &mut impl Source,
    mut at: u64,
    names: &[[u8; 4]],
) -> Result<Option<Found>, Error> {
    loop {
        let mut head = [0; HEADER];
        let read = source.read_at(at, &mut head)?;
        let Some((name, used, Some(len))) = header(&head[..read]) else {
            return Ok(None);
        };
        let end = at.checked_add(len).ok_or(Error::Damaged)?;
        if names.contains(&name) {
            let start = at + used as u64;
            return Ok(Some(Found {
                name,
                at,
                start,
                end,
            }));
        }
        at = end;
    }
}

/// The length of all fragments in ticks of the file, when the description has it.
pub(super) fn told_length(movie: &[u8]) -> Option<u64> {
    let data = find_in(movie, &[b"mvex", b"mehd"])?;
    let length = if *data.first()? == 1 {
        u64_at(data, 4)?
    } else {
        u32_at(data, 4)?.into()
    };
    Some(length).filter(|length| *length > 0)
}
