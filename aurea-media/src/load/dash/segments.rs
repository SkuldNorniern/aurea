//! Where the parts of a representation are, and when they play.

use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Range;
use core::time::Duration;

use crate::hls::Place;
use crate::xml::Element;
use crate::{Error, mp4, url, webm};

/// More parts than any stream has. A short manifest can ask for more than fit in memory.
const MOST: i128 = 1 << 16;
/// The parts of a live stream that are looked at, the last ones.
const LIVE: i128 = 1 << 12;
/// A last part shorter than this is not there, but the length of the stream was rounded.
const ROUNDED: i128 = 1_000_000;

/// Where a period ends when nothing tells.
pub(super) const FAR: i128 = i64::MAX as i128;
/// The last tick. Later ones could not be multiplied.
const LAST: i128 = 1 << 80;

const SECOND: i128 = 1_000_000_000;

/// The nanoseconds of the presentation that a period or a part is for.
pub(super) type Span = Range<i128>;

/// The part number, when it plays, and where it is.
pub(super) struct Planned {
    pub(super) number: u64,
    pub(super) span: Span,
    pub(super) place: Place,
}

/// The time in a live stream.
#[derive(Clone, Copy, Debug)]
pub(super) struct Live {
    /// Parts that end later are not there yet.
    pub(super) now: i128,
    /// Parts that end earlier are gone.
    pub(super) first: i128,
}

/// What a manifest tells of the parts of a representation.
#[derive(Clone, Debug)]
pub(super) struct Segments {
    /// Ticks in a second.
    scale: i128,
    /// The time in the packets, in ticks, that the period starts at.
    zero: i128,
    /// What comes before the packets.
    pub(super) start: Option<Arc<Place>>,
    first: u64,
    last: Option<u64>,
    /// How long before their time parts are there, whole.
    pub(super) early: i128,
    /// How long before they are whole their first bytes are there.
    pub(super) open: Option<i128>,
    runs: Vec<Run>,
    files: Files,
}

/// Parts of the same length, in ticks.
#[derive(Clone, Debug)]
struct Run {
    /// When the first starts. `None` where the last run ended.
    time: Option<i128>,
    length: i128,
    /// `None` for as many as fit before what follows.
    count: Option<i128>,
}

#[derive(Clone, Debug)]
enum Files {
    /// An address with names to fill in.
    Template {
        base: String,
        name: String,
        id: String,
        bandwidth: u64,
    },
    List(Vec<Place>),
    /// An index in the file tells the parts of it.
    Index {
        index: Place,
        is_webm: bool,
    },
    /// One file with all.
    Whole(Place),
}

impl Segments {
    /// `path` is the representation and all that it is in, the nearest first.
    pub(super) fn read(path: &[&Element<'_>], base: &str, bandwidth: u64) -> Result<Self, Error> {
        let kinds = ["SegmentTemplate", "SegmentList", "SegmentBase"];
        let found = kinds.map(|kind| -> Vec<_> {
            let found = path.iter().filter_map(|element| element.child(kind));
            found.collect()
        });
        let kind = found.iter().position(|found| !found.is_empty());
        let told = Told(kind.map_or(&[], |kind| &found[kind]));
        let id = path.first().and_then(|element| element.get("id"));
        let id = id.unwrap_or_default();
        let runs = told.runs();
        let files = match kind {
            Some(0) => Files::Template {
                base: base.to_owned(),
                name: told.get("media").ok_or(Error::Unsupported)?.to_owned(),
                id: id.to_owned(),
                bandwidth,
            },
            Some(1) => read_list(told, base, runs.is_empty()),
            _ => match told.get("indexRange").and_then(range) {
                Some(index) => Files::Index {
                    index: place(base.to_owned(), Some(index)),
                    is_webm: is_webm(path),
                },
                None => Files::Whole(place(base.to_owned(), None)),
            },
        };
        let start = match told.get("initialization").filter(|_| kind == Some(0)) {
            Some(name) => {
                let name = fill(name, id, bandwidth, 0, 0);
                Some(place(url::join(base, &name), None))
            }
            None => told.child("Initialization").map(|start| {
                let address = url::join(base, start.get("sourceURL").unwrap_or_default());
                place(address, start.get("range").and_then(range))
            }),
        };
        let bases = path.iter().filter_map(|element| element.child("BaseURL"));
        let bases: Vec<_> = bases.collect();
        let early = told.early() + bases.iter().map(|base| read_early(base)).sum::<i128>();
        let is_whole = told
            .get("availabilityTimeComplete")
            .or_else(|| Told(&bases).get("availabilityTimeComplete"))
            != Some("false");
        let scale = told.get("timescale").map_or(Ok(1), str::parse::<u32>);
        let scale = scale.ok().filter(|scale| *scale > 0);
        Ok(Self {
            scale: scale.ok_or(Error::Damaged)?.into(),
            zero: told.number("presentationTimeOffset").unwrap_or(0).into(),
            start: start.map(Arc::new),
            first: told.number("startNumber").unwrap_or(1),
            last: told.number("endNumber"),
            early: if is_whole { early } else { 0 },
            open: (!is_whole && early > 0).then_some(early),
            runs,
            files,
        })
    }

    /// What has to be loaded before it tells its parts.
    pub(super) fn needs(&self) -> impl Iterator<Item = &Place> {
        let (index, start) = match &self.files {
            Files::Index { index, is_webm } => {
                (Some(index), self.start.as_deref().filter(|_| *is_webm))
            }
            _ => (None, None),
        };
        index.into_iter().chain(start)
    }

    /// What to add to the times in the packets of a period that starts at `start`.
    pub(super) fn offset(&self, start: i128) -> i128 {
        start - self.zero * SECOND / self.scale
    }

    /// The parts of a period. `loaded` gives the bytes of what it [`needs`](Self::needs).
    pub(super) fn plan<'a>(
        &self,
        period: &Span,
        live: Option<Live>,
        loaded: impl Fn(&Place) -> Option<&'a [u8]>,
    ) -> Result<Vec<Planned>, Error> {
        match &self.files {
            Files::Whole(_) if period.end >= FAR => Err(Error::Damaged),
            Files::Whole(place) => Ok(Vec::from([Planned {
                number: 0,
                span: period.clone(),
                place: place.clone(),
            }])),
            Files::Index { index, is_webm } => {
                let bytes = loaded(index).ok_or(Error::NotLoaded)?;
                let parts = if *is_webm {
                    let start = self.start.as_deref().and_then(loaded);
                    webm::read_index(start.ok_or(Error::Damaged)?, bytes)?
                } else {
                    let at = index.range.as_ref().map_or(0, |range| range.start);
                    mp4::read_index(bytes, at)?
                };
                if parts.is_empty() {
                    return Err(Error::Unsupported);
                }
                let offset = self.offset(period.start);
                let parts = (0..).zip(parts).map(|(number, part)| Planned {
                    number,
                    span: nanoseconds(part.time.start) + offset
                        ..nanoseconds(part.time.end) + offset,
                    place: Place {
                        range: Some(part.range),
                        ..index.clone()
                    },
                });
                Ok(parts.collect())
            }
            Files::Template { .. } | Files::List(_) => self.plan_runs(period, live),
        }
    }

    fn plan_runs(&self, period: &Span, live: Option<Live>) -> Result<Vec<Planned>, Error> {
        let offset = self.offset(period.start);
        let time = |ticks: i128| offset + ticks * SECOND / self.scale;
        let mut parts = Vec::new();
        let mut number = i128::from(self.first);
        let mut next = self.zero;
        for (at, run) in self.runs.iter().enumerate() {
            let start = run.time.unwrap_or(next);
            let follows = self.runs.get(at + 1).and_then(|run| run.time);
            let count = match (run.count, follows) {
                (Some(count), _) => count,
                (None, Some(end)) => (end - start) / run.length,
                (None, None) => self.count_open(run.length, start, period, live),
            };
            let count = count.clamp(0, self.most());
            next = start.saturating_add(count.saturating_mul(run.length));
            if next > LAST {
                return Err(Error::Damaged);
            }
            let gone = live.map_or(0, |live| {
                let gone = (self.ticks(live.first, offset) - start).div_euclid(run.length);
                gone.max(count - LIVE).clamp(0, count)
            });
            if count - gone + parts.len() as i128 > MOST {
                return Err(Error::TooLarge);
            }
            for nth in gone..count {
                let start = start + nth * run.length;
                let number = u64::try_from(number + nth).map_err(|_| Error::Damaged)?;
                let Some(place) = self.file(number, start) else {
                    return Ok(parts);
                };
                parts.push(Planned {
                    number,
                    span: time(start)..time(start + run.length),
                    place,
                });
            }
            number += count;
        }
        Ok(parts)
    }

    fn ticks(&self, time: i128, offset: i128) -> i128 {
        ((time - offset) * self.scale).div_euclid(SECOND)
    }

    /// The parts of `length` from `start` on that there are now, or that the period has.
    fn count_open(&self, length: i128, start: i128, period: &Span, live: Option<Live>) -> i128 {
        let offset = self.offset(period.start);
        if let Some(live) = live.filter(|live| live.now < period.end) {
            return (self.ticks(live.now, offset) - start).div_euclid(length);
        }
        let left = self.ticks(period.end - ROUNDED, offset) - start;
        left.div_euclid(length) + 1
    }

    fn most(&self) -> i128 {
        match &self.files {
            Files::List(places) => places.len() as i128,
            _ => i128::MAX,
        }
    }

    /// The part with a number, which starts at `time`. `None` after the last.
    fn file(&self, number: u64, time: i128) -> Option<Place> {
        if self.last.is_some_and(|last| number > last) {
            return None;
        }
        match &self.files {
            Files::Template {
                base,
                name,
                id,
                bandwidth,
            } => {
                let name = fill(name, id, *bandwidth, number, time);
                Some(place(url::join(base, &name), None))
            }
            Files::List(places) => {
                let at = usize::try_from(number.checked_sub(self.first)?).ok()?;
                places.get(at).cloned()
            }
            Files::Index { .. } | Files::Whole(_) => None,
        }
    }
}

/// The elements that tell of the parts, the nearest first. What one does not tell, the next does.
#[derive(Clone, Copy)]
struct Told<'a>(&'a [&'a Element<'a>]);

impl<'a> Told<'a> {
    fn get(self, name: &str) -> Option<&'a str> {
        self.0.iter().find_map(|element| element.get(name))
    }

    fn number(self, name: &str) -> Option<u64> {
        self.get(name)?.parse().ok()
    }

    /// How early parts are there, in nanoseconds.
    fn early(self) -> i128 {
        let mut all = self.0.iter();
        let told = all.find(|element| element.get("availabilityTimeOffset").is_some());
        told.map_or(0, |element| read_early(element))
    }

    fn child(self, name: &str) -> Option<&'a Element<'a>> {
        self.0.iter().find_map(|element| element.child(name))
    }

    fn runs(self) -> Vec<Run> {
        let run = |time: Option<i128>, length: u64, count| {
            (length > 0).then(|| Run {
                time,
                length: length.into(),
                count,
            })
        };
        let Some(timeline) = self.child("SegmentTimeline") else {
            let length = self.number("duration").unwrap_or(0);
            return run(None, length, None).into_iter().collect();
        };
        let runs = timeline.all("S").filter_map(|told| {
            let number = |name| told.get(name)?.parse::<i64>().ok();
            let more = number("r").unwrap_or(0);
            let length = u64::try_from(number("d")?).ok()?;
            let count = (more >= 0).then(|| i128::from(more) + 1);
            run(number("t").map(i128::from), length, count)
        });
        runs.collect()
    }
}

fn read_list(told: Told<'_>, base: &str, has_no_length: bool) -> Files {
    let list = told
        .0
        .iter()
        .find(|list| list.child("SegmentURL").is_some());
    let parts = list.into_iter().flat_map(|list| list.all("SegmentURL"));
    let places = parts.map(|part| {
        let address = url::join(base, part.get("media").unwrap_or_default());
        place(address, part.get("mediaRange").and_then(range))
    });
    let mut places: Vec<_> = places.collect();
    // one part needs no length
    if has_no_length && places.len() == 1 {
        Files::Whole(places.remove(0))
    } else {
        Files::List(places)
    }
}

/// The `availabilityTimeOffset` of `element`. One that is always there, `INF`, tells nothing.
fn read_early(element: &Element<'_>) -> i128 {
    let seconds = element.get("availabilityTimeOffset");
    let seconds = seconds.and_then(|text| text.trim().parse::<f64>().ok());
    let time = seconds.and_then(|seconds| Duration::try_from_secs_f64(seconds).ok());
    time.map_or(0, nanoseconds)
}

fn is_webm(path: &[&Element<'_>]) -> bool {
    let kind = path.iter().find_map(|element| element.get("mimeType"));
    kind.is_some_and(|kind| kind.ends_with("/webm"))
}

fn place(url: String, range: Option<Range<u64>>) -> Place {
    Place {
        url,
        range,
        key: None,
    }
}

/// A range told as its first and last byte.
fn range(text: &str) -> Option<Range<u64>> {
    let (first, last) = text.split_once('-')?;
    let (first, last) = (first.trim().parse().ok()?, last.trim().parse::<u64>().ok()?);
    let end = last.checked_add(1)?;
    (first < end).then_some(first..end)
}

pub(super) fn nanoseconds(time: Duration) -> i128 {
    i64::try_from(time.as_nanos()).unwrap_or(i64::MAX).into()
}

/// The address that `name` is for a part, with what is between two `$` filled in.
fn fill(name: &str, id: &str, bandwidth: u64, number: u64, time: i128) -> String {
    let mut out = String::new();
    let mut rest = name;
    while let Some((before, after)) = rest.split_once('$') {
        out.push_str(before);
        let Some((field, after)) = after.split_once('$') else {
            out.push('$');
            rest = after;
            break;
        };
        rest = after;
        let (field, width) = field.split_once('%').unwrap_or((field, ""));
        let width = width
            .trim_end_matches(char::is_alphabetic)
            .parse()
            .unwrap_or(0);
        // a longer number than that is none
        let width = usize::min(width, 40);
        out.push_str(&match field {
            "" => "$".to_owned(),
            "RepresentationID" => id.to_owned(),
            "Bandwidth" => format!("{bandwidth:0width$}"),
            "Number" => format!("{number:0width$}"),
            "Time" => format!("{time:0width$}"),
            _ => String::new(),
        });
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::fill;

    #[test]
    fn it_fills_in_the_names_of_an_address() {
        let filled = |name| fill(name, "hd", 5000, 7, 90_000);
        assert_eq!(
            filled("$RepresentationID$/$Number%05d$.m4s"),
            "hd/00007.m4s"
        );
        assert_eq!(filled("$Bandwidth$-$Time$$$.m4s"), "5000-90000$.m4s");
        assert_eq!(filled("a$b"), "a$b");
    }
}
