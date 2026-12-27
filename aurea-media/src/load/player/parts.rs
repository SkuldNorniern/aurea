//! Fills the buffers of a stream with its parts, as they come.

use alloc::vec::Vec;
use core::time::Duration;
use core::{mem, slice};

use super::{BEHIND, Player, Stop, nanos};
use crate::load::job::{Job, News, Order};
use crate::load::line::Timed;
use crate::stream::Buffer;
use crate::{Error, Track};

impl Player {
    /// Starts to load the next part of a line.
    pub(super) fn start_part(&mut self, at: usize, place: Duration) -> Result<(), Stop> {
        let Some(next) = self.lines[at].next(place).cloned() else {
            return Ok(());
        };
        let span = self.lines[at].reach(&next, place);
        if next.part.is_missing {
            self.lines[at].add(&span, slice::from_ref(&span), place);
            self.source()?
                .buffer(self.lines[at].buffer)
                .skip(self.played(&span));
            return Ok(());
        }
        let is_new = self.lines[at].start != next.part.start;
        let start = match &next.part.start {
            Some(start) if is_new || !self.has_offset(&next) => Some(self.load(start)?),
            _ => None,
        };
        let made_after = self.made_after(&self.lines[at].url, &next);
        let (mut job, order) = Job::new(next, span, self.source.clone(), self.tries);
        (job.start, job.is_new, job.made_after) = (start, is_new, made_after);
        self.lines[at].job = Some(job);
        self.run_order(self.lines[at].buffer, order);
        Ok(())
    }

    /// Gives `order` to the worker with this number, or does it here when there are none.
    pub(super) fn run_order(&mut self, worker: usize, order: Order) {
        match self.workers.get(worker) {
            Some(worker) => worker.run(order),
            None => order.run(&mut *self.loader),
        }
    }

    /// Takes what came of the part that a line loads. Gives whether something did.
    pub(super) fn take_part(&mut self, at: usize, place: Duration) -> Result<bool, Stop> {
        if self.lines[at].job.is_none() {
            return Ok(false);
        }
        if !self.lines[at].keeps(place) {
            self.lines[at].cancel();
            return Ok(true);
        }
        let mut has_news = false;
        while let Some(news) = self.lines[at].job.as_ref().and_then(Job::hear) {
            has_news = true;
            let taken = match news {
                News::Bytes(bytes, when) => self.take_bytes(at, bytes, when),
                News::Again => self.start_over(at),
                News::Done(took) => {
                    if let Some(job) = &mut self.lines[at].job {
                        job.took = Some(took);
                    }
                    break;
                }
                News::Failed(error) => Err(error.into()),
            };
            if taken.is_err() {
                self.lines[at].cancel();
            }
            taken?;
        }
        if self.waits_for_offset(at) {
            return Ok(has_news);
        }
        let Some(job) = self.lines[at].job.take_if(|job| job.took.is_some()) else {
            return Ok(has_news);
        };
        let ended = self.end_part(at, job, place);
        if ended.is_err() {
            self.lines[at].cancel();
        }
        ended.map(|()| true)
    }

    /// Whether the line before it, that of the sound, is to tell the offset. It can start before the
    /// picture does.
    fn waits_for_offset(&self, at: usize) -> bool {
        let job = self.lines[at].job.as_ref();
        let has_none = job.is_some_and(|job| !self.has_offset(&job.next));
        has_none && self.lines[..at].iter().any(|line| line.job.is_some())
    }

    fn take_bytes(&mut self, at: usize, bytes: Vec<u8>, when: Duration) -> Result<(), Stop> {
        let Some(mut job) = self.lines[at].job.take() else {
            return Ok(());
        };
        job.count(bytes.len(), when);
        let key = job.next.part.place.key.as_ref();
        let is_sealed = key.is_some_and(|key| !key.is_for_packets);
        // without an offset, the packets tell it
        let offset = self.known_offset(&job.next).filter(|_| !is_sealed);
        job.kept.extend(bytes);
        let taken = match offset {
            Some(offset) => {
                let bytes = mem::take(&mut job.kept);
                self.append(at, &mut job, &bytes, offset)
            }
            None => Ok(()),
        };
        self.lines[at].job = Some(job);
        taken
    }

    /// Puts bytes of a part into the buffer.
    fn append(&mut self, at: usize, job: &mut Job, bytes: &[u8], offset: i64) -> Result<(), Stop> {
        let buffer = self.source()?.buffer(self.lines[at].buffer);
        if !job.is_open {
            job.is_open = true;
            let line = &mut self.lines[at];
            if line.jumps() || job.is_new || line.offset != Some(offset) {
                buffer.abort();
                buffer.set_offset(offset.saturating_sub(nanos(self.base)));
                line.offset = Some(offset);
            }
            if let Some(start) = job.start.take().filter(|_| job.is_new) {
                buffer.append(&start)?;
                line.start.clone_from(&job.next.part.start);
            }
            drop(buffer);
            self.load_keys(job.next.part.place.key.as_ref())?;
            return self.append(at, job, bytes, offset);
        }
        if job.is_damaged {
            return Ok(());
        }
        match buffer.append(bytes) {
            // it is a hole from here on, and the next part may be fine
            Err(Error::Damaged) => job.is_damaged = true,
            added => added?,
        }
        Ok(())
    }

    /// The part of a line comes from its start again.
    fn start_over(&mut self, at: usize) -> Result<(), Stop> {
        let buffer = self.source()?.buffer(self.lines[at].buffer);
        if let Some(job) = &mut self.lines[at].job {
            if job.is_open {
                buffer.abort();
            }
            job.is_damaged = false;
            job.kept.clear();
            job.marks.clear();
        }
        Ok(())
    }

    /// All of the part of a line is there.
    fn end_part(&mut self, at: usize, mut job: Job, place: Duration) -> Result<(), Stop> {
        self.measure(at, &job, job.took.unwrap_or_default());
        if !job.is_open {
            let bytes = self.unseal(&job.next.part.place, mem::take(&mut job.kept))?;
            let start = job.start.as_deref().unwrap_or_default();
            let offset = self.offset(&job.next, start, &bytes)?;
            self.append(at, &mut job, &bytes, offset)?;
        }
        let buffer = self.source()?.buffer(self.lines[at].buffer);
        if job.is_damaged || buffer.end_part() == Err(Error::Damaged) {
            buffer.abort();
        }
        let track = [Track::Video, Track::Sound].into_iter();
        let there = track
            .map(|track| buffer.buffered(track))
            .find(|there| !there.is_empty());
        let there = there.unwrap_or_default().into_iter();
        let there: Vec<_> = there
            .map(|range| range.start + self.base..range.end + self.base)
            .collect();
        let line = &mut self.lines[at];
        line.add(&job.span, &there, place);
        if !line.jumps() {
            // pictures before the first key frame are not there after a change of quality
            buffer.skip(self.played(&job.span));
        }
        let start = place.saturating_sub(BEHIND);
        if !start.is_zero() {
            buffer.remove(self.played(&(Duration::ZERO..start)));
            self.lines[at].drop_before(start);
        }
        Ok(())
    }

    /// Learns from a part how fast loading is. Those of the picture tell it when the sound loads
    /// beside them.
    fn measure(&mut self, at: usize, job: &Job, took: Duration) {
        if !self.workers.is_empty() && at + 1 != self.lines.len() {
            return;
        }
        // one that was made as it loaded, and came no later
        let is_made = took <= job.made_after + job.next.part.duration / 4;
        if job.made_after.is_zero() || !is_made {
            self.time(job.len(), took);
            return;
        }
        let Some((bytes, took)) = job.burst() else {
            return;
        };
        // it is at least fast enough for what it loads
        let now = self.main.variants[self.current].bandwidth as f64;
        let speed = (bytes as f64 * 8.0 / took.as_secs_f64().max(1e-3)).max(now);
        if self.speed.is_none_or(|old| speed > old) {
            self.time(
                bytes,
                Duration::from_secs_f64(bytes as f64 * 8.0 / speed.max(1.0)),
            );
        }
    }

    fn known_offset(&self, part: &Timed) -> Option<i64> {
        let known = || self.offsets.iter().find(|(era, _)| *era == part.part.era);
        part.offset.or_else(|| known().map(|(_, offset)| *offset))
    }

    fn has_offset(&self, part: &Timed) -> bool {
        self.known_offset(part).is_some()
    }

    /// What to add to the times in a part, the same for all parts of an era.
    fn offset(&mut self, next: &Timed, start: &[u8], data: &[u8]) -> Result<i64, Stop> {
        if let Some(offset) = self.known_offset(next) {
            return Ok(offset);
        }
        let mut buffer = Buffer::new();
        buffer.append(start)?;
        buffer.append(data)?;
        buffer.end_part()?;
        let first = buffer.start().ok_or(Error::Damaged)?;
        let offset = nanos(next.start).saturating_sub(first);
        self.offsets.push((next.part.era, offset));
        Ok(offset)
    }
}
