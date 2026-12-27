//! Finds the packets in the bytes of a stream as they come.

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::mem::discriminant;
use core::time::Duration;

use super::Format;
use crate::seal::{KeyId, Seal};
use crate::source::MAX_PACKET;
use crate::{Error, Track, mp4, ts, webm};

/// A packet as its part tells of it, its times in nanoseconds.
#[derive(Debug)]
pub(crate) struct Piece {
    pub(crate) decode: i64,
    pub(crate) show: i64,
    pub(crate) length: Option<i64>,
    pub(crate) is_key: bool,
    pub(crate) data: Arc<[u8]>,
    /// How much of its end is not played.
    pub(crate) late: Duration,
    /// How the data is encrypted, when it is.
    pub(crate) seal: Option<Seal>,
}

#[derive(Debug)]
pub(crate) enum Found {
    Format(Track, Format),
    Packet(Track, Piece),
    /// Packets that follow need this key.
    Key(KeyId),
}

/// What a reader did with the bytes it was given.
pub(crate) enum Step {
    /// This many are done with, some of which may not have come yet.
    Used(u64),
    /// It needs this many at once.
    Needs(u64),
}

#[derive(Debug)]
enum Kind {
    Mp4(mp4::Stream),
    Webm(webm::Stream),
    Ts(ts::Stream),
    Packed(ts::Packed),
}

impl Kind {
    /// The one that starts with `bytes`.
    fn of(bytes: [u8; 4]) -> Self {
        // the next part of WebM starts with a cluster
        if bytes == webm::START || u32::from_be_bytes(bytes) == webm::CLUSTER {
            Self::Webm(webm::Stream::default())
        } else if bytes[0] == ts::SYNC {
            Self::Ts(ts::Stream::default())
        } else if ts::Packed::starts(bytes) {
            Self::Packed(ts::Packed::default())
        } else {
            Self::Mp4(mp4::Stream::default())
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Parts {
    /// `None` before the first bytes.
    kind: Option<Kind>,
    /// Whether the next bytes start a part, which may be of another kind.
    is_inside: bool,
    held: Vec<u8>,
    /// How many of those are done with.
    used: usize,
    /// How many to pass over that have not come yet.
    skipped: u64,
    /// Where in the stream the first one not used is.
    at: u64,
    found: VecDeque<Found>,
}

impl Parts {
    pub(super) fn add(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.held.drain(..self.used);
        self.used = 0;
        let passed = usize::try_from(self.skipped).map_or(bytes.len(), |len| len.min(bytes.len()));
        self.skipped -= passed as u64;
        let bytes = &bytes[passed..];
        self.held
            .try_reserve(bytes.len())
            .map_err(|_| Error::TooLarge)?;
        self.held.extend_from_slice(bytes);
        Ok(())
    }

    /// The next thing in what was added.
    pub(super) fn next(&mut self) -> Result<Option<Found>, Error> {
        loop {
            if let Some(found) = self.found.pop_front() {
                return Ok(Some(found));
            }
            let bytes = &self.held[self.used..];
            if !self.is_inside {
                let Some(start) = bytes.first_chunk() else {
                    return Ok(None);
                };
                let kind = Kind::of(*start);
                let is_same = |old: &Kind| discriminant(old) == discriminant(&kind);
                if !self.kind.as_ref().is_some_and(is_same) {
                    self.kind = Some(kind);
                }
                self.is_inside = true;
            }
            let step = match &mut self.kind {
                Some(Kind::Mp4(stream)) => stream.step(bytes, self.at, &mut self.found)?,
                Some(Kind::Webm(stream)) => stream.step(bytes, &mut self.found)?,
                Some(Kind::Ts(stream)) => stream.step(bytes, &mut self.found)?,
                Some(Kind::Packed(stream)) => stream.step(bytes, &mut self.found)?,
                None => return Ok(None),
            };
            match step {
                Step::Needs(count) if count > MAX_PACKET => return Err(Error::TooLarge),
                Step::Needs(_) => return Ok(None),
                Step::Used(count) => {
                    let here = usize::try_from(count).map_or(bytes.len(), |n| n.min(bytes.len()));
                    self.used += here;
                    self.skipped = count - here as u64;
                    self.at = self.at.checked_add(count).ok_or(Error::Damaged)?;
                }
            }
        }
    }

    /// What was added ends a part. The next bytes start another.
    pub(super) fn finish(&mut self) -> Result<(), Error> {
        if let Some(Kind::Ts(stream)) = &mut self.kind {
            stream.finish(&mut self.found)?;
        }
        Ok(())
    }

    pub(super) fn abort(&mut self) {
        self.held.clear();
        self.found.clear();
        (self.used, self.skipped) = (0, 0);
        self.is_inside = false;
        match &mut self.kind {
            Some(Kind::Mp4(stream)) => stream.abort(),
            Some(Kind::Webm(stream)) => stream.abort(),
            Some(Kind::Ts(stream)) => stream.abort(),
            Some(Kind::Packed(stream)) => stream.abort(),
            None => {}
        }
    }
}
