//! A stream that an app fills while it plays.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt::{Debug, Formatter, Result as FmtResult};
use core::mem::take;
use core::ops::Range;
use core::task::Waker;
use core::time::Duration;
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::{Buffer, Cursor, Next};
use crate::{Error, Track};

/// A stream that plays while the app adds to it, from any thread. Clones are the same one.
///
/// Its buffers are [`Buffer`]s: one with both tracks, or one for the picture and one for the
/// sound. It plays once each has the start of its stream, and waits where a part is missing.
///
/// ```no_run
/// use aurea_media::stream::MediaSource;
///
/// # fn download(name: &str) -> Vec<u8> { Vec::new() }
/// # fn f() -> Result<(), aurea_media::Error> {
/// let source = MediaSource::new();
/// let (picture, sound) = (source.add_buffer(), source.add_buffer());
/// // a player has a clone of `source` by now
/// picture.append(&download("video-start.mp4"))?;
/// sound.append(&download("audio-start.mp4"))?;
/// for part in 1..=20 {
///     picture.append(&download(&format!("video-{part}.m4s")))?;
///     sound.append(&download(&format!("audio-{part}.m4s")))?;
/// }
/// source.finish();
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Default)]
pub struct MediaSource {
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    buffers: Vec<Buffer>,
    duration: Option<Duration>,
    is_over: bool,
    /// Those that wait for a change.
    wakers: Vec<Waker>,
}

impl Debug for MediaSource {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("MediaSource")
            .field("buffered", &self.buffered())
            .field("duration", &self.duration())
            .finish_non_exhaustive()
    }
}

impl MediaSource {
    /// One without a buffer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an empty buffer. Add all before the first part: it plays only when each has a start.
    pub fn add_buffer(&self) -> MediaBuffer {
        let mut state = self.lock();
        state.buffers.push(Buffer::new());
        MediaBuffer {
            source: self.clone(),
            at: state.buffers.len() - 1,
        }
    }

    /// No more parts follow, unless one is added. It plays to the end of what is there.
    pub fn finish(&self) {
        let mut state = self.lock();
        state.is_over = true;
        state.buffers.iter_mut().for_each(Buffer::finish);
        drop(state);
        self.wake();
    }

    /// Tells how long the whole stream is. `None` when nobody knows, as of a live one.
    pub fn set_duration(&self, duration: Option<Duration>) {
        self.lock().duration = duration;
        self.wake();
    }

    /// How long the whole stream is: as told, or up to its last packet once it is finished.
    pub fn duration(&self) -> Option<Duration> {
        let state = self.lock();
        let last = || state.tracks().into_iter().flatten().map(|range| range.end);
        let end = state.is_over.then(|| last().max()).flatten();
        state.duration.or(end)
    }

    /// What can play now, in order: where there is both picture and sound, when it has both.
    pub fn buffered(&self) -> Vec<Range<Duration>> {
        let state = self.lock();
        let mut tracks = state.tracks();
        if state.is_over {
            // one track may end a little before the other
            let ends = tracks.iter().filter_map(|ranges| ranges.last());
            let end = ends.map(|range| range.end).max().unwrap_or_default();
            for last in tracks.iter_mut().filter_map(|ranges| ranges.last_mut()) {
                last.end = end;
            }
        }
        let both = tracks.into_iter().reduce(|a, b| common(&a, &b));
        both.unwrap_or_default()
    }

    /// Whether a buffer has the start of a stream with this track.
    pub fn has(&self, track: Track) -> bool {
        self.lock().buffer(track).is_some()
    }

    /// Reads a track from its start, for a decoder.
    pub fn reader(&self, track: Track) -> MediaReader {
        MediaReader {
            source: self.clone(),
            track,
            cursor: Cursor::default(),
            lead: Duration::ZERO,
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wake(&self) {
        let wakers = take(&mut self.lock().wakers);
        wakers.into_iter().for_each(Waker::wake);
    }
}

impl State {
    /// The first buffer with the track.
    fn buffer(&self, track: Track) -> Option<&Buffer> {
        let mut buffers = self.buffers.iter();
        buffers.find(|buffer| buffer.format(track).is_some())
    }

    /// What there is of each track it has.
    fn tracks(&self) -> Vec<Vec<Range<Duration>>> {
        [Track::Video, Track::Sound]
            .into_iter()
            .filter_map(|track| Some(self.buffer(track)?.buffered(track)))
            .collect()
    }

    fn next(&self, track: Track, cursor: &mut Cursor) -> Next {
        let missing = if self.is_over {
            Next::End
        } else {
            Next::Waiting
        };
        let has_start = |buffer: &Buffer| {
            buffer.format(Track::Video).is_some() || buffer.format(Track::Sound).is_some()
        };
        match self.buffer(track) {
            Some(buffer) if self.is_over || self.buffers.iter().all(has_start) => {
                buffer.next(track, cursor)
            }
            _ => missing,
        }
    }
}

/// The parts that are in both, each in order.
fn common(a: &[Range<Duration>], b: &[Range<Duration>]) -> Vec<Range<Duration>> {
    let parts = a.iter().flat_map(|a| {
        b.iter()
            .map(|b| a.start.max(b.start)..a.end.min(b.end))
            .filter(|both| !both.is_empty())
    });
    parts.collect()
}

/// A [`Buffer`] of a [`MediaSource`]. Clones are the same one.
#[derive(Clone, Debug)]
pub struct MediaBuffer {
    source: MediaSource,
    at: usize,
}

impl MediaBuffer {
    /// Adds the next bytes, cut anywhere, as [`Buffer::append`] does.
    ///
    /// # Errors
    ///
    /// Those of [`Buffer::append`].
    pub fn append(&self, bytes: &[u8]) -> Result<(), Error> {
        let mut state = self.source.lock();
        state.is_over = false;
        let added = state.buffers[self.at].append(bytes);
        drop(state);
        self.source.wake();
        added
    }

    /// Forgets the part that is not whole. The next bytes start another.
    pub fn abort(&self) {
        self.source.lock().buffers[self.at].abort();
    }

    /// Adds this many nanoseconds to the times in the parts that follow. 0 at the start.
    pub fn set_offset(&self, nanoseconds: i64) {
        self.source.lock().buffers[self.at].set_offset(nanoseconds);
    }

    /// Drops what shows from `range.start` up to `range.end`, and the pictures that need it. What
    /// has played stays until this is called.
    pub fn remove(&self, range: Range<Duration>) {
        self.source.lock().buffers[self.at].remove(range);
    }

    /// What there is of a track, in order.
    pub fn buffered(&self, track: Track) -> Vec<Range<Duration>> {
        self.source.lock().buffers[self.at].buffered(track)
    }

    /// The bytes all packets take.
    pub fn len(&self) -> usize {
        self.source.lock().buffers[self.at].len()
    }

    /// Whether it has no packets.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Reads a track of a [`MediaSource`].
#[derive(Clone, Debug)]
pub struct MediaReader {
    source: MediaSource,
    track: Track,
    cursor: Cursor,
    lead: Duration,
}

impl MediaReader {
    /// Has a [`seek`](Self::seek) start this much earlier where that is there, for a decoder that
    /// takes a while to settle.
    #[must_use]
    pub fn with_lead(mut self, lead: Duration) -> Self {
        self.lead = lead;
        self
    }

    /// The next packet, as [`Buffer::next`] gives it. When it has not come yet, `waker` is woken
    /// by the next change.
    pub fn poll(&mut self, waker: &Waker) -> Next {
        let mut state = self.source.lock();
        let next = state.next(self.track, &mut self.cursor);
        if matches!(next, Next::Waiting) && !state.wakers.iter().any(|old| old.will_wake(waker)) {
            state.wakers.push(waker.clone());
        }
        next
    }

    /// The earliest time that packets not read yet may have, as [`Buffer::earliest`] gives it.
    pub fn earliest(&self) -> Option<Duration> {
        let state = self.source.lock();
        state.buffer(self.track)?.earliest(self.track, &self.cursor)
    }

    /// Reads on from the last key frame at or before `time`.
    pub fn seek(&mut self, time: Duration) {
        self.cursor = Cursor::at(time).with_lead(self.lead);
    }

    /// What it reads.
    pub fn source(&self) -> &MediaSource {
        &self.source
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranges(ends: &[(u64, u64)]) -> Vec<Range<Duration>> {
        let time = Duration::from_secs;
        ends.iter().map(|&(a, b)| time(a)..time(b)).collect()
    }

    #[test]
    fn only_what_both_tracks_have_can_play() {
        let (video, sound) = (ranges(&[(0, 10), (20, 30)]), ranges(&[(2, 22), (25, 40)]));
        let both = ranges(&[(2, 10), (20, 22), (25, 30)]);
        assert_eq!(common(&video, &sound), both);
        assert_eq!(common(&sound, &video), both);
        assert_eq!(common(&video, &[]), []);
    }
}
