//! The subtitles of a stream, which load beside its picture and sound.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::time::Duration;
use std::time::Instant;

use super::line::{Line, Timed};
use crate::hls::Place;
use crate::subtitles::{Cue, Subtitles, read_map};

/// The nanoseconds after which the clock of MPEG-TS starts over.
const TURN: i64 = (1 << 33) * 100_000 / 9;

pub(super) struct Text {
    pub(super) line: Line,
    /// What comes before its parts in MP4.
    pub(super) start: Option<(Arc<Place>, Vec<u8>)>,
    /// When its playlist was loaded.
    pub(super) looked: Instant,
}

impl Text {
    pub(super) fn new(line: Line) -> Self {
        Self {
            line,
            start: None,
            looked: Instant::now(),
        }
    }
}

/// The cues in `data`, the part `next`. `offset` is added to the times in what plays with it.
pub(super) fn read(
    next: &Timed,
    start: &[u8],
    data: &[u8],
    offset: i64,
    is_whole: bool,
) -> Vec<Cue> {
    let begin = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
    let begin = begin.trim_ascii_start();
    let is_text = begin.starts_with(b"WEBVTT") || begin.starts_with(b"<");
    let (subtitles, offset) = if is_text {
        let text = String::from_utf8_lossy(data);
        let subtitles = Subtitles::read(&text).unwrap_or_default();
        let offset = match read_map(&text) {
            Some(map) if next.offset.is_none() => {
                near(&subtitles, map.saturating_add(offset), next.start)
            }
            // it counts from the start of the stream
            None if next.offset.is_none() && is_whole => 0,
            _ => offset,
        };
        (subtitles, offset)
    } else {
        let end = later(next.end(), offset.saturating_neg());
        let file = [start, data].concat();
        let subtitles = Subtitles::from_fragments(&file, end).unwrap_or_default();
        (subtitles, offset)
    };
    let cues = subtitles.cues().iter().cloned().map(|mut cue| {
        cue.time = later(cue.time.start, offset)..later(cue.time.end, offset);
        cue
    });
    cues.filter(|cue| !cue.time.is_empty()).collect()
}

/// `offset`, without the turns of the clock that would put `subtitles` far from `start`.
fn near(subtitles: &Subtitles, offset: i64, start: Duration) -> i64 {
    let first = subtitles.cues().first();
    let first = first.map_or(0, |cue| nanos(cue.time.start));
    let off = first.saturating_add(offset).saturating_sub(nanos(start));
    let turns = off.saturating_add(TURN / 2).div_euclid(TURN);
    offset.saturating_sub(turns.saturating_mul(TURN))
}

fn nanos(time: Duration) -> i64 {
    i64::try_from(time.as_nanos()).unwrap_or(i64::MAX)
}

/// `time` and `offset` nanoseconds, or the start when that is before.
fn later(time: Duration, offset: i64) -> Duration {
    Duration::from_nanos(u64::try_from(nanos(time).saturating_add(offset)).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hls::Part;
    use alloc::format;

    fn part(start: u64) -> Timed {
        let place = Place {
            url: String::new(),
            range: None,
            key: None,
        };
        let part = Part {
            number: 0,
            duration: Duration::from_secs(4),
            place,
            start: None,
            era: 0,
            is_missing: false,
        };
        Timed::new(Duration::from_secs(start), part)
    }

    #[test]
    fn times_follow_the_clock_of_the_picture() {
        const SECOND: i64 = 1_000_000_000;
        let starts = |text: &str, part: &Timed, offset| {
            let cues = read(part, &[], text.as_bytes(), offset, true).into_iter();
            let starts: Vec<_> = cues.map(|cue| cue.time.start.as_secs()).collect();
            starts
        };
        let cue = "00:05.000 --> 00:06.000\nHello\n";
        // the packets of the picture start at 10 s
        let mapped = format!("WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:900000\n\n{cue}");
        assert_eq!(starts(&mapped, &part(4), -10 * SECOND), [5]);
        let plain = format!("WEBVTT\n\n{cue}");
        assert_eq!(starts(&plain, &part(4), -10 * SECOND), [5]);
        // the clock started over between them
        let turned = -10 * SECOND + TURN;
        assert_eq!(starts(&mapped, &part(4), turned), [5]);
    }
}
