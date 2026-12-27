//! Which sound and subtitles of a stream are loaded.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::time::Duration;
use core::{mem, slice};
use std::time::Instant;

use super::{AHEAD, BEHIND, Other, Player, Stop, Told, change, lock, more, renew};
use crate::hls::{Main, Rendition};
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

    /// Loads the next subtitles, unless the picture or the sound has less than them ahead. Gives
    /// whether it did.
    pub(super) fn load_subtitles(
        &mut self,
        place: Duration,
        least: Duration,
    ) -> Result<bool, Stop> {
        let Some(line) = self.text.as_mut().map(|text| &mut text.line) else {
            return Ok(false);
        };
        let ahead = line.ahead(place);
        let next = line.next(place).filter(|_| ahead < AHEAD && ahead <= least);
        let Some(next) = next.cloned() else {
            return Ok(false);
        };
        let span = line.reach(&next, place);
        let is_whole = line.is_whole;
        let known = self.offsets.iter().find(|(era, _)| *era == next.part.era);
        let known = known.or(self.offsets.last()).map(|(_, offset)| *offset);
        // the first part of the picture tells it
        let Some(offset) = next.offset.or(known) else {
            return Ok(false);
        };
        let cues = if next.part.is_missing {
            Vec::new()
        } else {
            match self.once(|player| player.load_cues(&next, offset, is_whole)) {
                // it plays without them
                Err(Stop::Failed(_)) => Vec::new(),
                cues => cues?,
            }
        };
        let source = self.source()?;
        let start = place.saturating_sub(BEHIND);
        let played = self.played(&(start..start)).start;
        let cues = cues.into_iter().map(|cue| Cue {
            time: self.played(&cue.time),
            ..cue
        });
        let cues: Vec<_> = cues.filter(|cue| !cue.time.is_empty()).collect();
        if let Some(text) = &mut self.text {
            text.line.add(&span, slice::from_ref(&span), place);
            text.line.drop_before(start);
        }
        if !cues.is_empty() {
            let mut subtitles = source.subtitles();
            let all = Arc::make_mut(&mut subtitles);
            all.drop_before(played);
            cues.into_iter().for_each(|cue| all.add(cue));
            source.set_subtitles(subtitles);
        }
        Ok(true)
    }

    fn load_cues(&mut self, next: &Timed, offset: i64, is_whole: bool) -> Result<Vec<Cue>, Stop> {
        let mut start = self.text.as_mut().and_then(|text| text.start.take());
        if let Some(place) = &next.part.start
            && start.as_ref().is_none_or(|(old, _)| old != place)
        {
            start = Some((Arc::clone(place), self.load(place)?));
        }
        let data = self.load(&next.part.place)?;
        let head = start.as_ref().map_or(&[][..], |(_, bytes)| bytes);
        let cues = text::read(next, head, &data, offset, is_whole);
        if let Some(text) = &mut self.text {
            text.start = start;
        }
        Ok(cues)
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
