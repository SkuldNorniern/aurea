//! H.264 and H.265 with marks between their units.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::mem::take;
use core::time::Duration;

use super::MAX_PART;
use crate::nal::{self, Config, Unit};
use crate::stream::{Format, Found, Piece};
use crate::{Error, Track, UNTOLD};

/// When a picture is decoded and shown.
#[derive(Clone, Copy, Debug)]
pub(super) struct Times {
    pub(super) decode: i64,
    pub(super) show: i64,
}

/// Puts the pictures together. One can start and end anywhere in the parts that come.
#[derive(Debug)]
pub(super) struct Video {
    format: nal::Format,
    config: Option<Config>,
    /// The unit that is not whole yet, after its mark.
    rest: Vec<u8>,
    /// Whether a mark was before `rest`.
    is_unit: bool,
    /// How much of `rest` has no mark.
    seen: usize,
    /// Where `rest` starts, counted from the start of the stream.
    at: u64,
    /// The times that came, and where. Each is of the first picture that starts from there on.
    stamps: VecDeque<(u64, Times)>,
    /// Those of the last picture, and how long it was after the one before.
    last: Option<Times>,
    step: i64,
    picture: Picture,
}

/// The units of a picture so far.
#[derive(Debug, Default)]
struct Picture {
    times: Option<Times>,
    videos: Vec<Vec<u8>>,
    sequences: Vec<Vec<u8>>,
    pictures: Vec<Vec<u8>>,
    data: Vec<u8>,
    has_slice: bool,
    is_key: bool,
}

impl Video {
    pub(super) fn new(format: nal::Format) -> Self {
        Self {
            format,
            config: None,
            rest: Vec::new(),
            is_unit: false,
            seen: 0,
            at: 0,
            stamps: VecDeque::new(),
            last: None,
            step: 0,
            picture: Picture::default(),
        }
    }

    /// Reads on in `data`. `times` are those of the first picture that starts in it.
    pub(super) fn read(
        &mut self,
        data: &[u8],
        times: Option<Times>,
        found: &mut VecDeque<Found>,
    ) -> Result<(), Error> {
        let end = self.at + self.rest.len() as u64;
        self.stamps.extend(times.map(|times| (end, times)));
        if self.rest.len() + data.len() > MAX_PART {
            return Err(Error::TooLarge);
        }
        self.rest.extend_from_slice(data);
        let rest = take(&mut self.rest);
        let mut from = 0;
        let mut seen = self.seen;
        while let Some(mark) = mark(&rest, seen) {
            self.end_unit(&rest[from..mark], from, found)?;
            self.is_unit = true;
            from = mark + 3;
            seen = from;
        }
        // the last two bytes can be the start of a mark
        self.seen = (rest.len() - from).saturating_sub(2);
        self.at += from as u64;
        self.rest = rest;
        self.rest.drain(..from);
        Ok(())
    }

    /// What came so far is whole.
    pub(super) fn finish(&mut self, found: &mut VecDeque<Found>) -> Result<(), Error> {
        let rest = take(&mut self.rest);
        self.end_unit(&rest, 0, found)?;
        self.end_picture(found);
        self.abort();
        Ok(())
    }

    pub(super) fn abort(&mut self) {
        self.rest.clear();
        self.is_unit = false;
        self.seen = 0;
        self.stamps.clear();
        self.last = None;
        self.picture = Picture::default();
    }

    /// Adds `unit`, which is `from` bytes after the start of what is read, to its picture.
    fn end_unit(
        &mut self,
        unit: &[u8],
        from: usize,
        found: &mut VecDeque<Found>,
    ) -> Result<(), Error> {
        let zeros = unit.iter().rev().take_while(|byte| **byte == 0).count();
        let unit = &unit[..unit.len() - zeros];
        if !self.is_unit || unit.is_empty() {
            return Ok(());
        }
        let kind = self.format.kind(unit);
        let is_slice = matches!(kind, Unit::Slice { .. });
        let is_top = matches!(kind, Unit::Slice { is_first: true, .. });
        let is_before = matches!(
            kind,
            Unit::Video | Unit::Sequence | Unit::Picture | Unit::Before | Unit::Mark
        );
        if self.picture.has_slice && (is_top || is_before) {
            self.end_picture(found);
        }
        if self.picture.times.is_none() {
            if !is_top && !is_before {
                // the end of a picture that started before
                return Ok(());
            }
            self.picture.times = self.times(self.at + from as u64);
        }
        self.picture.add(kind, unit)?;
        self.picture.has_slice |= is_slice;
        Ok(())
    }

    /// The times of the picture that starts at `at`: those told, or as long after the last one as
    /// that was after the one before.
    fn times(&mut self, at: u64) -> Option<Times> {
        let mut told = None;
        while let Some((_, times)) = self.stamps.front().filter(|(from, _)| *from <= at) {
            told = Some(*times);
            self.stamps.pop_front();
        }
        let last = self.last;
        let next = last.map(|last| Times {
            decode: last.decode.saturating_add(self.step),
            show: last.show.saturating_add(self.step),
        });
        self.last = told.or(next);
        if let (Some(last), Some(now)) = (last, told) {
            self.step = now.decode.saturating_sub(last.decode).max(0);
        }
        self.last
    }

    fn end_picture(&mut self, found: &mut VecDeque<Found>) {
        let mut picture = take(&mut self.picture);
        if !picture.sequences.is_empty() && !picture.pictures.is_empty() {
            let size = self.format.size(&picture.sequences[0]);
            let mut sets = picture.videos;
            sets.append(&mut picture.sequences);
            sets.append(&mut picture.pictures);
            let config = Config::of_units(sets);
            if self.config.as_ref() != Some(&config) {
                self.config = Some(config.clone());
                let format = Format {
                    size: size.unwrap_or_default(),
                    codec: self.format.codec(config),
                    quarter_turns: 0,
                    transfer: UNTOLD,
                };
                found.push_back(Found::Format(Track::Video, format));
            }
        }
        if let Some(times) = picture.times.filter(|_| picture.has_slice)
            && self.config.is_some()
        {
            let piece = Piece {
                seal: None,
                decode: times.decode,
                show: times.show,
                length: None,
                is_key: picture.is_key,
                data: picture.data.into(),
                late: Duration::ZERO,
            };
            found.push_back(Found::Packet(Track::Video, piece));
        }
    }
}

impl Picture {
    fn add(&mut self, kind: Unit, unit: &[u8]) -> Result<(), Error> {
        match kind {
            Unit::Video => self.videos.push(unit.to_vec()),
            Unit::Sequence => self.sequences.push(unit.to_vec()),
            Unit::Picture => self.pictures.push(unit.to_vec()),
            Unit::Mark | Unit::Nothing => {}
            Unit::Slice { .. } | Unit::Before | Unit::After => {
                self.is_key |= matches!(kind, Unit::Slice { is_key: true, .. });
                let len = u32::try_from(unit.len()).map_err(|_| Error::TooLarge)?;
                let data = &mut self.data;
                if data.len() + unit.len() > MAX_PART {
                    return Err(Error::TooLarge);
                }
                let room = data.try_reserve(unit.len() + 4);
                room.map_err(|_| Error::TooLarge)?;
                data.extend_from_slice(&len.to_be_bytes());
                data.extend_from_slice(unit);
            }
        }
        Ok(())
    }
}

/// Where the first mark `0, 0, 1` from `from` on is.
fn mark(data: &[u8], from: usize) -> Option<usize> {
    let mut from = from;
    loop {
        // a mark has its 1 at the end, and most bytes are larger
        let at = from + data.get(from + 2..)?.iter().position(|byte| *byte <= 1)?;
        if data[at..at + 3] == [0, 0, 1] {
            return Some(at);
        }
        from = at + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The times and the slices of the pictures in `parts`.
    fn pictures(parts: &[(Option<i64>, &[u8])]) -> Vec<(i64, usize)> {
        let mut video = Video::new(nal::Format::H264);
        let mut found = VecDeque::new();
        for (time, part) in parts {
            let times = time.map(|time| Times {
                decode: time,
                show: time,
            });
            video.read(part, times, &mut found).expect("small");
        }
        video.finish(&mut found).expect("small");
        let packets = found.into_iter().filter_map(|found| match found {
            Found::Packet(_, piece) => Some((piece.show, piece.data.len() / 6)),
            Found::Format(..) | Found::Key(_) => None,
        });
        packets.collect()
    }

    #[test]
    fn a_picture_goes_on_in_the_part_with_the_next_one() {
        const SETS: &[u8] = &[0, 0, 1, 7, 1, 0, 0, 1, 8, 1, 0, 0, 1, 5, 0x80];
        const TOP: &[u8] = &[0, 0, 0, 1, 9, 0xF0, 0, 0, 1, 1, 0x80];
        const END: &[u8] = &[0, 0, 1, 1, 0x40];
        let both = [END, TOP].concat();
        let cut = [TOP, &END[..2]].concat();
        assert_eq!(
            pictures(&[
                (Some(0), SETS),
                (Some(10), &both),
                (Some(20), &both),
                (Some(30), &cut),
                (None, &END[2..]),
                (None, TOP),
            ]),
            [(0, 2), (10, 2), (20, 1), (30, 2), (40, 1)]
        );
    }
}
