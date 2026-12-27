//! Clusters as they come, the packets of all tracks.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::time::Duration;

use super::{
    BLOCK, BLOCK_DURATION, BLOCK_GROUP, BlockHead, CLUSTER, Children, DISCARD, Description, INFO,
    REFERENCE, SEGMENT, SIMPLE_BLOCK, TIMECODE, TIMECODE_SCALE, TRACKS, header, is_key, read_late,
    uint,
};
use crate::seal::{KeyId, Mode, Seal};
use crate::stream::{Format, Found, Piece, Step};
use crate::{Error, Track};

/// The most bytes an element takes before its data.
const HEADER: usize = 12;

/// The tracks of a stream, and the time of the cluster being read.
#[derive(Debug)]
pub(crate) struct Stream {
    follow: [Option<Description>; Track::ALL.len()],
    /// Nanoseconds in a tick.
    scale: u64,
    cluster: u64,
}

/// What a group tells of the block in it.
#[derive(Default)]
struct Group {
    /// It needs no other.
    is_key: bool,
    /// How much of its end is not played.
    late: Duration,
    /// How many ticks it shows.
    length: Option<u64>,
}

impl Group {
    fn read(data: &[u8]) -> Self {
        let child = |wanted| Children(data).find(|(id, _)| *id == wanted);
        let late = child(DISCARD).map(|(_, data)| read_late(uint(data), Some(data.len() as u64)));
        Self {
            is_key: child(REFERENCE).is_none(),
            late: late.unwrap_or_default(),
            length: child(BLOCK_DURATION).map(|(_, data)| uint(data)),
        }
    }
}

impl Default for Stream {
    fn default() -> Self {
        Self {
            follow: [None, None, None],
            scale: 1_000_000,
            cluster: 0,
        }
    }
}

impl Stream {
    pub(crate) fn abort(&mut self) {
        self.cluster = 0;
    }

    /// Reads on in `bytes`.
    pub(crate) fn step(
        &mut self,
        bytes: &[u8],
        found: &mut VecDeque<Found>,
    ) -> Result<Step, Error> {
        let Some((id, len, used)) = header(bytes) else {
            return if bytes.len() < HEADER {
                Ok(Step::Needs(HEADER as u64))
            } else {
                Err(Error::Damaged)
            };
        };
        if matches!(id, SEGMENT | CLUSTER) {
            return Ok(Step::Used(used as u64));
        }
        let end = len
            .and_then(|len| len.checked_add(used as u64))
            .ok_or(Error::Damaged)?;
        if !matches!(
            id,
            INFO | TRACKS | TIMECODE | SIMPLE_BLOCK | BLOCK | BLOCK_GROUP
        ) {
            return Ok(Step::Used(end));
        }
        let whole = usize::try_from(end)
            .ok()
            .and_then(|end| bytes.get(used..end));
        let Some(data) = whole else {
            return Ok(Step::Needs(end));
        };
        match id {
            INFO => {
                let mut children = Children(data);
                let scale = children.find(|(id, _)| *id == TIMECODE_SCALE);
                self.scale = scale.map_or(1_000_000, |(_, data)| uint(data).max(1));
            }
            TRACKS => self.read_tracks(data, found)?,
            TIMECODE => self.cluster = uint(data),
            BLOCK_GROUP => {
                let group = Group::read(data);
                for (_, block) in Children(data).filter(|(id, _)| *id == BLOCK) {
                    self.read_block(block, &group, found)?;
                }
            }
            _ => self.read_block(data, &Group::default(), found)?,
        }
        Ok(Step::Used(end))
    }

    fn read_tracks(&mut self, data: &[u8], found: &mut VecDeque<Found>) -> Result<(), Error> {
        for (follow, track) in self.follow.iter_mut().zip(Track::ALL) {
            *follow = Description::read(data, track, 0)?;
            found.extend(follow.as_ref().map(|about| {
                let format = Format {
                    codec: about.codec.clone(),
                    size: about.size,
                    quarter_turns: 0,
                    transfer: about.transfer,
                };
                Found::Format(track, format)
            }));
            let key = follow.as_ref().and_then(|about| about.key);
            found.extend(key.map(Found::Key));
        }
        if self.follow.iter().all(Option::is_none) {
            return Err(Error::Unsupported);
        }
        Ok(())
    }

    /// `group` is what is told around it.
    fn read_block(
        &self,
        data: &[u8],
        group: &Group,
        found: &mut VecDeque<Found>,
    ) -> Result<(), Error> {
        for (follow, track) in self.follow.iter().zip(Track::ALL) {
            let Some(about) = follow else {
                continue;
            };
            let Some(head) = BlockHead::read(data, about.track)? else {
                continue;
            };
            let packet = usize::try_from(head.used)
                .ok()
                .and_then(|used| data.get(used..))
                .ok_or(Error::Damaged)?;
            let (packet, seal) = match about.key {
                Some(key) => read_seal(packet, key).ok_or(Error::Damaged)?,
                None => (packet, None),
            };
            let ticks = self.cluster.saturating_add_signed(head.offset.into());
            let nanos = i64::try_from(ticks.saturating_mul(self.scale)).unwrap_or(i64::MAX);
            let delay = i64::try_from(about.delay.as_nanos()).unwrap_or(i64::MAX);
            let show = nanos.saturating_sub(delay);
            let length = group.length.map(|ticks| ticks.saturating_mul(self.scale));
            let first = packet.first().copied();
            let piece = Piece {
                decode: show,
                show,
                length: i64::try_from(length.unwrap_or(about.length))
                    .ok()
                    .filter(|&length| length > 0),
                is_key: if seal.is_some() {
                    group.is_key || head.is_key || track != Track::Video
                } else {
                    first.is_some_and(|first| is_key(&about.codec, first))
                },
                data: packet.into(),
                late: group.late,
                seal,
            };
            found.push_back(Found::Packet(track, piece));
        }
        Ok(())
    }
}

/// Takes what tells of the encryption off a packet.
fn read_seal(packet: &[u8], id: KeyId) -> Option<(&[u8], Option<Seal>)> {
    let (&signal, rest) = packet.split_first()?;
    if signal & 1 == 0 {
        return Some((rest, None));
    }
    let (told, mut rest) = rest.split_first_chunk::<8>()?;
    let mut start = [0; 16];
    start[..8].copy_from_slice(told);
    let mut parts = Vec::new();
    if signal & 2 != 0 {
        let (&count, after) = rest.split_first()?;
        let (ends, after) = after.split_at_checked(usize::from(count) * 4)?;
        rest = after;
        // where clear bytes and others take turns, the last up to the end
        let len = u32::try_from(rest.len()).ok()?;
        let ends = ends.as_chunks().0.iter().copied().map(u32::from_be_bytes);
        let mut ends = ends.chain([len, len]);
        let mut at = 0;
        while let Some((clear, sealed)) = ends.next().zip(ends.next()) {
            parts.push((clear.checked_sub(at)?, sealed.checked_sub(clear)?));
            at = sealed;
        }
    }
    let seal = Seal {
        id,
        mode: Mode::Counter,
        start,
        parts,
    };
    Some((rest, Some(seal)))
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;
    use core::time::Duration;

    use crate::Track;
    use crate::stream::{Buffer, Cursor, Next};
    use crate::webm::Reader;

    const CLIP: &[u8] = include_bytes!("../../../aurea-video/tests/sound.webm");

    #[test]
    fn a_file_in_pieces_gives_the_packets_of_the_file() {
        for size in [1, 7, 1000, CLIP.len()] {
            let mut buffer = Buffer::new();
            for part in CLIP.chunks(size) {
                buffer.append(part).expect("append");
            }
            buffer.finish();
            for track in [Track::Video, Track::Sound] {
                let mut reader = Reader::new(CLIP, track).expect("a file");
                let mut cursor = Cursor::at(Duration::ZERO);
                let mut packet = Vec::new();
                while let Some(time) = reader.next_packet(&mut packet).expect("read") {
                    let Next::Packet(found) = buffer.next(track, &mut cursor) else {
                        panic!("nothing at {time:?}");
                    };
                    assert_eq!((found.time, found.early), (time, reader.early()));
                    assert_eq!(found.late, reader.late());
                    assert_eq!(found.data[..], packet[..]);
                }
                assert!(matches!(buffer.next(track, &mut cursor), Next::End));
            }
        }
    }
}
