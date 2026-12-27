//! The `moov` box: the tracks of a sequence of pictures and where the pictures are.

use super::boxes::Reader;
use super::items::{Property, is_alpha};
use crate::Error;
use alloc::vec::Vec;

/// A picture in the file.
#[derive(Clone, Copy, Debug)]
pub(super) struct Sample {
    start: u64,
    len: u32,
    pub(super) delay_ms: u32,
}

impl Sample {
    pub(super) fn data<'a>(&self, file: &'a [u8]) -> Result<&'a [u8], Error> {
        let start = usize::try_from(self.start).map_err(|_| Error::Damaged)?;
        let rest = file.get(start..).ok_or(Error::Damaged)?;
        rest.get(..self.len as usize).ok_or(Error::Damaged)
    }
}

/// Pictures one after another.
#[derive(Default)]
pub(super) struct Track<'a> {
    id: u32,
    handler: &'a [u8],
    /// What it belongs to, and how.
    references: Vec<(&'a [u8], u32)>,
    /// Ticks of its time in a second.
    scale: u32,
    /// Ticks of the movie it takes, `None` for no end.
    duration: Option<u64>,
    /// Ticks of the movie after which it starts again.
    repeats_after: Option<u64>,
    /// Whether it tells how often it is shown.
    has_edits: bool,
    /// The units of AV1 before the first picture.
    pub(super) header: &'a [u8],
    pub(super) properties: Vec<Property<'a>>,
    tables: Tables<'a>,
}

/// Where the pictures are, as the file has it.
#[derive(Default)]
struct Tables<'a> {
    /// How long they are shown: a count and ticks.
    times: Reader<'a>,
    /// From which chunk on there are how many in one.
    runs: Reader<'a>,
    sizes: Reader<'a>,
    chunks: Reader<'a>,
    /// Whether chunks are at places of 8 bytes.
    wide: bool,
}

/// The pictures of a file, and those with their alpha.
pub(super) struct Tracks<'a> {
    pub(super) color: Track<'a>,
    pub(super) alpha: Option<Track<'a>>,
}

impl<'a> Tracks<'a> {
    /// Those in `moov`.
    pub(super) fn read(mut moov: Reader<'a>) -> Result<Self, Error> {
        let mut tracks = Vec::new();
        while let Some((kind, content)) = moov.next_box()? {
            // sound and video are not read
            if kind == b"trak" && matches!(read_handler(content), Some(b"pict" | b"auxv")) {
                tracks.push(Track::read(content)?);
            }
        }
        let color = tracks.iter().position(|track| track.handler == b"pict");
        // nothing but a video
        let color = tracks.swap_remove(color.ok_or(Error::Unsupported)?);
        let alpha = tracks
            .into_iter()
            .find(|track| track.is_alpha() && track.references.contains(&(b"auxl", color.id)));
        Ok(Self { color, alpha })
    }

    /// Whether the colours are times the alpha.
    pub(super) fn is_scaled(&self) -> bool {
        let alpha = self.alpha.as_ref();
        alpha.is_some_and(|alpha| self.color.references.contains(&(b"prem", alpha.id)))
    }
}

impl<'a> Track<'a> {
    fn read(content: Reader<'a>) -> Result<Self, Error> {
        let mut track = Self::default();
        track.read_boxes(content, 0)?;
        Ok(track)
    }

    /// Reads boxes, and those in them.
    fn read_boxes(&mut self, mut boxes: Reader<'a>, depth: u8) -> Result<(), Error> {
        /// `trak`, `mdia`, `minf` and `stbl`.
        const DEEPEST: u8 = 3;
        while let Some((kind, content)) = boxes.next_box()? {
            match kind {
                b"mdia" | b"minf" | b"stbl" | b"edts" if depth < DEEPEST => {
                    self.read_boxes(content, depth + 1)?;
                }
                b"tkhd" => self.read_head(content)?,
                b"tref" => self.read_references(content)?,
                b"elst" => self.read_edits(content)?,
                b"mdhd" => self.scale = read_scale(content)?,
                b"hdlr" => self.handler = after(content, 8)?.take(4)?,
                b"stsd" => self.read_entry(content)?,
                b"stts" => self.tables.times = after(content, 8)?,
                b"stsc" => self.tables.runs = after(content, 8)?,
                b"stsz" => self.tables.sizes = after(content, 4)?,
                b"stco" | b"co64" => {
                    self.tables.chunks = after(content, 8)?;
                    self.tables.wide = kind == b"co64";
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn read_head(&mut self, mut content: Reader<'a>) -> Result<(), Error> {
        let wide = content.version()?.0 == 1;
        content.take(if wide { 16 } else { 8 })?;
        self.id = content.u32()?;
        content.take(4)?;
        self.duration = read_time(&mut content, wide)?;
        Ok(())
    }

    fn read_references(&mut self, mut content: Reader<'a>) -> Result<(), Error> {
        while let Some((kind, mut to)) = content.next_box()? {
            // one track has no more than a few
            for _ in 0..(to.0.len() / 4).min(16) {
                self.references.push((kind, to.u32()?));
            }
        }
        Ok(())
    }

    fn read_edits(&mut self, mut content: Reader<'a>) -> Result<(), Error> {
        let (version, flags) = content.version()?;
        self.has_edits = true;
        if flags & 1 == 1 && content.u32()? == 1 {
            self.repeats_after = read_time(&mut content, version == 1)?;
        }
        Ok(())
    }

    fn read_entry(&mut self, content: Reader<'a>) -> Result<(), Error> {
        /// Bytes before the boxes of an entry, and of its header after the units.
        const FIXED: usize = 78;
        const CONFIG: usize = 4;
        let mut content = after(content, 8)?;
        let Some((b"av01", entry)) = content.next_box()? else {
            return Err(Error::Unsupported);
        };
        let mut entry = after(entry, FIXED)?;
        while let Some((kind, content)) = entry.next_box()? {
            if kind == b"av1C" {
                self.header = after(content, CONFIG)?.0;
            }
            // the role has another name here, and is the same
            let kind = if kind == b"auxi" { b"auxC" } else { kind };
            self.properties.push(Property::read(kind, content)?);
        }
        Ok(())
    }

    fn is_alpha(&self) -> bool {
        self.handler == b"auxv" && self.properties.iter().any(is_alpha)
    }

    /// Times it is shown again after the first, 0 for no end. `None` when it is not.
    pub(super) fn loop_count(&self) -> Option<u16> {
        if !self.has_edits {
            // not told, and others go on too
            return Some(0);
        }
        let part = self.repeats_after?.max(1);
        let Some(duration) = self.duration else {
            return Some(0);
        };
        let again = duration.div_ceil(part).saturating_sub(1);
        // more than can be told is as good as no end
        (again > 0).then(|| u16::try_from(again).unwrap_or(0))
    }

    /// Its pictures, no more than `most`.
    pub(super) fn samples(&self, most: usize) -> Result<Vec<Sample>, Error> {
        let Tables {
            mut times,
            mut runs,
            mut sizes,
            mut chunks,
            wide,
        } = self.tables;
        let scale = u64::from(self.scale.max(1));
        let (size, count) = (sizes.u32()?, sizes.u32()? as usize);
        let mut samples = Vec::new();
        // of one time, and until which chunk there are as many in each
        let (mut alike, mut ticks) = (0, 0);
        let (mut in_chunk, mut end) = (0, 1);
        let mut chunk = 0;
        while samples.len() < count.min(most) {
            chunk += 1;
            while chunk == end {
                let first = in_chunk == 0;
                if first {
                    runs.u32()?;
                }
                in_chunk = runs.u32()?;
                runs.u32()?;
                end = if runs.0.is_empty() { 0 } else { runs.u32()? };
                if in_chunk == 0 || end != 0 && end <= chunk {
                    return Err(Error::Damaged);
                }
            }
            let mut start = chunks.number(if wide { 8 } else { 4 })?;
            for _ in 0..in_chunk {
                if samples.len() == count.min(most) {
                    break;
                }
                while alike == 0 {
                    (alike, ticks) = (times.u32()?, times.u32()?);
                }
                alike -= 1;
                let len = if size > 0 { size } else { sizes.u32()? };
                let delay = (u64::from(ticks) * 1000 + scale / 2) / scale;
                samples.push(Sample {
                    start,
                    len,
                    delay_ms: u32::try_from(delay).unwrap_or(u32::MAX),
                });
                start = start.checked_add(len.into()).ok_or(Error::Damaged)?;
            }
        }
        Ok(samples)
    }
}

/// Whether one of the tracks in `moov` has pictures to show.
pub(super) fn has_pictures(mut moov: Reader<'_>) -> bool {
    while let Ok(Some((kind, content))) = moov.next_box() {
        if kind == b"trak" && read_handler(content) == Some(b"pict") {
            return true;
        }
    }
    false
}

/// What a track is for.
fn read_handler(track: Reader<'_>) -> Option<&[u8]> {
    let mut handler = after(find(find(track, b"mdia")?, b"hdlr")?, 8).ok()?;
    handler.take(4).ok()
}

fn find<'a>(mut boxes: Reader<'a>, wanted: &[u8]) -> Option<Reader<'a>> {
    while let Ok(Some((kind, content))) = boxes.next_box() {
        if kind == wanted {
            return Some(content);
        }
    }
    None
}

/// What is in a box after so many bytes.
fn after(mut content: Reader<'_>, bytes: usize) -> Result<Reader<'_>, Error> {
    content.take(bytes)?;
    Ok(content)
}

fn read_scale(mut content: Reader<'_>) -> Result<u32, Error> {
    let wide = content.version()?.0 == 1;
    content.take(if wide { 16 } else { 8 })?;
    content.u32()
}

/// A time of 4 or 8 bytes, `None` for the longest one, which has no end.
fn read_time(content: &mut Reader<'_>, wide: bool) -> Result<Option<u64>, Error> {
    let bytes = if wide { 8 } else { 4 };
    let time = content.number(bytes)?;
    Ok((time != u64::MAX >> (64 - 8 * bytes)).then_some(time))
}
