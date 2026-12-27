//! TTML, the subtitles in XML that many broadcasters have: the profiles IMSC and EBU-TT-D, without
//! their colours and fonts.

use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;
use core::time::Duration;

use super::{Cue, LINE};
use crate::Error;
use crate::xml::{Element, Node};

/// Text that ends below this is shown at the bottom, as that of other formats is.
const LOW: f32 = 0.7;

/// The texts in the document `text`.
pub(super) fn read(text: &str) -> Result<Vec<Cue>, Error> {
    let root = Element::read(text)?;
    if root.name != "tt" {
        return Err(Error::Damaged);
    }
    let mut reader = Reader {
        clock: Clock::read(&root),
        regions: read_regions(&root),
        cues: Vec::new(),
    };
    if let Some(body) = root.child("body") {
        let all = Place {
            time: Duration::ZERO..Duration::MAX,
            region: None,
            keeps_spaces: keeps_spaces(&root).unwrap_or(false),
        };
        reader.walk(body, &all);
    }
    Ok(reader.cues)
}

struct Reader {
    clock: Clock,
    regions: Vec<Region>,
    cues: Vec<Cue>,
}

/// What an element has from those it is in.
#[derive(Clone)]
struct Place {
    time: Range<Duration>,
    /// Which of the regions.
    region: Option<usize>,
    keeps_spaces: bool,
}

impl Reader {
    /// `element` in one at `outer`.
    fn place(&self, element: &Element<'_>, outer: &Place) -> Place {
        let get = |name| self.clock.time(element.get_any(name)?);
        let start = outer
            .time
            .start
            .saturating_add(get("begin").unwrap_or_default());
        let end = get("end").map(|end| outer.time.start.saturating_add(end));
        let length = get("dur").map(|length| start.saturating_add(length));
        let ends = [Some(outer.time.end), end, length];
        let end = ends.into_iter().flatten().min().unwrap_or(outer.time.end);
        let region = element.get_any("region");
        let region = region.and_then(|id| self.regions.iter().position(|one| one.id == id));
        Place {
            time: start..end,
            region: region.or(outer.region),
            keeps_spaces: keeps_spaces(element).unwrap_or(outer.keeps_spaces),
        }
    }

    /// Reads the paragraphs in `element`.
    fn walk(&mut self, element: &Element<'_>, outer: &Place) {
        let place = self.place(element, outer);
        if element.name != "p" {
            for child in element.children() {
                if matches!(child.name, "div" | "p") {
                    self.walk(child, &place);
                }
            }
            return;
        }
        let mut texts = Vec::from([(place.time.clone(), String::new())]);
        self.write(element, &place, &mut texts);
        for (time, text) in texts {
            let text = text.trim();
            if !text.is_empty() && !time.is_empty() {
                let region = place.region.and_then(|at| self.regions.get(at));
                self.cues.push(Cue {
                    time,
                    text: text.into(),
                    top: region.and_then(|region| region.top(text)),
                });
            }
        }
    }

    /// Adds the words in `element` to `texts`. Those with times of their own are a text too.
    fn write(
        &self,
        element: &Element<'_>,
        place: &Place,
        texts: &mut Vec<(Range<Duration>, String)>,
    ) {
        for node in &element.nodes {
            match node {
                Node::Text(words) => {
                    push_words(last(texts, &place.time), words, place.keeps_spaces)
                }
                Node::Element(line) if line.name == "br" => {
                    let text = last(texts, &place.time);
                    text.truncate(text.trim_end_matches(' ').len());
                    text.push('\n');
                }
                Node::Element(span) if span.name == "span" => {
                    self.write(span, &self.place(span, place), texts);
                }
                Node::Element(_) => {}
            }
        }
    }
}

/// The text that what shows in `time` goes on with.
fn last<'a>(
    texts: &'a mut Vec<(Range<Duration>, String)>,
    time: &Range<Duration>,
) -> &'a mut String {
    let at = match texts.iter().rposition(|(other, _)| other == time) {
        // those before the paragraph's own are looked at once
        Some(at) if at == 0 || at + 1 == texts.len() => at,
        _ => {
            texts.push((time.clone(), String::new()));
            texts.len() - 1
        }
    };
    &mut texts[at].1
}

fn push_words(text: &mut String, words: &str, keeps_spaces: bool) {
    if keeps_spaces {
        text.push_str(words);
        return;
    }
    for letter in words.chars() {
        if !matches!(letter, ' ' | '\t' | '\r' | '\n') {
            text.push(letter);
        } else if !text.ends_with([' ', '\n']) {
            text.push(' ');
        }
    }
}

fn keeps_spaces(element: &Element<'_>) -> Option<bool> {
    element.get("xml:space").map(|space| space == "preserve")
}

/// The units that times are told in.
struct Clock {
    /// Frames and ticks in a second.
    frames: f64,
    ticks: f64,
}

impl Clock {
    fn read(root: &Element<'_>) -> Self {
        let number = |name| {
            let told = root.get_any(name)?.trim().parse::<f64>().ok();
            told.filter(|number| *number > 0.0)
        };
        let frames = number("frameRate");
        let share = root.get_any("frameRateMultiplier").and_then(|text| {
            let (over, under) = text.trim().split_once([' ', ':'])?;
            let share = over.trim().parse::<f64>().ok()? / under.trim().parse::<f64>().ok()?;
            (share > 0.0).then_some(share)
        });
        let frames_told = frames.unwrap_or(30.0) * share.unwrap_or(1.0);
        Self {
            frames: frames_told,
            ticks: number("tickRate").unwrap_or(if frames.is_some() { frames_told } else { 1.0 }),
        }
    }

    /// A time such as `00:00:01.5`, `00:00:01:12` with frames, or `1.5s`.
    fn time(&self, text: &str) -> Option<Duration> {
        let text = text.trim();
        let seconds = if text.contains(':') {
            let mut fields = text.split(':').map(|field| field.parse::<f64>().ok());
            let (hours, minutes) = (fields.next()??, fields.next()??);
            let seconds = fields.next()??;
            let frames = match text.splitn(4, ':').nth(3) {
                // parts of a frame can follow
                Some(frames) => frames.split('.').next()?.parse::<f64>().ok()?,
                None => 0.0,
            };
            hours * 3600.0 + minutes * 60.0 + seconds + frames / self.frames
        } else {
            let end = text.find(|c: char| c.is_ascii_alphabetic())?;
            let (number, unit) = text.split_at(end);
            let number = number.parse::<f64>().ok()?;
            match unit {
                "h" => number * 3600.0,
                "m" => number * 60.0,
                "s" => number,
                "ms" => number / 1000.0,
                "f" => number / self.frames,
                "t" => number / self.ticks,
                _ => return None,
            }
        };
        // to the microsecond, so that an end is the start that follows it
        let time = Duration::try_from_secs_f64(seconds).ok()?;
        let time = time.saturating_add(Duration::from_nanos(500));
        Some(time.saturating_sub(Duration::from_nanos((time.subsec_nanos() % 1000).into())))
    }
}

/// A place in the picture. Its sides are shares of the height.
struct Region {
    id: String,
    top: f32,
    bottom: f32,
    align: Align,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Align {
    Top,
    Middle,
    Bottom,
}

impl Region {
    /// Where `text` starts. `None` for at the bottom of the picture.
    fn top(&self, text: &str) -> Option<f32> {
        let lines = u16::try_from(text.lines().count()).unwrap_or(u16::MAX);
        let height = f32::from(lines) * LINE;
        let top = match self.align {
            Align::Top => self.top,
            Align::Middle => (self.top + self.bottom - height) / 2.0,
            Align::Bottom => self.bottom - height,
        };
        (top + height < LOW).then_some(top.clamp(0.0, 1.0))
    }
}

fn read_regions(root: &Element<'_>) -> Vec<Region> {
    let Some(head) = root.child("head") else {
        return Vec::new();
    };
    let styles = head.child("styling");
    let style = |id: &str| {
        let mut all = styles.into_iter().flat_map(|styles| styles.all("style"));
        all.find(|style| style.get("xml:id") == Some(id))
    };
    // how high the picture is in the units of lengths
    let second = |text: &str| text.split_whitespace().nth(1).map(String::from);
    let pixels = root.get_any("extent").and_then(second);
    let pixels = pixels.and_then(|height| height.strip_suffix("px")?.parse().ok());
    let rows = root.get_any("cellResolution").and_then(second);
    let rows = rows.and_then(|rows| rows.parse().ok()).unwrap_or(15.0);
    let share = |text: &str| {
        let height = second(text)?;
        let units = [("%", Some(100.0)), ("px", pixels), ("c", Some(rows))];
        let (number, whole) = units
            .iter()
            .find_map(|(unit, whole)| Some((height.strip_suffix(unit)?, *whole)))?;
        let share = number.parse::<f32>().ok()? / whole?;
        share.is_finite().then_some(share)
    };
    let layout = head.child("layout").into_iter();
    let regions = layout.flat_map(|layout| layout.all("region"));
    let regions = regions.filter_map(|region| {
        // its own, that of the styles in it, and of the one it names
        let get = |name: &str| {
            let inside = || region.all("style").find_map(|style| style.get_any(name));
            let named = || {
                let mut ids = region.get("style")?.split_whitespace();
                ids.find_map(|id| style(id)?.get_any(name))
            };
            region.get_any(name).or_else(inside).or_else(named)
        };
        let top = get("origin").and_then(share).unwrap_or(0.0);
        Some(Region {
            id: region.get("xml:id")?.into(),
            top,
            bottom: top + get("extent").and_then(share).unwrap_or(1.0 - top),
            align: match get("displayAlign") {
                Some("center") => Align::Middle,
                Some("after") => Align::Bottom,
                _ => Align::Top,
            },
        })
    });
    regions.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(time: u64) -> Duration {
        Duration::from_millis(time)
    }

    #[test]
    fn times_add_up_and_text_has_its_lines_and_place() {
        let file = r#"<?xml version="1.0"?>
            <tt:tt xmlns:tt="http://www.w3.org/ns/ttml" ttp:frameRate="25" ttp:tickRate="1000">
            <tt:head><tt:styling><tt:style xml:id="high" tts:origin="10% 20%" tts:extent="80% 20%"/></tt:styling>
              <tt:layout><tt:region xml:id="up" style="high"/>
              <tt:region xml:id="low" tts:origin="10% 10%" tts:extent="80% 80%" tts:displayAlign="after"/></tt:layout></tt:head>
            <tt:body begin="10s"><tt:div region="low">
              <tt:p begin="00:00:01:05" end="2500ms"> One &amp;
                <tt:span>two</tt:span> <tt:br/> three </tt:p>
              <tt:p begin="3000t" dur="1s" region="up">four</tt:p>
              <tt:p end="1s"><tt:metadata>no</tt:metadata> </tt:p>
              <tt:p begin="5s"><tt:span end="1s">five</tt:span><tt:span begin="1s" end="2s">six</tt:span></tt:p>
            </tt:div></tt:body></tt:tt>"#;
        let mut high = Cue::new(ms(13_000)..ms(14_000), "four");
        high.top = Some(0.2);
        let wanted = [
            Cue::new(ms(11_200)..ms(12_500), "One & two\nthree"),
            high,
            Cue::new(ms(15_000)..ms(16_000), "five"),
            Cue::new(ms(16_000)..ms(17_000), "six"),
        ];
        assert_eq!(read(file).as_deref(), Ok(&wanted[..]));
        assert_eq!(read("<html></html>"), Err(Error::Damaged));
    }

    #[test]
    fn frames_and_ticks_follow_the_rates_told() {
        let clock = |attributes: &str| {
            let text = alloc::format!("<tt {attributes}/>");
            let root = Element::read(&text).expect("an element");
            Clock::read(&root)
        };
        let film = clock(r#"ttp:frameRate="24" ttp:frameRateMultiplier="1000 1001""#);
        assert_eq!(film.time("24f"), Some(ms(1001)));
        assert_eq!(film.time("24t"), Some(ms(1001)));
        let plain = clock("");
        assert_eq!(plain.time("2t"), Some(ms(2000)));
        assert_eq!(plain.time("01:00:00:15"), Some(ms(3_600_500)));
        for text in ["", "1", "1x", "a:b:c", "-1s", "1e400s"] {
            assert_eq!(plain.time(text), None, "{text}");
        }
    }
}
