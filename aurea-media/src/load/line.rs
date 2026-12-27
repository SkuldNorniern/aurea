//! What one buffer of a stream is filled with: the parts of a playlist, and which of them it has.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Range;
use core::time::Duration;

use crate::hls::{Media, Part, Place};

/// Parts told to follow each other may be this far off.
const OFF: Duration = Duration::from_millis(50);

/// What plays within this time stays as it is.
const SOON: Duration = Duration::from_secs(2);

/// A part, and when it starts on the clock of the player.
#[derive(Clone, Debug)]
pub(super) struct Timed {
    pub(super) start: Duration,
    pub(super) part: Part,
    /// What to add to the times in its packets, when that is told.
    pub(super) offset: Option<i64>,
}

impl Timed {
    pub(super) fn end(&self) -> Duration {
        self.start.saturating_add(self.part.duration)
    }
}

/// The parts of `media`, when the one with the number `first` starts at `start`. Those before it
/// are left out.
pub(super) fn timed(media: &Media, first: u64, start: Duration) -> Vec<Timed> {
    let mut start = start;
    let parts = media.parts.iter().filter(|part| part.number >= first);
    let timed = parts.map(|part| {
        let timed = Timed {
            start,
            part: part.clone(),
            offset: None,
        };
        start = timed.end();
        timed
    });
    timed.collect()
}

#[derive(Debug, Default)]
pub(super) struct Line {
    /// Where the playlist is.
    pub(super) url: String,
    /// Which buffer of the source it fills.
    pub(super) buffer: usize,
    pub(super) parts: Vec<Timed>,
    /// Whether no more parts follow.
    pub(super) is_over: bool,
    /// Whether it had all parts from the start on.
    pub(super) is_whole: bool,
    /// What was loaded, without a hole.
    loaded: Option<Range<Duration>>,
    /// Whether the first part loaded after a jump did not reach back to where it plays.
    is_late: bool,
    /// What the packets of its buffer are for.
    pub(super) start: Option<Arc<Place>>,
    pub(super) offset: Option<i64>,
}

impl Line {
    pub(super) fn new(url: String, parts: Vec<Timed>, is_over: bool) -> Self {
        Self {
            url,
            parts,
            is_over,
            is_whole: is_over,
            ..Self::default()
        }
    }

    /// The part that plays at `time`.
    fn at(&self, time: Duration) -> Option<usize> {
        let time = time.saturating_add(OFF);
        let after = self.parts.partition_point(|part| part.start <= time);
        let at = after.saturating_sub(1);
        self.parts.get(at).filter(|part| part.end() > time)?;
        Some(at)
    }

    /// The part to load when it plays at `place`. `None` when it has the last, or the next is not
    /// told yet.
    pub(super) fn next(&mut self, place: Duration) -> Option<&Timed> {
        let has = |loaded: &Range<Duration>| {
            loaded.start <= place + OFF && place <= loaded.end.saturating_add(OFF)
        };
        let at = if let Some(loaded) = self.loaded.clone().filter(has) {
            self.at(loaded.end)?
        } else {
            self.loaded = None;
            // one behind what there is goes on with the first
            let first = self.parts.first()?.start;
            let at = self.at(place.max(first))?;
            at.saturating_sub(usize::from(self.is_late))
        };
        self.parts.get(at)
    }

    /// Whether the next part does not follow the last one loaded.
    pub(super) fn jumps(&self) -> bool {
        self.loaded.is_none()
    }

    /// What plays without a hole when `part`, the next one to load, is there.
    pub(super) fn reach(&self, part: &Timed, place: Duration) -> Range<Duration> {
        let is_first = self
            .parts
            .first()
            .is_some_and(|first| first.start >= part.start);
        let start = match &self.loaded {
            // parts between them can be gone
            Some(loaded) => loaded.end.min(part.start),
            None if is_first => place.min(part.start),
            None => part.start,
        };
        start..part.end()
    }

    /// Where the next part to load starts.
    pub(super) fn end(&self) -> Duration {
        let start = self.parts.first().map_or(Duration::ZERO, |part| part.start);
        self.loaded.as_ref().map_or(start, |loaded| loaded.end)
    }

    /// How much is there after `place`.
    pub(super) fn ahead(&self, place: Duration) -> Duration {
        let end = self.loaded.as_ref().map_or(place, |loaded| loaded.end);
        end.saturating_sub(place)
    }

    /// Whether all up to the end is there.
    pub(super) fn is_full(&self) -> bool {
        let end = self.parts.last().map(Timed::end);
        let has_end = self
            .loaded
            .as_ref()
            .zip(end)
            .is_some_and(|(loaded, end)| loaded.end + OFF >= end);
        self.is_over && has_end
    }

    /// `part` was loaded, and the buffer has `there` now.
    pub(super) fn add(
        &mut self,
        part: &Range<Duration>,
        there: &[Range<Duration>],
        place: Duration,
    ) {
        match &mut self.loaded {
            Some(loaded) => loaded.end = part.end,
            None => {
                let covers =
                    |range: &Range<Duration>| range.start <= place + OFF * 2 && range.end > place;
                let is_first = self
                    .parts
                    .first()
                    .is_none_or(|first| first.start >= part.start);
                // the times of parts are rounded, so the one before may have the start
                self.is_late = !self.is_late && !is_first && !there.iter().any(covers);
                self.loaded = (!self.is_late).then(|| part.clone());
            }
        }
    }

    /// Loads all from where it plays on again.
    pub(super) fn again(&mut self) {
        self.loaded = None;
        self.is_late = false;
    }

    /// Loads the last part again when it does not play soon. In another quality it has the key
    /// frame that the pictures after it need.
    pub(super) fn go_back(&mut self, place: Duration) {
        let Some(loaded) = &mut self.loaded else {
            return;
        };
        let end = loaded.end.saturating_sub(OFF);
        let last = self.parts.iter().rfind(|part| part.start < end);
        if let Some(last) = last.filter(|last| last.start > place.max(loaded.start) + SOON) {
            loaded.end = last.start;
        }
    }

    /// The buffer dropped what is before `start`.
    pub(super) fn drop_before(&mut self, start: Duration) {
        if let Some(loaded) = &mut self.loaded {
            loaded.start = loaded.start.max(start);
        }
    }

    /// Loads all again, as after the playlist became another.
    pub(super) fn change(&mut self, url: String) {
        self.url = url;
        self.start = None;
        self.offset = None;
    }
}

#[cfg(test)]
mod tests {
    use core::slice;

    use super::*;

    fn secs(time: u64) -> Duration {
        Duration::from_secs(time)
    }

    /// Ten parts of 4 s.
    fn line() -> Line {
        let parts = (0..10).map(|number| Part {
            number,
            duration: secs(4),
            place: Place {
                url: String::new(),
                range: None,
                key: None,
            },
            start: None,
            era: 0,
            is_missing: false,
        });
        let media = Media {
            parts: parts.collect(),
            ..Media::default()
        };
        Line::new(String::new(), timed(&media, 0, secs(0)), true)
    }

    fn load(line: &mut Line, place: Duration) -> Option<u64> {
        let part = line.next(place)?.clone();
        let range = part.start..part.end();
        line.add(&range, slice::from_ref(&range), place);
        Some(part.part.number)
    }

    #[test]
    fn it_loads_on_from_where_it_plays() {
        let mut line = line();
        assert_eq!(load(&mut line, secs(0)), Some(0));
        assert_eq!(load(&mut line, secs(1)), Some(1));
        // a jump past what is there, and one back into it
        assert_eq!(load(&mut line, secs(30)), Some(7));
        assert_eq!(load(&mut line, secs(29)), Some(8));
        assert!(!line.is_full());
        assert_eq!(load(&mut line, secs(29)), Some(9));
        assert!(line.is_full());
        assert_eq!(load(&mut line, secs(29)), None);
        assert_eq!(load(&mut line, secs(5)), Some(1));
    }

    #[test]
    fn a_jump_loads_the_part_before_when_the_one_told_starts_later() {
        let mut line = line();
        let part = line.next(secs(8)).expect("a part").clone();
        let range = part.start..part.end();
        line.add(&range, &[secs(9)..secs(12)], secs(8));
        assert_eq!(load(&mut line, secs(8)), Some(1));
        assert_eq!(load(&mut line, secs(8)), Some(2));
    }
}
