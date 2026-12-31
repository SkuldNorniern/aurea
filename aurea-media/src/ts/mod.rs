//! MPEG transport streams, as HLS has them: a program with H.264 or H.265 video, and AAC or MP3 sound.

mod packed;
mod sound;
mod video;

use alloc::collections::VecDeque;
use alloc::vec::Vec;

use crate::Error;
use crate::nal::Format;
use crate::stream::{Found, Step};

pub(crate) use packed::Packed;
use sound::{Cut, Sound};
use video::{Times, Video};

/// What a packet starts with.
pub(crate) const SYNC: u8 = 0x47;
/// The bytes of a packet.
const PACKET: usize = 188;
/// More than the largest picture.
const MAX_PART: usize = 32 << 20;

/// Counts of 1/90000 s that take 33 bits, as they go on over the largest.
#[derive(Debug, Default)]
pub(crate) struct Clock {
    last: Option<i64>,
}

impl Clock {
    /// The time of `ticks` in nanoseconds, near that of the ones before.
    pub(crate) fn nanos(&mut self, ticks: i64) -> i64 {
        const TURN: i64 = 1 << 33;
        let last = self.last.unwrap_or(ticks);
        let step = (ticks - last).rem_euclid(TURN);
        let step = if step < TURN / 2 { step } else { step - TURN };
        let ticks = last.saturating_add(step);
        self.last = Some(ticks);
        ticks.saturating_mul(100_000) / 9
    }
}

#[derive(Debug)]
enum Kind {
    Video(Video),
    Sound(Sound),
}

/// A track of the program.
#[derive(Debug)]
struct Follow {
    pid: u16,
    kind: Kind,
    /// The part being put together, with its start.
    part: Vec<u8>,
}

/// The tracks of a stream, and the parts of them so far.
#[derive(Debug, Default)]
pub(crate) struct Stream {
    clock: Clock,
    /// Where the table of the tracks is.
    table: Option<u16>,
    /// The table so far.
    section: Vec<u8>,
    follow: Vec<Follow>,
}

impl Stream {
    pub(crate) fn abort(&mut self) {
        self.section.clear();
        for follow in &mut self.follow {
            follow.part.clear();
            match &mut follow.kind {
                Kind::Video(video) => video.abort(),
                Kind::Sound(sound) => sound.abort(),
            }
        }
    }

    /// The parts being put together are whole.
    pub(crate) fn finish(&mut self, found: &mut VecDeque<Found>) -> Result<(), Error> {
        for follow in &mut self.follow {
            follow.finish(&mut self.clock, found)?;
            if let Kind::Video(video) = &mut follow.kind {
                video.finish(found)?;
            }
        }
        Ok(())
    }

    /// Reads on in `bytes`.
    pub(crate) fn step(
        &mut self,
        bytes: &[u8],
        found: &mut VecDeque<Found>,
    ) -> Result<Step, Error> {
        if bytes.first().is_some_and(|first| *first != SYNC) {
            let next = bytes.iter().position(|byte| *byte == SYNC);
            return Ok(Step::Used(next.unwrap_or(bytes.len()) as u64));
        }
        let Some(packet) = bytes.first_chunk::<PACKET>() else {
            return Ok(Step::Needs(PACKET as u64));
        };
        self.read_packet(packet, found)?;
        Ok(Step::Used(PACKET as u64))
    }

    fn read_packet(
        &mut self,
        packet: &[u8; PACKET],
        found: &mut VecDeque<Found>,
    ) -> Result<(), Error> {
        let [_, high, low, flags, rest @ ..] = packet;
        let is_start = high & 0x40 != 0;
        let pid = u16::from(high & 0x1F) << 8 | u16::from(*low);
        let is_scrambled = flags & 0xC0 != 0;
        let mut data = if flags & 0x10 == 0 || is_scrambled {
            &[]
        } else {
            &rest[..]
        };
        if flags & 0x20 != 0 {
            let len = data.first().map_or(0, |len| usize::from(*len) + 1);
            data = data.get(len..).unwrap_or(&[]);
        }
        if data.is_empty() {
            return Ok(());
        }
        if pid == 0 && is_start {
            self.read_programs(data);
            return Ok(());
        }
        if Some(pid) == self.table {
            return self.read_table(data, is_start);
        }
        let Some(follow) = self.follow.iter_mut().find(|follow| follow.pid == pid) else {
            return Ok(());
        };
        if is_start {
            follow.finish(&mut self.clock, found)?;
        } else if follow.part.is_empty() {
            return Ok(());
        }
        if follow.part.len() > MAX_PART {
            return Err(Error::TooLarge);
        }
        follow.part.extend_from_slice(data);
        if follow.is_whole() {
            follow.finish(&mut self.clock, found)?;
        }
        Ok(())
    }

    /// Finds the first program in the table of them.
    fn read_programs(&mut self, data: &[u8]) {
        let section = data.get(1 + usize::from(data[0])..).unwrap_or(&[]);
        let programs = body(section).unwrap_or(&[]).as_chunks::<4>().0;
        let table = programs
            .iter()
            .find(|[high, low, ..]| (*high, *low) != (0, 0));
        self.table = table.map(|[_, _, high, low]| u16::from(high & 0x1F) << 8 | u16::from(*low));
    }

    /// Reads the table of the tracks once it is whole.
    fn read_table(&mut self, data: &[u8], is_start: bool) -> Result<(), Error> {
        let mut data = data;
        if is_start {
            self.section.clear();
            data = data.get(1 + usize::from(data[0])..).unwrap_or(&[]);
        } else if self.section.is_empty() {
            return Ok(());
        }
        self.section.extend_from_slice(data);
        let Some(table) = body(&self.section) else {
            return Ok(());
        };
        let tracks = tracks(table);
        self.section.clear();
        // it comes again and again
        let is_known = |(pid, kind): &(u16, u8)| {
            self.follow.iter().any(|follow| {
                follow.pid == *pid && matches!(follow.kind, Kind::Video(_)) == is_video(*kind)
            })
        };
        if tracks.iter().all(is_known) && tracks.len() == self.follow.len() {
            return if tracks.is_empty() {
                Err(Error::Unsupported)
            } else {
                Ok(())
            };
        }
        self.follow = tracks.into_iter().map(Follow::new).collect();
        Ok(())
    }
}

/// The types of the tracks that are read.
const H264: u8 = 0x1B;
const H265: u8 = 0x24;
const AAC: u8 = 0x0F;
const MP3: [u8; 2] = [0x03, 0x04];

const fn is_video(kind: u8) -> bool {
    matches!(kind, H264 | H265)
}

/// The entries of a section, without its start and its checksum. `None` while it is cut.
fn body(section: &[u8]) -> Option<&[u8]> {
    let [_, high, low, ..] = section else {
        return None;
    };
    let len = usize::from(high & 0x0F) << 8 | usize::from(*low);
    section.get(3..3 + len)?.get(5..len.checked_sub(4)?.max(5))
}

/// The first track of each kind in a table of them, with its type.
fn tracks(table: &[u8]) -> Vec<(u16, u8)> {
    let mut found: Vec<(u16, u8)> = Vec::new();
    let length = |high: u8, low: u8| usize::from(high & 0x0F) << 8 | usize::from(low);
    let Some([_, _, high, low]) = table.first_chunk() else {
        return found;
    };
    let mut rest = table.get(4 + length(*high, *low)..).unwrap_or(&[]);
    while let [kind, pid_high, pid_low, high, low, ..] = rest {
        let pid = u16::from(pid_high & 0x1F) << 8 | u16::from(*pid_low);
        let is_read = is_video(*kind) || *kind == AAC || MP3.contains(kind);
        let is_first = |other: &(u16, u8)| is_video(other.1) != is_video(*kind);
        if is_read && found.iter().all(is_first) {
            found.push((pid, *kind));
        }
        rest = rest.get(5 + length(*high, *low)..).unwrap_or(&[]);
    }
    found
}

impl Follow {
    fn new((pid, kind): (u16, u8)) -> Self {
        let kind = match kind {
            H264 => Kind::Video(Video::new(Format::H264)),
            H265 => Kind::Video(Video::new(Format::H265)),
            AAC => Kind::Sound(Sound::new(Cut::Aac)),
            _ => Kind::Sound(Sound::new(Cut::Mp3)),
        };
        Self {
            pid,
            kind,
            part: Vec::new(),
        }
    }

    /// Whether the part tells its length, and is that long.
    fn is_whole(&self) -> bool {
        let [_, _, _, _, high, low, ..] = self.part[..] else {
            return false;
        };
        let len = usize::from(high) << 8 | usize::from(low);
        len > 0 && self.part.len() >= len + 6
    }

    /// Cuts the part into packets.
    fn finish(&mut self, clock: &mut Clock, found: &mut VecDeque<Found>) -> Result<(), Error> {
        let part = &self.part;
        // a damaged start has nothing to hold on to
        if let [0, 0, 1, _, _, _, _, flags, len, rest @ ..] = &part[..]
            && let Some((times, data)) = rest.split_at_checked(usize::from(*len))
        {
            let show = stamp(times).filter(|_| flags & 0x80 != 0);
            let decode = times.get(5..).and_then(stamp).filter(|_| flags & 0x40 != 0);
            // the earlier one first, as the next is near it
            let decode = decode.map(|ticks| clock.nanos(ticks));
            let show = show.map(|ticks| clock.nanos(ticks));
            match &mut self.kind {
                Kind::Video(video) => {
                    let times = show.map(|show| Times {
                        decode: decode.unwrap_or(show),
                        show,
                    });
                    video.read(data, times, found)?;
                }
                Kind::Sound(sound) => sound.read(data, show, found),
            }
        }
        self.part.clear();
        Ok(())
    }
}

/// A time of 33 bits, with a bit set after each 15 of them.
fn stamp(bytes: &[u8]) -> Option<i64> {
    let [a, b, c, d, e] = *bytes.first_chunk()?;
    let [a, b, c, d, e] = [a, b, c, d, e].map(i64::from);
    Some((a >> 1 & 7) << 30 | b << 22 | (c >> 1) << 15 | d << 7 | e >> 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_go_on_over_the_largest_count() {
        let mut clock = Clock::default();
        let last = (1 << 33) - 90_000;
        let before = clock.nanos(last);
        assert_eq!(clock.nanos(90_000) - before, 2_000_000_000);
        // and a little back again, as pictures are not in order
        assert_eq!(clock.nanos(last), before);
    }
}
