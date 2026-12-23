//! Clusters as they come, the packets of all tracks.

use alloc::collections::VecDeque;

use super::{
    BLOCK, BLOCK_GROUP, BlockHead, CLUSTER, Children, Description, INFO, SEGMENT, SIMPLE_BLOCK,
    TIMECODE, TIMECODE_SCALE, TRACKS, header, is_key, uint,
};
use crate::stream::{Format, Found, Piece, Step};
use crate::{Error, Track};

/// The most bytes an element takes before its data.
const HEADER: usize = 12;

/// The tracks of a stream, and the time of the cluster being read.
#[derive(Debug)]
pub(crate) struct Stream {
    follow: [Option<Description>; 2],
    /// Nanoseconds in a tick.
    scale: u64,
    cluster: u64,
}

impl Default for Stream {
    fn default() -> Self {
        Self {
            follow: [None, None],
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
                for (_, block) in Children(data).filter(|(id, _)| *id == BLOCK) {
                    self.read_block(block, found)?;
                }
            }
            _ => self.read_block(data, found)?,
        }
        Ok(Step::Used(end))
    }

    fn read_tracks(&mut self, data: &[u8], found: &mut VecDeque<Found>) -> Result<(), Error> {
        let tracks = [Track::Video, Track::Sound];
        for (follow, track) in self.follow.iter_mut().zip(tracks) {
            *follow = Description::read(data, track)?;
            found.extend(follow.as_ref().map(|about| {
                let format = Format {
                    codec: about.codec.clone(),
                    size: about.size,
                    quarter_turns: 0,
                };
                Found::Format(track, format)
            }));
        }
        if self.follow.iter().all(Option::is_none) {
            return Err(Error::Unsupported);
        }
        Ok(())
    }

    fn read_block(&self, data: &[u8], found: &mut VecDeque<Found>) -> Result<(), Error> {
        for (follow, track) in self.follow.iter().zip([Track::Video, Track::Sound]) {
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
            let ticks = self.cluster.saturating_add_signed(head.offset.into());
            let nanos = i64::try_from(ticks.saturating_mul(self.scale)).unwrap_or(i64::MAX);
            let delay = i64::try_from(about.delay.as_nanos()).unwrap_or(i64::MAX);
            let show = nanos.saturating_sub(delay);
            let first = packet.first().copied();
            let piece = Piece {
                decode: show,
                show,
                length: i64::try_from(about.length)
                    .ok()
                    .filter(|&length| length > 0),
                is_key: first.is_some_and(|first| is_key(&about.codec, first)),
                data: packet.into(),
            };
            found.push_back(Found::Packet(track, piece));
        }
        Ok(())
    }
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
                    assert_eq!(found.data[..], packet[..]);
                }
                assert!(matches!(buffer.next(track, &mut cursor), Next::End));
            }
        }
    }
}
