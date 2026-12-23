//! The cues: where the clusters of a file are, for loading just some of them.

use alloc::vec::Vec;
use core::iter::once;
use core::time::Duration;

use super::{Children, DURATION, INFO, SEGMENT, TIMECODE_SCALE, float, header, uint};
use crate::Error;
use crate::load::Indexed;

const CUES: u32 = 0x1C53_BB6B;
const CUE: u32 = 0xBB;
const TIME: u32 = 0xB3;
const POSITIONS: u32 = 0xB7;
const CLUSTER: u32 = 0xF1;

/// When the clusters play that `cues` tells, and where they are. `start` is what the file starts
/// with, up to its tracks.
pub(crate) fn read_index(start: &[u8], cues: &[u8]) -> Result<Vec<Indexed>, Error> {
    let file = File::read(start).ok_or(Error::Damaged)?;
    let cues = child(cues, CUES).ok_or(Error::Damaged)?;
    let mut starts = Vec::new();
    for (_, cue) in Children(cues).filter(|(id, _)| *id == CUE) {
        let time = child(cue, TIME).map(uint).ok_or(Error::Damaged)?;
        let place = child(cue, POSITIONS).and_then(|positions| child(positions, CLUSTER));
        let place = place.map(uint).ok_or(Error::Damaged)?;
        starts.push((file.time(time), file.data.saturating_add(place)));
    }
    // each track can have its own cue for a cluster
    starts.dedup_by_key(|(_, place)| *place);
    let ends = starts.iter().skip(1).copied();
    let ends: Vec<_> = ends.chain(once((file.duration, file.end))).collect();
    let parts = starts.into_iter().zip(ends);
    let parts = parts.map(|((time, place), (end, next))| Indexed {
        time: time..end.max(time),
        range: place..next,
    });
    Ok(parts.collect())
}

fn child(data: &[u8], wanted: u32) -> Option<&[u8]> {
    Children(data).find_map(|(id, data)| (id == wanted).then_some(data))
}

/// What the start of a file tells of all of it.
struct File {
    /// Where the data is that places count from, and where it ends.
    data: u64,
    end: u64,
    /// Nanoseconds in a tick.
    scale: u64,
    duration: Duration,
}

impl File {
    fn read(start: &[u8]) -> Option<Self> {
        let (_, len, used) = header(start)?;
        let before = used.checked_add(usize::try_from(len?).ok()?)?;
        let (id, len, used) = header(start.get(before..)?)?;
        let data = before + used;
        let info = child(&start[data..], INFO).filter(|_| id == SEGMENT)?;
        let mut file = Self {
            data: data as u64,
            end: (data as u64).checked_add(len?)?,
            scale: child(info, TIMECODE_SCALE).map_or(1_000_000, uint),
            duration: Duration::ZERO,
        };
        let ticks = child(info, DURATION).and_then(float).unwrap_or(0.0);
        let seconds = ticks * file.scale as f64 / 1e9;
        file.duration = Duration::try_from_secs_f64(seconds).unwrap_or_default();
        Some(file)
    }

    fn time(&self, ticks: u64) -> Duration {
        Duration::from_nanos(ticks.saturating_mul(self.scale))
    }
}
