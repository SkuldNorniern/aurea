//! Sound without a container, as HLS has it: a tag with the time, then AAC or MP3 frames.

use alloc::collections::VecDeque;

use super::Clock;
use super::sound::{Cut, Sound};
use crate::Error;
use crate::stream::{Found, Step};

/// What a tag starts with, and the bytes of its start.
const TAG: [u8; 3] = *b"ID3";
const TAG_HEAD: usize = 10;

#[derive(Debug, Default)]
pub(crate) struct Packed {
    clock: Clock,
    /// From the first frame on.
    sound: Option<Sound>,
    /// When the next frame plays, where a tag tells it.
    time: Option<i64>,
}

impl Packed {
    /// Whether a stream of this kind starts with `bytes`.
    pub(crate) fn starts(bytes: [u8; 4]) -> bool {
        let [a, b, ..] = bytes;
        bytes[..3] == TAG || a == 0xFF && b >> 5 == 7
    }

    pub(crate) fn abort(&mut self) {
        self.time = None;
        if let Some(sound) = &mut self.sound {
            sound.abort();
        }
    }

    /// Reads on in `bytes`.
    pub(crate) fn step(
        &mut self,
        bytes: &[u8],
        found: &mut VecDeque<Found>,
    ) -> Result<Step, Error> {
        let Some(head) = bytes.first_chunk::<TAG_HEAD>() else {
            return Ok(Step::Needs(TAG_HEAD as u64));
        };
        if head[..3] == TAG {
            let len = head[6..]
                .iter()
                .fold(0, |len, byte| len << 7 | usize::from(byte & 0x7F));
            let len = len + TAG_HEAD;
            let Some(tag) = bytes.get(TAG_HEAD..len) else {
                return Ok(Step::Needs(len as u64));
            };
            if let Some(ticks) = time_in(tag) {
                self.time = Some(self.clock.nanos(ticks));
            }
            return Ok(Step::Used(len as u64));
        }
        // AAC has no layer
        let cut = if head[1] & 6 == 0 { Cut::Aac } else { Cut::Mp3 };
        let Some(size) = cut.size(head) else {
            return Ok(Step::Used(1));
        };
        let Some(frame) = bytes.get(..size) else {
            return Ok(Step::Needs(size as u64));
        };
        let is_other = |sound: &Sound| sound.cut() != cut;
        if self.sound.as_ref().is_none_or(is_other) {
            self.sound = Some(Sound::new(cut));
            self.time.get_or_insert(0);
        }
        if let Some(sound) = &mut self.sound {
            sound.read(frame, self.time.take(), found);
        }
        Ok(Step::Used(size as u64))
    }
}

/// The time in a tag, as HLS puts it there.
fn time_in(tag: &[u8]) -> Option<i64> {
    const OWNER: &[u8] = b"com.apple.streaming.transportStreamTimestamp\0";
    let at = tag.windows(OWNER.len()).position(|part| part == OWNER)?;
    let time = tag.get(at + OWNER.len()..)?.first_chunk()?;
    Some(i64::from_be_bytes(*time) & ((1 << 33) - 1))
}
