//! Finds the packets in the bytes of a stream as they come.

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use alloc::vec::Vec;

use super::Format;
use crate::source::MAX_PACKET;
use crate::{Error, Track, mp4, webm};

/// A packet as its part tells of it, its times in nanoseconds.
#[derive(Debug)]
pub(crate) struct Piece {
    pub(crate) decode: i64,
    pub(crate) show: i64,
    pub(crate) length: Option<i64>,
    pub(crate) is_key: bool,
    pub(crate) data: Arc<[u8]>,
}

#[derive(Debug)]
pub(crate) enum Found {
    Format(Track, Format),
    Packet(Track, Piece),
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
}

#[derive(Debug, Default)]
pub(super) struct Parts {
    /// `None` before the first bytes.
    kind: Option<Kind>,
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
            if self.kind.is_none() {
                let Some(start) = bytes.first_chunk::<4>() else {
                    return Ok(None);
                };
                self.kind = Some(if *start == webm::START {
                    Kind::Webm(webm::Stream::default())
                } else {
                    Kind::Mp4(mp4::Stream::default())
                });
            }
            let step = match &mut self.kind {
                Some(Kind::Mp4(stream)) => stream.step(bytes, self.at, &mut self.found)?,
                Some(Kind::Webm(stream)) => stream.step(bytes, &mut self.found)?,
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

    pub(super) fn abort(&mut self) {
        self.held.clear();
        self.found.clear();
        (self.used, self.skipped) = (0, 0);
        match &mut self.kind {
            Some(Kind::Mp4(stream)) => stream.abort(),
            Some(Kind::Webm(stream)) => stream.abort(),
            None => {}
        }
    }
}
