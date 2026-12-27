//! What one buffer of a stream is filled with: the parts of a playlist, and which of them it has.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Range;
use core::time::Duration;

use super::job::Job;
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
    /// Whether it can be the first one loaded.
    pub(super) is_key: bool,
}

impl Timed {
    pub(super) fn new(start: Duration, part: Part) -> Self {
        Self {
            start,
            part,
            offset: None,
            is_key: true,
        }
    }

    pub(super) fn end(&self) -> Duration {
        self.start.saturating_add(self.part.duration)
    }
}

/// The parts of `media`, when the one with the number `first` starts at `start`. Those before it
/// are left out, and those told in pieces are these.
pub(super) fn timed(media: &Media, first: u64, start: Duration) -> Vec<Timed> {
    let mut all: Vec<Timed> = Vec::new();
    let mut start = start;
    let add_pieces = |all: &mut Vec<Timed>, number: u64, start: Duration| {
        let had = all.len();
        let mut next = start;
        let pieces = media.pieces.iter();
        for piece in pieces.filter(|piece| piece.part.number == number) {
            let mut timed = Timed::new(next, piece.part.clone());
            timed.is_key = piece.is_independent || all.len() == had;
            next = timed.end();
            all.push(timed);
        }
        all.len() > had
    };
    for part in media.parts.iter().filter(|part| part.number >= first) {
        let end = start.saturating_add(part.duration);
        if add_pieces(&mut all, part.number, start) {
            // the times of pieces are rounded
            if let Some(last) = all.last_mut() {
                last.part.duration = end.saturating_sub(last.start);
            }
        } else {
            all.push(Timed::new(start, part.clone()));
        }
        start = end;
    }
    if let Some((number, _)) = unfinished(media).filter(|(number, _)| *number >= first) {
        add_pieces(&mut all, number, start);
    }
    all
}

/// The numbers of the parts there are, and of the one that is not whole.
pub(super) fn numbers(media: &Media) -> impl Iterator<Item = u64> {
    let next = unfinished(media).filter(|(_, pieces)| *pieces > 0);
    let parts = media.parts.iter().map(|part| part.number);
    parts.chain(next.map(|(number, _)| number))
}

/// The number of the part that comes after the last whole one, and how many pieces of it there
/// are. `None` for an empty playlist.
pub(super) fn unfinished(media: &Media) -> Option<(u64, usize)> {
    let pieces = media.pieces.iter().map(|piece| piece.part.number);
    let next = match media.parts.last() {
        Some(last) => last.number.saturating_add(1),
        None => pieces.clone().next()?,
    };
    Some((next, pieces.filter(|number| *number == next).count()))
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
    /// Where it played when it was loaded from the start of that on.
    goal: Duration,
    /// Whether the first part loaded after a jump did not reach back to where it plays.
    is_late: bool,
    /// What the packets of its buffer are for.
    pub(super) start: Option<Arc<Place>>,
    pub(super) offset: Option<i64>,
    /// What to add to the address for a playlist with more than now, when the server waits for
    /// that.
    pub(super) more: Option<String>,
    /// The part that loads now.
    pub(super) job: Option<Job>,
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
        let loaded = self.loaded.clone().filter(|_| self.keeps(place));
        let at = if let Some(loaded) = loaded {
            self.at(loaded.end)?
        } else {
            self.loaded = None;
            self.goal = place;
            // one behind what there is goes on with the first
            let first = self.parts.first()?.start;
            let at = self.at(place.max(first))?;
            let mut keys = (0..=at).rev().filter(|at| self.parts[*at].is_key);
            keys.nth(usize::from(self.is_late)).unwrap_or(0)
        };
        self.parts.get(at)
    }

    /// Whether what is loaded, and what loads now, is for playing at `place`.
    pub(super) fn keeps(&self, place: Duration) -> bool {
        let coming = self.job.as_ref().map(|job| &job.span);
        let start = match (&self.loaded, coming) {
            (Some(loaded), _) => loaded.start,
            (None, Some(coming)) => coming.start.min(self.goal),
            (None, None) => return true,
        };
        let ends = [self.loaded.as_ref(), coming].into_iter().flatten();
        let end = ends.map(|range| range.end).fold(self.goal, Duration::max);
        start <= place.saturating_add(OFF) && place <= end.saturating_add(OFF)
    }

    /// Lets go of the part that loads. What came of it stays, and the next starts anew.
    pub(super) fn cancel(&mut self) {
        self.job = None;
        self.offset = None;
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
                let covers = |range: &Range<Duration>| {
                    range.start <= place.saturating_add(OFF * 2) && range.end > place
                };
                let is_first = self
                    .parts
                    .first()
                    .is_none_or(|first| first.start >= part.start);
                // the times of parts are rounded, so the one before may have the start
                // the pieces up to where it plays are still to come
                let is_there = part.end <= place || there.iter().any(covers);
                self.is_late = !self.is_late && !is_first && !is_there;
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
        let mut parts = self.parts.iter();
        let last = parts.rfind(|part| part.is_key && part.start < end);
        if let Some(last) =
            last.filter(|last| last.start.saturating_sub(SOON) > place.max(loaded.start))
        {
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

    /// Whether the server tells of the next part as soon as it is there, and nothing else is to be
    /// loaded.
    pub(super) fn waits(&mut self, place: Duration) -> bool {
        self.more.is_some() && self.next(place).is_none()
    }
}

#[cfg(test)]
mod tests {
    use core::slice;

    use super::*;
    use crate::hls::Piece;

    fn secs(time: u64) -> Duration {
        Duration::from_secs(time)
    }

    fn part(number: u64, duration: u64) -> Part {
        Part {
            number,
            duration: secs(duration),
            place: Place {
                url: String::new(),
                range: None,
                key: None,
            },
            start: None,
            era: 0,
            is_missing: false,
        }
    }

    /// Ten parts of 4 s.
    fn line() -> Line {
        let media = Media {
            parts: (0..10).map(|number| part(number, 4)).collect(),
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

    #[test]
    fn pieces_load_from_a_key_frame_up_to_the_last() {
        let pieces = [(1, false), (1, false), (2, false), (2, true), (2, false)];
        let pieces = pieces.map(|(number, is_independent)| Piece {
            part: part(number, 2),
            is_independent,
        });
        let media = Media {
            parts: [part(0, 4), part(1, 4)].into(),
            pieces: pieces.into(),
            ..Media::default()
        };
        let starts = |line: &mut Line, place| {
            let mut starts = Vec::new();
            while let Some(part) = line.next(place).cloned() {
                let range = part.start..part.end();
                line.add(&range, &[], place);
                starts.push(range.start.as_secs());
            }
            starts
        };
        let line = || Line::new(String::new(), timed(&media, 0, secs(0)), false);
        // 7 s is in the second piece of its part, and only the first is known to start with one
        assert_eq!(starts(&mut line(), secs(7)), [4, 6, 8, 10, 12]);
        assert_eq!(starts(&mut line(), secs(13)), [10, 12]);
        assert_eq!(unfinished(&media), Some((2, 3)));
    }
}
