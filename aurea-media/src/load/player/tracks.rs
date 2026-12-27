//! Which sound and subtitles of a stream are loaded.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Range;
use core::time::Duration;
use core::{mem, slice};
use std::time::Instant;

use super::{AHEAD, BEHIND, Other, Player, Stop, TEXT, Told, change, lock, more, renew};
use crate::hls::{Main, Rendition};
use crate::load::job::{Job, News};
use crate::load::line::{Line, Timed, numbers, timed};
use crate::load::text::{self, Text};
use crate::subtitles::{Cue, Subtitles};
use crate::{Label, Track, Tracks};

/// What there is to choose from, and what was chosen. `None` for the sound is the one that plays
/// when nobody chooses.
#[derive(Default)]
pub(super) struct Choice {
    sounds: Vec<Rendition>,
    subtitles: Vec<Rendition>,
    pub(super) sound: Option<usize>,
    text: Option<usize>,
}

impl Choice {
    pub(super) fn new(main: &Main) -> Self {
        Self {
            sounds: renditions(main, Track::Sound),
            subtitles: renditions(main, Track::Subtitles),
            ..Self::default()
        }
    }

    pub(super) fn tracks(&self) -> Tracks {
        let labels = |all: &[Rendition]| {
            let labels = all.iter().map(|one| Label {
                name: one.name.clone(),
                language: one.language.clone(),
                is_default: one.is_default,
            });
            labels.collect()
        };
        Tracks {
            sounds: labels(&self.sounds),
            subtitles: labels(&self.subtitles),
        }
    }
}

/// Those of `track` that go with a variant. What is in several groups or codecs is there once.
fn renditions(main: &Main, track: Track) -> Vec<Rendition> {
    let mut all: Vec<Rendition> = Vec::new();
    for one in &main.renditions {
        let is_used = main.variants.iter().any(|variant| {
            let group = match track {
                Track::Subtitles => &variant.subtitles,
                _ => &variant.sound,
            };
            group.as_ref() == Some(&one.group)
        });
        if one.track != track || !is_used || one.is_forced {
            continue;
        }
        match all.iter_mut().find(|other| is_like(other, one)) {
            Some(known) if one.is_default && !known.is_default => *known = one.clone(),
            Some(_) => {}
            None => all.push(one.clone()),
        }
    }
    all
}

fn is_like(a: &Rendition, b: &Rendition) -> bool {
    a.name == b.name && a.language == b.language
}

impl Player {
    /// The playlist with the sound of a variant, when it is not in its parts.
    pub(super) fn sound_url(&self, variant: usize) -> Option<String> {
        let group = self.main.variants.get(variant)?.sound.as_ref()?;
        let sounds = || {
            let all = self.main.renditions.iter();
            all.filter(|one| one.track == Track::Sound && one.group == *group)
        };
        let wanted = self.choice.sound.and_then(|at| self.choice.sounds.get(at));
        let chosen = wanted.and_then(|wanted| {
            let same = sounds().find(|one| *one == wanted);
            same.or_else(|| sounds().find(|one| is_like(one, wanted)))
        });
        let sound = chosen
            .or_else(|| sounds().find(|one| one.is_default))
            .or_else(|| sounds().next())?;
        sound.url.clone()
    }

    /// Loads the tracks that were picked since the last step. One that does not load is not picked.
    pub(super) fn change_tracks(&mut self) -> Result<(), Stop> {
        let (sound, text) = {
            let menu = lock(&self.menu);
            (menu.sound, menu.text)
        };
        if sound != self.choice.sound {
            let old = mem::replace(&mut self.choice.sound, sound);
            match self.change_sound() {
                Err(Stop::Failed(_)) => {
                    self.choice.sound = old;
                    lock(&self.menu).sound = old;
                }
                done => done?,
            }
        }
        if text != self.choice.text {
            self.choice.text = text;
            self.text = None;
            self.source()?.set_subtitles(Subtitles::default());
            match self.open_text(text) {
                Err(Stop::Failed(_)) => {
                    self.choice.text = None;
                    lock(&self.menu).text = None;
                }
                done => done?,
            }
        }
        Ok(())
    }

    /// Goes on with the sound that is chosen now.
    fn change_sound(&mut self) -> Result<(), Stop> {
        let url = self.sound_url(self.current);
        let now = (self.lines.len() > 1).then(|| self.lines[0].url.clone());
        match url {
            url if url == now => Ok(()),
            Some(url) => {
                let told = self.load_told(&url)?;
                self.take_sound((told, url), true)
            }
            None => self.take_sound_of_picture(),
        }
    }

    /// Takes the sound from a playlist of its own from now on. When it `is_other`, it replaces what
    /// is loaded and did not play.
    pub(super) fn take_sound(&mut self, sound: Other, is_other: bool) -> Result<(), Stop> {
        if self.lines.len() > 1 {
            change(&mut self.lines[0], sound);
            if is_other {
                self.lines[0].cancel();
                self.lines[0].again();
            }
            return Ok(());
        }
        let (told, url) = sound;
        let source = self.source()?;
        let mut line = beside(&self.lines[0], url, told);
        // there are two at most
        line.buffer = 1 - self.lines[0].buffer;
        if line.buffer < self.buffers {
            let buffer = source.buffer(line.buffer);
            buffer.abort();
            buffer.remove(Duration::ZERO..Duration::MAX);
        } else {
            source.add_buffer();
            self.buffers += 1;
        }
        source.read_sound(line.buffer);
        self.lines.insert(0, line);
        Ok(())
    }

    /// Takes the sound that is in the parts of the picture.
    fn take_sound_of_picture(&mut self) -> Result<(), Stop> {
        let [place, _] = self.places()?;
        self.lines.remove(0);
        let source = self.source()?;
        let line = &mut self.lines[0];
        source.read_sound(line.buffer);
        let there = source.buffer(line.buffer).buffered(Track::Sound);
        if !there.iter().any(|range| range.contains(&place)) {
            line.again();
        }
        Ok(())
    }

    fn open_text(&mut self, text: Option<usize>) -> Result<(), Stop> {
        let text = text.and_then(|at| self.choice.subtitles.get(at));
        if let Some(url) = text.and_then(|text| text.url.clone()) {
            let told = self.once(|player| player.load_told(&url))?;
            let picture = &self.lines[self.lines.len() - 1];
            self.text = Some(Text::new(beside(picture, url, told)));
        }
        Ok(())
    }

    /// Loads the next subtitles, unless the picture or the sound has less than them ahead, when
    /// `least` tells that. Gives whether it did something.
    pub(super) fn load_subtitles(
        &mut self,
        place: Duration,
        least: Option<Duration>,
    ) -> Result<bool, Stop> {
        let Some(line) = self.text.as_mut().map(|text| &mut text.line) else {
            return Ok(false);
        };
        if !line.keeps(place) {
            line.cancel();
        }
        if line.job.is_some() {
            return self.take_text(place);
        }
        let ahead = line.ahead(place);
        let is_first = least.is_none_or(|least| ahead <= least);
        let next = line.next(place).filter(|_| ahead < AHEAD && is_first);
        let Some(next) = next.cloned() else {
            return Ok(false);
        };
        let span = line.reach(&next, place);
        // the first part of the picture tells it
        if self.text_offset(&next).is_none() {
            return Ok(false);
        }
        if next.part.is_missing || !self.load_text_start(&next)? {
            self.show(Vec::new(), &span, place)?;
            return Ok(true);
        }
        // asked for once: the picture is more important
        let (job, order) = Job::new(next, span, self.source.clone(), 1);
        if let Some(text) = &mut self.text {
            text.line.job = Some(job);
        }
        self.run_order(TEXT, order);
        self.take_text(place)?;
        Ok(true)
    }

    fn text_offset(&self, next: &Timed) -> Option<i64> {
        let known = self.offsets.iter().find(|(era, _)| *era == next.part.era);
        let known = known.or(self.offsets.last()).map(|(_, offset)| *offset);
        next.offset.or(known)
    }

    /// Loads what comes before the packets of `next`, when it has something else than the last. Gives
    /// whether it is there.
    fn load_text_start(&mut self, next: &Timed) -> Result<bool, Stop> {
        let old = self.text.as_ref().and_then(|text| text.start.as_ref());
        let Some(place) = &next.part.start else {
            return Ok(true);
        };
        if old.is_some_and(|(old, _)| old == place) {
            return Ok(true);
        }
        match self.once(|player| player.load(place)) {
            Ok(bytes) => {
                if let Some(text) = &mut self.text {
                    text.start = Some((Arc::clone(place), bytes));
                }
                Ok(true)
            }
            // it plays without them
            Err(Stop::Failed(_)) => Ok(false),
            Err(stop) => Err(stop),
        }
    }

    /// Takes what came of the subtitles that load. Gives whether something did.
    fn take_text(&mut self, place: Duration) -> Result<bool, Stop> {
        let mut has_news = false;
        loop {
            let line = self.text.as_mut().map(|text| &mut text.line);
            let Some(line) = line else { break };
            let Some(news) = line.job.as_ref().and_then(Job::hear) else {
                break;
            };
            has_news = true;
            let is_there = match news {
                News::Bytes(bytes, _) => {
                    if let Some(job) = &mut line.job {
                        job.kept.extend(bytes);
                    }
                    continue;
                }
                News::Again => continue,
                News::Done(_) => true,
                News::Failed(_) => false,
            };
            let Some(job) = line.job.take() else { break };
            let span = job.span.clone();
            let cues = if is_there {
                self.read_cues(job)?
            } else {
                Vec::new()
            };
            self.show(cues, &span, place)?;
        }
        Ok(has_news)
    }

    fn read_cues(&mut self, job: Job) -> Result<Vec<Cue>, Stop> {
        let place = &job.next.part.place;
        let data = match self.once(|player| player.unseal(place, job.kept)) {
            Err(Stop::Failed(_)) => return Ok(Vec::new()),
            data => data?,
        };
        let offset = self.text_offset(&job.next).unwrap_or_default();
        let Some(text) = &self.text else {
            return Ok(Vec::new());
        };
        let start = text
            .start
            .as_ref()
            .filter(|_| job.next.part.start.is_some());
        let start = start.map_or(&[][..], |(_, bytes)| bytes);
        let is_whole = text.line.is_whole;
        Ok(text::read(&job.next, start, &data, offset, is_whole))
    }

    /// Adds `cues`, all there are in `span`.
    fn show(
        &mut self,
        cues: Vec<Cue>,
        span: &Range<Duration>,
        place: Duration,
    ) -> Result<(), Stop> {
        let source = self.source()?;
        let start = place.saturating_sub(BEHIND);
        let played = self.played(&(start..start)).start;
        let cues = cues.into_iter().map(|cue| Cue {
            time: self.played(&cue.time),
            ..cue
        });
        let cues: Vec<_> = cues.filter(|cue| !cue.time.is_empty()).collect();
        if let Some(text) = &mut self.text {
            text.line.add(span, slice::from_ref(span), place);
            text.line.drop_before(start);
        }
        if !cues.is_empty() {
            let mut subtitles = source.subtitles();
            let all = Arc::make_mut(&mut subtitles);
            all.drop_before(played);
            cues.into_iter().for_each(|cue| all.add(cue));
            source.set_subtitles(subtitles);
        }
        Ok(())
    }

    /// Looks for new subtitles in a live stream, when the last look is this long ago.
    pub(super) fn renew_text(&mut self, wait: Duration) -> Result<(), Stop> {
        let text = self.text.as_ref();
        let Some(text) = text.filter(|text| text.looked.elapsed() >= wait) else {
            return Ok(());
        };
        let url = text.line.url.clone();
        match self.once(|player| player.load_told(&url)) {
            Ok(told) => {
                if let Some(text) = &mut self.text {
                    renew(&mut text.line, told);
                    text.looked = Instant::now();
                }
                Ok(())
            }
            Err(Stop::Failed(_)) => Ok(()),
            Err(stop) => Err(stop),
        }
    }

    /// Does `load` without asking again for what does not come: the picture is more important.
    pub(super) fn once<T>(
        &mut self,
        load: impl FnOnce(&mut Self) -> Result<T, Stop>,
    ) -> Result<T, Stop> {
        let tries = mem::replace(&mut self.tries, 1);
        let loaded = load(self);
        self.tries = tries;
        loaded
    }
}

/// A line that plays with `other`, which has its place in the stream.
fn beside(other: &Line, url: String, told: Told) -> Line {
    let media = match told {
        Told::Media(media) => media,
        Told::Timed(parts, is_over) => return Line::new(url, parts, is_over),
    };
    let parts = if media.is_over && other.is_whole {
        timed(&media, 0, Duration::ZERO)
    } else {
        let start = |number| {
            let mut parts = other.parts.iter();
            parts.find(|part| part.part.number == number)
        };
        let shared = numbers(&media).find_map(|number| Some((number, start(number)?.start)));
        let first = numbers(&media).next().unwrap_or(0);
        let (first, start) = shared.unwrap_or((first, other.end()));
        timed(&media, first, start)
    };
    let mut line = Line::new(url, parts, media.is_over);
    line.more = more(&media);
    line
}
