//! The manifests of DASH, as ISO/IEC 23009-1 has them.

mod segments;
mod time;

use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::time::Duration;

use super::line::Timed;
use crate::hls::{Main, Part, Place, Rendition, Variant, is_playable, is_rare};
use crate::xml::Element;
use crate::{Error, Track, url};
use segments::{FAR, Live, Planned, Segments, Span, nanoseconds};
use time::{read_date, read_length};

/// A longer time without a part is a gap.
const GAP: i128 = 50_000_000;
/// The group that all sound is in.
const SOUND: &str = "sound";
/// The one that all subtitles are in.
const SUBTITLES: &str = "subtitles";

/// Tells what time it is for the server.
#[derive(Clone, Debug)]
pub(super) enum Clock {
    /// Since the start of 1970.
    Now(Duration),
    /// A file with the date.
    At(String),
}

#[derive(Debug)]
pub(super) struct Manifest {
    pub(super) is_live: bool,
    /// How soon it can change. `None` when it does not.
    pub(super) update: Option<Duration>,
    /// Where newer ones are, when that is another address.
    pub(super) location: Option<String>,
    pub(super) clock: Option<Clock>,
    /// When a live stream began, since the start of 1970.
    pub(super) begun: Duration,
    /// How far from its end it should play, when told.
    pub(super) latency: Option<Duration>,
    /// Whether parts are told that are still made, when the server sends them as that goes on.
    pub(super) takes_open: bool,
    end: Option<Duration>,
    /// How long parts of a live stream stay.
    window: Option<Duration>,
    periods: Vec<Period>,
    /// What the lines can be asked for. The other periods have something like it.
    known: Vec<Kind>,
    /// The indexes loaded so far.
    loaded: Vec<(Place, Vec<u8>)>,
}

#[derive(Debug)]
struct Period {
    span: Span,
    representations: Vec<Representation>,
}

/// A track in one quality.
#[derive(Debug)]
struct Representation {
    kind: Kind,
    segments: Segments,
    /// Whether it needs a key.
    is_sealed: bool,
}

impl Representation {
    /// Whether it helps to have the start of a part. Subtitles are read as a whole.
    fn takes_open(&self) -> bool {
        self.kind.track != Track::Subtitles
    }
}

/// What tells a representation from others.
#[derive(Clone, Debug)]
struct Kind {
    id: String,
    /// Counts the sets of the period.
    set: usize,
    track: Track,
    /// Whether the sound is in the same parts as the picture.
    has_both: bool,
    bandwidth: u64,
    size: Option<(u32, u32)>,
    codecs: String,
    language: Option<String>,
    name: String,
    is_main: bool,
    /// Whether every part starts with a key frame.
    is_independent: bool,
}

impl Kind {
    /// The codec without its profile.
    fn family(&self) -> &str {
        self.codecs.split('.').next().unwrap_or_default()
    }

    /// Sorts what is less like `wanted` behind what is more.
    fn distance(&self, wanted: &Self) -> impl Ord + use<> {
        (
            self.language != wanted.language,
            self.family() != wanted.family(),
            self.bandwidth.abs_diff(wanted.bandwidth),
        )
    }
}

impl Manifest {
    /// Whether `text` looks like one.
    pub(super) fn is_in(text: &str) -> bool {
        text.trim_start_matches('\u{feff}')
            .trim_start()
            .starts_with('<')
    }

    /// Reads the manifest in `text`, which was loaded from `address`.
    pub(super) fn read(text: &str, address: &str) -> Result<Self, Error> {
        let root = Element::read(text)?;
        if root.name != "MPD" {
            return Err(Error::Damaged);
        }
        let length = |name| root.get(name).and_then(read_length);
        let end = length("mediaPresentationDuration");
        let is_live = root.get("type") == Some("dynamic");
        let location = root.child("Location");
        let mut manifest = Self {
            is_live,
            update: length("minimumUpdatePeriod"),
            location: location.map(|location| url::join(address, &location.text())),
            clock: root
                .all("UTCTiming")
                .find_map(|clock| read_clock(clock, address)),
            begun: root
                .get("availabilityStartTime")
                .and_then(read_date)
                .unwrap_or_default(),
            latency: read_latency(&root),
            takes_open: false,
            end,
            window: length("timeShiftBufferDepth"),
            periods: Vec::new(),
            known: Vec::new(),
            loaded: Vec::new(),
        };
        let base = base(address, &root);
        let mut next = Some(0);
        for period in root.all("Period") {
            let start = period.get("start").and_then(read_length).map(nanoseconds);
            // one that has no start yet is told early
            let Some(start) = start.or(next) else {
                continue;
            };
            if let Some(last) = manifest.periods.last_mut() {
                last.span.end = last.span.end.min(start);
            }
            let length = period.get("duration").and_then(read_length);
            next = length.map(|length| start + nanoseconds(length));
            manifest.periods.push(Period {
                span: start..next.unwrap_or(FAR),
                representations: read_period(period, &root, &base)?,
            });
        }
        if let (Some(last), Some(end)) = (manifest.periods.last_mut(), end) {
            last.span.end = last.span.end.min(nanoseconds(end));
        }
        manifest.known = manifest.kinds();
        Ok(manifest)
    }

    /// What there is to choose from: of the period that has the most of it.
    fn kinds(&self) -> Vec<Kind> {
        let pictures = |period: &&Period| {
            let all = period.representations.iter();
            all.filter(|one| one.kind.track == Track::Video).count()
        };
        // the first of those with the same
        let most = self.periods.iter().rev().max_by_key(pictures);
        let all = most.into_iter().flat_map(|period| &period.representations);
        all.map(|one| one.kind.clone()).collect()
    }

    /// A newer one takes over from `old`, so what was chosen stays that.
    pub(super) fn follow(&mut self, old: Self) {
        self.takes_open = old.takes_open;
        self.known = old.known;
        self.loaded = old.loaded;
    }

    /// The qualities, the least first. The addresses in it are the names of representations.
    pub(super) fn main(&self) -> Main {
        let of = |track| self.known.iter().filter(move |kind| kind.track == track);
        let first = |track| {
            // most have a decoder in the graphics card for H.264
            let best = of(track).min_by_key(|kind| {
                (
                    !kind.is_main,
                    is_rare(&kind.codecs),
                    track == Track::Video && !kind.codecs.starts_with("avc"),
                    kind.set,
                )
            });
            best.map(|kind| kind.set)
        };
        let sound = first(Track::Sound);
        let track = if first(Track::Video).is_some() {
            Track::Video
        } else {
            Track::Sound
        };
        let set = first(track);
        let mut main = Main::default();
        if track == Track::Video {
            main.renditions = of(Track::Sound)
                .filter(|kind| !self.is_worse(kind))
                .map(|kind| rendition(kind, SOUND, Some(kind.set) == sound))
                .collect();
        }
        let has_sound = !main.renditions.is_empty();
        let subtitles = of(Track::Subtitles).map(|kind| rendition(kind, SUBTITLES, false));
        main.renditions.extend(subtitles);
        let variants = of(track).filter(|kind| Some(kind.set) == set);
        main.is_independent = variants.clone().all(|kind| kind.is_independent);
        main.variants = variants
            .map(|kind| Variant {
                url: kind.id.clone(),
                bandwidth: kind.bandwidth,
                size: kind.size,
                codecs: kind.codecs.clone(),
                sound: (has_sound && !kind.has_both).then(|| SOUND.into()),
                subtitles: Some(SUBTITLES.into()),
            })
            .collect();
        main.variants.sort_by_key(|variant| variant.bandwidth);
        main
    }

    /// Whether another of its set is better sound.
    fn is_worse(&self, kind: &Kind) -> bool {
        let mut all = self.known.iter();
        all.any(|other| other.set == kind.set && other.bandwidth > kind.bandwidth)
    }

    /// Where the presentation starts.
    pub(super) fn start(&self) -> Duration {
        let first = self.periods.first().map_or(0, |period| period.span.start);
        duration(first)
    }

    /// What has to be [added](Self::add) before the [`parts`](Self::parts) of `id` are known.
    pub(super) fn needs(&self, id: &str) -> Vec<Place> {
        let all = self.chosen(id).into_iter().filter_map(|(_, one)| one);
        let places = all.flat_map(|one| one.segments.needs());
        let places = places.filter(|place| self.loaded(place).is_none());
        places.cloned().collect()
    }

    pub(super) fn add(&mut self, place: Place, bytes: Vec<u8>) {
        self.loaded.push((place, bytes));
    }

    fn loaded(&self, place: &Place) -> Option<&[u8]> {
        let mut found = self.loaded.iter().filter(|(other, _)| other == place);
        found.next().map(|(_, bytes)| bytes.as_slice())
    }

    /// The representation of each period for the one called `id`.
    fn chosen(&self, id: &str) -> Vec<(&Period, Option<&Representation>)> {
        let wanted = self.known.iter().find(|kind| kind.id == id);
        let choose = |period: &'_ Period| -> Option<usize> {
            let wanted = wanted?;
            let all = period.representations.iter().enumerate();
            let all = all.filter(|(_, one)| one.kind.track == wanted.track);
            let best =
                all.min_by_key(|(_, one)| (one.kind.id != wanted.id, one.kind.distance(wanted)));
            best.map(|(at, _)| at)
        };
        let periods = self.periods.iter();
        let chosen = periods.map(|period| {
            let at = choose(period);
            (period, at.and_then(|at| period.representations.get(at)))
        });
        chosen.collect()
    }

    /// Whether no parts follow at `now`, since the start of 1970.
    pub(super) fn is_over(&self, now: Duration) -> bool {
        let is_past = |end: Duration| self.begun.saturating_add(end) <= now;
        !self.is_live || self.update.is_none() && self.end.is_some_and(is_past)
    }

    /// How long before it is whole a part of the representation `id` can be loaded, when it comes
    /// as it is made.
    pub(super) fn early(&self, id: &str) -> Option<Duration> {
        if !self.takes_open || !self.is_live {
            return None;
        }
        let last = self.chosen(id).into_iter().rev().find_map(|(_, one)| one)?;
        let early = last.segments.open.filter(|_| last.takes_open())?;
        Some(duration(early))
    }

    /// The parts of the representation called `id` that there are at `now`, since the start of
    /// 1970. What it does not have is a missing part.
    pub(super) fn parts(&self, id: &str, now: Duration) -> Result<Vec<Timed>, Error> {
        let now = nanoseconds(now.saturating_sub(self.begun));
        let live = self.is_live.then(|| Live {
            now,
            first: self.window.map_or(0, |window| now - nanoseconds(window)),
        });
        let mut parts = Parts {
            parts: Vec::new(),
            end: (!self.is_live).then(|| nanoseconds(self.start())),
            era: 0,
        };
        for (era, (period, chosen)) in (0..).zip(self.chosen(id)) {
            parts.era = era;
            parts.fill(period.span.start);
            if let Some(chosen) = chosen {
                let segments = &chosen.segments;
                let open = segments
                    .open
                    .filter(|_| self.takes_open && chosen.takes_open());
                let early = segments.early + open.unwrap_or(0);
                let live = live.map(|live| Live {
                    now: live.now + early,
                    ..live
                });
                for planned in segments.plan(&period.span, live, |place| self.loaded(place))? {
                    parts.push(planned, &period.span, segments);
                }
            }
            if period.span.end < FAR && live.is_none_or(|live| period.span.end <= live.now) {
                parts.fill(period.span.end);
            }
        }
        Ok(parts.parts)
    }
}

fn rendition(kind: &Kind, group: &str, is_default: bool) -> Rendition {
    Rendition {
        track: kind.track,
        group: group.into(),
        name: kind.name.clone(),
        language: kind.language.clone(),
        is_default,
        is_forced: false,
        url: Some(kind.id.clone()),
    }
}

/// The parts so far.
struct Parts {
    parts: Vec<Timed>,
    /// Where they end. `None` before the first of a live stream.
    end: Option<i128>,
    era: u64,
}

impl Parts {
    /// Tells that there is nothing up to `end`.
    fn fill(&mut self, end: i128) {
        let Some(start) = self.end.filter(|start| end - start > GAP) else {
            return;
        };
        let nothing = Place {
            url: String::new(),
            range: None,
            key: None,
        };
        self.add(
            &(start..end),
            Part {
                is_missing: true,
                ..part(0, self.era, nothing)
            },
        );
    }

    fn push(&mut self, planned: Planned, period: &Span, segments: &Segments) {
        let span = planned.span.start.max(period.start)..planned.span.end.min(period.end);
        if span.is_empty() {
            return;
        }
        self.fill(span.start);
        self.add(
            &span,
            Part {
                start: segments.start.clone(),
                ..part(planned.number, self.era, planned.place)
            },
        );
        if let Some(last) = self.parts.last_mut() {
            last.offset = i64::try_from(segments.offset(period.start)).ok();
        }
    }

    fn add(&mut self, span: &Span, part: Part) {
        let start = duration(span.start);
        let duration = duration(span.end).saturating_sub(start);
        self.parts
            .push(Timed::new(start, Part { duration, ..part }));
        self.end = Some(span.end);
    }
}

fn part(number: u64, era: u64, place: Place) -> Part {
    Part {
        number,
        duration: Duration::ZERO,
        place,
        start: None,
        era,
        is_missing: false,
    }
}

fn duration(time: i128) -> Duration {
    Duration::from_nanos(u64::try_from(time.max(0)).unwrap_or(u64::MAX))
}

/// The address that those in `element` start from.
fn base(address: &str, element: &Element<'_>) -> String {
    let base = element.child("BaseURL").map(Element::text);
    url::join(address, &base.unwrap_or_default())
}

/// How far from the end of a live stream it should play.
fn read_latency(root: &Element<'_>) -> Option<Duration> {
    let mut all = root.all("ServiceDescription");
    let target = all.find_map(|service| service.child("Latency")?.get("target"));
    Some(Duration::from_millis(target?.parse().ok()?))
}

fn read_clock(clock: &Element<'_>, address: &str) -> Option<Clock> {
    let value = clock.get("value")?;
    match clock
        .get("schemeIdUri")?
        .strip_prefix("urn:mpeg:dash:utc:")?
    {
        "direct:2014" => read_date(value).map(Clock::Now),
        "http-iso:2014" | "http-xsdate:2014" => {
            // it can be several addresses
            let first = value.split_whitespace().next()?;
            Some(Clock::At(url::join(address, first)))
        }
        _ => None,
    }
}

/// The date in the file that a [`Clock::At`] tells of.
pub(super) fn read_now(text: &str) -> Option<Duration> {
    read_date(text)
}

/// Whether it needs a key.
fn is_sealed(element: &Element<'_>) -> bool {
    element.child("ContentProtection").is_some()
}

fn read_period(
    period: &Element<'_>,
    root: &Element<'_>,
    address: &str,
) -> Result<Vec<Representation>, Error> {
    let address = base(address, period);
    let mut all: Vec<Representation> = Vec::new();
    for (at, set) in period.all("AdaptationSet").enumerate() {
        if !is_plain(set) {
            continue;
        }
        let address = base(&address, set);
        for told in set.all("Representation").filter(|told| is_plain(told)) {
            let Some(kind) = read_kind(told, set, at, all.len()) else {
                continue;
            };
            let path = [told, set, period, root];
            let segments = Segments::read(&path, &base(&address, told), kind.bandwidth)?;
            all.push(Representation {
                kind,
                segments,
                is_sealed: is_sealed(set) || is_sealed(told),
            });
        }
    }
    // what needs no key is better
    let clear = Track::ALL.into_iter().filter(|track| {
        let mut of_track = all.iter().filter(|one| one.kind.track == *track);
        of_track.any(|one| !one.is_sealed)
    });
    let clear: Vec<_> = clear.collect();
    all.retain(|one| !one.is_sealed || !clear.contains(&one.kind.track));
    Ok(all)
}

/// Whether it is no more than it seems, such as pictures for fast forward.
fn is_plain(element: &Element<'_>) -> bool {
    // what this one tells is about colors
    let is_known = |property: &Element<'_>| {
        let scheme = property.get("schemeIdUri").unwrap_or_default();
        scheme.starts_with("urn:mpeg:mpegB:cicp:")
    };
    element.all("EssentialProperty").all(is_known)
}

/// `None` for one that is not played. `at` counts the sets, and `count` the representations.
fn read_kind(told: &Element<'_>, set: &Element<'_>, at: usize, count: usize) -> Option<Kind> {
    let get = |name| told.get(name).or_else(|| set.get(name));
    let kind = get("contentType").or_else(|| get("mimeType")?.split('/').next());
    let codecs = get("codecs").unwrap_or_default();
    let is_file = matches!(get("mimeType"), Some("text/vtt" | "application/ttml+xml"));
    // those of `im1i` are pictures
    let is_text = is_file
        || codecs.starts_with("wvtt")
        || codecs.starts_with("stpp") && !codecs.contains("im1i");
    let track = match kind? {
        "video" => Track::Video,
        "audio" => Track::Sound,
        "text" | "application" if is_text => Track::Subtitles,
        _ => return None,
    };
    if !is_playable(codecs) {
        return None;
    }
    let size = get("width").zip(get("height"));
    let is_main = |role: &Element<'_>| role.get("value") == Some("main");
    let language = get("lang");
    let name = match set.child("Label") {
        Some(label) => label.text(),
        None => {
            let language = language.unwrap_or_default();
            // such as a commentary
            let mut roles = set.all("Role").filter_map(|role| role.get("value"));
            let role = roles.find(|role| !["main", "subtitle", "dub", "alternate"].contains(role));
            role.map_or_else(|| language.into(), |role| format!("{language} ({role})"))
        }
    };
    Some(Kind {
        id: told
            .get("id")
            .map_or_else(|| format!("#{count}"), ToOwned::to_owned),
        set: at,
        track,
        has_both: track == Track::Video && codecs.contains("mp4a"),
        bandwidth: get("bandwidth")
            .and_then(|text| text.parse().ok())
            .unwrap_or(0),
        size: size.and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))),
        codecs: codecs.to_owned(),
        language: language.map(ToOwned::to_owned),
        name,
        is_main: set.all("Role").any(is_main),
        is_independent: matches!(get("startWithSAP"), Some("1" | "2")),
    })
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::vec::Vec;
    use core::time::Duration;

    use super::Manifest;
    use crate::Track;

    const AT: &str = "https://a.b/c/main.mpd";

    /// The addresses of the parts at `now`, and the seconds that they start at.
    fn parts(manifest: &Manifest, id: &str, now: u64) -> Vec<(String, u64)> {
        let parts = manifest.parts(id, Duration::from_secs(now)).expect("parts");
        let parts = parts.into_iter();
        parts
            .map(|part| (part.part.place.url, part.start.as_secs()))
            .collect()
    }

    #[test]
    fn periods_follow_each_other_and_a_gap_is_a_missing_part() {
        let text = r#"<MPD mediaPresentationDuration="PT20S"><BaseURL>v/</BaseURL>
            <Period duration="PT8S"><AdaptationSet contentType="video">
              <SegmentTemplate media="$RepresentationID$-$Number$" duration="4"/>
              <Representation id="a" bandwidth="1"/>
            </AdaptationSet></Period>
            <Period><AdaptationSet contentType="video">
              <SegmentTemplate media="$RepresentationID$-$Time$" presentationTimeOffset="100">
                <SegmentTimeline><S t="102" d="5" r="1"/></SegmentTimeline>
              </SegmentTemplate>
              <Representation id="far" bandwidth="9"/><Representation id="near" bandwidth="2"/>
            </AdaptationSet></Period></MPD>"#;
        let manifest = Manifest::read(text, AT).expect("a manifest");
        let main = manifest.main();
        assert_eq!(main.variants.len(), 2);
        let told = parts(&manifest, &main.variants[0].url, 0);
        let starts: Vec<_> = told.iter().map(|(_, start)| *start).collect();
        assert_eq!(starts, [0, 4, 8, 10, 15]);
        assert_eq!(told[0].0, "https://a.b/c/v/a-1");
        assert_eq!(told[2].0, "");
        assert_eq!(told[3].0, "https://a.b/c/v/near-102");
    }

    #[test]
    fn it_tells_the_languages_of_sound_and_subtitles() {
        let text = r#"<MPD mediaPresentationDuration="PT4S"><Period>
            <AdaptationSet contentType="video"><Representation id="v"/></AdaptationSet>
            <AdaptationSet contentType="audio" lang="en"><Representation id="a"/></AdaptationSet>
            <AdaptationSet contentType="audio" lang="en"><Role value="commentary"/>
              <Representation id="b"/></AdaptationSet>
            <AdaptationSet mimeType="application/mp4" codecs="stpp.ttml.im1i" lang="de">
              <Representation id="s"/></AdaptationSet>
            <AdaptationSet mimeType="application/mp4" codecs="stpp.ttml.im1t" lang="de">
              <Representation id="t"/></AdaptationSet>
            </Period></MPD>"#;
        let main = Manifest::read(text, AT).expect("a manifest").main();
        let all = main.renditions.iter().map(|one| (one.track, &*one.name));
        let all: Vec<_> = all.collect();
        let (sound, text) = (Track::Sound, Track::Subtitles);
        assert_eq!(
            all,
            [(sound, "en"), (sound, "en (commentary)"), (text, "de")]
        );
        assert_eq!(main.renditions[2].url.as_deref(), Some("t"));
    }

    #[test]
    fn a_live_stream_has_the_parts_that_are_done() {
        let text = r#"<MPD type="dynamic" availabilityStartTime="1970-01-01T00:01:40Z"
              timeShiftBufferDepth="PT10S"><Period start="PT0S">
            <AdaptationSet contentType="video">
              <SegmentTemplate media="$Number$" duration="4" startNumber="0"/>
              <Representation id="a"/>
            </AdaptationSet></Period></MPD>"#;
        let manifest = Manifest::read(text, AT).expect("a manifest");
        assert!(parts(&manifest, "a", 103).is_empty());
        let told = parts(&manifest, "a", 100 + 21);
        assert_eq!(told.first().expect("a part").1, 8);
        assert_eq!(told.last().expect("a part").1, 16);
        assert!(!manifest.is_over(Duration::from_secs(1000)));
    }

    #[test]
    fn parts_come_early_when_the_server_sends_them_as_they_are_made() {
        let text = r#"<MPD type="dynamic" availabilityStartTime="1970-01-01T00:00:00Z">
            <ServiceDescription><Latency target="3000"/></ServiceDescription><Period start="PT0S">
            <AdaptationSet contentType="video">
              <SegmentTemplate media="$Number$" duration="4" availabilityTimeOffset="3"
                availabilityTimeComplete="false"/>
              <Representation id="open"/>
              <Representation id="whole"><SegmentTemplate availabilityTimeComplete="true"/></Representation>
            </AdaptationSet></Period></MPD>"#;
        let mut manifest = Manifest::read(text, AT).expect("a manifest");
        let count = |manifest: &Manifest, id, now| parts(manifest, id, now).len();
        assert_eq!(count(&manifest, "open", 9), 2, "it takes whole parts only");
        assert_eq!(manifest.early("open"), None);
        manifest.takes_open = true;
        assert_eq!(count(&manifest, "open", 8), 2);
        assert_eq!(count(&manifest, "open", 9), 3);
        assert_eq!(count(&manifest, "whole", 9), 3);
        assert_eq!(manifest.early("open"), Some(Duration::from_secs(3)));
        assert_eq!(manifest.early("whole"), None);
        assert_eq!(manifest.latency, Some(Duration::from_secs(3)));
    }

    #[test]
    fn it_offers_only_what_it_can_play() {
        let text = r#"<MPD mediaPresentationDuration="PT4S"><Period>
            <AdaptationSet mimeType="video/mp4" codecs="hvc1.1"><Representation id="1"/></AdaptationSet>
            <AdaptationSet mimeType="video/mp4" codecs="avc1.64001e">
              <EssentialProperty schemeIdUri="http://dashif.org/guidelines/trickmode"/>
              <Representation id="2"/></AdaptationSet>
            <AdaptationSet mimeType="video/mp4" codecs="avc1.64001e"><Representation id="3"/>
              <Representation id="4"><ContentProtection/></Representation></AdaptationSet>
            <AdaptationSet mimeType="audio/mp4" codecs="ec-3"><Representation id="5"/></AdaptationSet>
            <AdaptationSet mimeType="audio/mp4" codecs="mp4a.40.2" lang="ko">
              <Representation id="6" bandwidth="1"/><Representation id="7" bandwidth="2"/>
            </AdaptationSet></Period></MPD>"#;
        let main = Manifest::read(text, AT).expect("a manifest").main();
        let pictures: Vec<_> = main.variants.iter().map(|one| one.url.as_str()).collect();
        assert_eq!(pictures, ["3"]);
        assert_eq!(main.renditions.len(), 1);
        assert_eq!(main.renditions[0].track, Track::Sound);
        assert_eq!(main.renditions[0].url.as_deref(), Some("7"));
    }
}
