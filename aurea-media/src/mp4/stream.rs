//! Fragments as they come, those of all tracks.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::time::Duration;

use super::boxes::{Boxes, HEADER, find, header};
use super::fragments::{Layout, MAX_SAMPLES, Packet};
use super::seal::{Lock, read_seals};
use super::{Clock, Description, read_rate};
use crate::seal::Seal;
use crate::stream::{Format, Found, Piece, Step};
use crate::{Error, Track};

#[derive(Debug)]
struct Follow {
    track: Track,
    layout: Layout,
    /// The encryption of each description.
    locks: Vec<Option<Lock>>,
    clock: Clock,
    /// The tick after its last packet.
    end: i64,
}

/// The tracks of a stream, and what is known of the fragment being read.
#[derive(Debug, Default)]
pub(crate) struct Stream {
    follow: [Option<Follow>; Track::ALL.len()],
    /// Those to come, in the order they lie in, with the place in `follow` of their track.
    packets: VecDeque<(usize, Packet, Option<Seal>)>,
    /// Where the data being read ends.
    end: u64,
}

impl Stream {
    pub(crate) fn abort(&mut self) {
        self.packets.clear();
        self.end = 0;
    }

    /// Reads on in `bytes`, which are at `at` in the stream.
    pub(crate) fn step(
        &mut self,
        bytes: &[u8],
        at: u64,
        found: &mut VecDeque<Found>,
    ) -> Result<Step, Error> {
        if at < self.end {
            return self.read_packet(bytes, at, found);
        }
        let Some((name, used, len)) = header(bytes) else {
            // a length shorter than the start it is in
            return if bytes.len() < HEADER {
                Ok(Step::Needs(HEADER as u64))
            } else {
                Err(Error::Damaged)
            };
        };
        if !name.iter().all(|byte| (b' '..=b'~').contains(byte)) {
            return Err(Error::Damaged);
        }
        let len = match (&name, len) {
            (b"mdat", None) => {
                self.end = u64::MAX;
                return Ok(Step::Used(used as u64));
            }
            (_, len) => len.ok_or(Error::Damaged)?,
        };
        match &name {
            b"mdat" => {
                self.end = at.checked_add(len).ok_or(Error::Damaged)?;
                Ok(Step::Used(used as u64))
            }
            b"moov" | b"moof" => {
                let whole = usize::try_from(len)
                    .ok()
                    .and_then(|len| bytes.get(used..len));
                let Some(data) = whole else {
                    return Ok(Step::Needs(len));
                };
                if name == *b"moov" {
                    self.read_start(data, found)?;
                } else {
                    self.read_table(data, at)?;
                }
                Ok(Step::Used(len))
            }
            _ => Ok(Step::Used(len)),
        }
    }

    /// Reads the next packet, or passes over what is none.
    fn read_packet(
        &mut self,
        bytes: &[u8],
        at: u64,
        found: &mut VecDeque<Found>,
    ) -> Result<Step, Error> {
        let Some((follow, packet, seal)) = self.packets.front_mut() else {
            return Ok(Step::Used(self.end - at));
        };
        let before = packet.at.checked_sub(at).ok_or(Error::Damaged)?;
        if before > 0 {
            return Ok(Step::Used(before.min(self.end - at)));
        }
        let len = usize::try_from(packet.len).map_err(|_| Error::TooLarge)?;
        let Some(data) = bytes.get(..len) else {
            return Ok(Step::Needs(packet.len.into()));
        };
        if let Some(Some(follow)) = self.follow.get(*follow) {
            let start = follow.clock.nanos(packet.decode);
            let end = follow
                .clock
                .nanos(packet.decode.saturating_add(packet.length.into()));
            let piece = Piece {
                decode: start,
                show: follow.clock.nanos(packet.show),
                length: (end > start).then(|| end - start),
                is_key: packet.is_key,
                data: data.into(),
                late: Duration::ZERO,
                seal: seal.take(),
            };
            found.push_back(Found::Packet(follow.track, piece));
        }
        let used = packet.len.into();
        self.packets.pop_front();
        Ok(Step::Used(used))
    }

    /// Reads the start of a stream.
    fn read_start(&mut self, data: &[u8], found: &mut VecDeque<Found>) -> Result<(), Error> {
        let rate = find(data, b"mvhd")
            .and_then(read_rate)
            .map(|(rate, _)| rate);
        let mut follow = [None, None, None];
        for (place, track) in Track::ALL.into_iter().enumerate() {
            for (_, data_of) in Boxes(data).filter(|(name, _)| name == b"trak") {
                let Some(about) = Description::read(data_of, track, rate)? else {
                    continue;
                };
                let layout = Layout::read(data, data_of)?.ok_or(Error::Unsupported)?;
                found.push_back(Found::Format(
                    track,
                    Format {
                        codec: about.codec,
                        size: about.size,
                        quarter_turns: about.quarter_turns,
                        transfer: about.transfer,
                    },
                ));
                let locks = Lock::read_all(data_of, track)?;
                found.extend(locks.iter().flatten().map(|lock| Found::Key(lock.id)));
                follow[place] = Some(Follow {
                    track,
                    layout,
                    locks,
                    clock: about.clock,
                    end: 0,
                });
                break;
            }
        }
        if follow.iter().all(Option::is_none) {
            return Err(Error::Unsupported);
        }
        self.follow = follow;
        self.packets.clear();
        Ok(())
    }

    /// Reads the table of a fragment at `at`.
    fn read_table(&mut self, data: &[u8], at: u64) -> Result<(), Error> {
        self.packets.clear();
        for (place, follow) in self.follow.iter_mut().enumerate() {
            let Some(follow) = follow else {
                continue;
            };
            let mut seals = read_seals(data, &follow.layout, &follow.locks)?.into_iter();
            let packets = &mut self.packets;
            let mut take = |packet| {
                if packets.len() >= MAX_SAMPLES * 2 {
                    return Err(Error::TooLarge);
                }
                packets.push_back((place, packet, seals.next().flatten()));
                Ok(())
            };
            follow.end = follow.layout.packets(data, at, follow.end, &mut take)?.end;
        }
        let packets = self.packets.make_contiguous();
        packets.sort_by_key(|(_, packet, _)| packet.at);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;
    use core::time::Duration;

    use crate::Track;
    use crate::mp4::{Reader, tests::fragments};
    use crate::stream::{Buffer, Cursor, Next};

    #[test]
    fn fragments_in_pieces_give_the_packets_of_the_file() {
        let file = fragments();
        for size in [1, 7, file.len()] {
            let mut buffer = Buffer::new();
            for part in file.chunks(size) {
                buffer.append(part).expect("append");
            }
            let mut reader = Reader::new(&file[..], Track::Video).expect("a file");
            let mut cursor = Cursor::at(Duration::ZERO);
            let mut packet = Vec::new();
            while let Some(time) = reader.next_packet(&mut packet).expect("read") {
                let Next::Packet(found) = buffer.next(Track::Video, &mut cursor) else {
                    panic!("nothing at {time:?}");
                };
                assert_eq!((found.time, &found.data[..]), (time, &packet[..]));
            }
            let end = buffer.next(Track::Video, &mut cursor);
            assert!(matches!(end, Next::Waiting));
        }
    }
}
