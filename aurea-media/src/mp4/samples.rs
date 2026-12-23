//! Where each packet of a track is and when it shows, from the tables that describe it.

use alloc::vec::Vec;

use super::boxes::{entries, find, pair, u32_at};
use crate::Error;

/// The most samples taken when no table lists them: four days of AAC.
const MAX_SAMPLES: usize = 1 << 24;

#[derive(Clone, Copy, Debug)]
pub(super) struct Sample {
    pub(super) at: u64,
    /// When it shows, in ticks of the track.
    pub(super) time: i64,
    /// The earliest such time from this one on.
    pub(super) earliest: i64,
    pub(super) len: u32,
}

/// The packets of a track or of a part of it, in decoding order.
#[derive(Clone, Debug)]
pub(super) struct Samples {
    pub(super) all: Vec<Sample>,
    /// The tick the first is decoded at, and the one after the last.
    pub(super) start: i64,
    pub(super) end: i64,
    /// Those decoding can start at, `None` when it can at each.
    keys: Option<Vec<u32>>,
}

/// Values that each hold for a number of samples.
struct Runs<'a> {
    entries: &'a [[u8; 8]],
    left: u32,
    value: u32,
}

impl<'a> Runs<'a> {
    fn new(entries: &'a [[u8; 8]]) -> Self {
        Self {
            entries,
            left: 0,
            value: 0,
        }
    }
}

impl Iterator for Runs<'_> {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        while self.left == 0 {
            let (entry, rest) = self.entries.split_first()?;
            (self.left, self.value) = pair(*entry);
            self.entries = rest;
        }
        self.left -= 1;
        Some(self.value)
    }
}

impl Samples {
    /// None yet, to be decoded from `start` on.
    pub(super) fn empty(start: i64) -> Self {
        Self {
            all: Vec::new(),
            start,
            end: start,
            keys: Some(Vec::new()),
        }
    }

    /// Decoding can start at the one at `index`, which is after those before.
    pub(super) fn add_key(&mut self, index: u32) {
        self.keys.get_or_insert_default().push(index);
    }

    /// Fills in the earliest time from each on.
    pub(super) fn find_earliest(&mut self) {
        let mut earliest = i64::MAX;
        for sample in self.all.iter_mut().rev() {
            earliest = earliest.min(sample.time);
            sample.earliest = earliest;
        }
    }

    /// Reads the tables in `stbl`.
    pub(super) fn read(table: &[u8]) -> Result<Self, Error> {
        let sizes = find(table, b"stsz").ok_or(Error::Unsupported)?;
        let sample = |len| Sample {
            at: 0,
            time: 0,
            earliest: 0,
            len,
        };
        let mut all = Vec::new();
        let placed = placed(table)?;
        let mut reserve = |count| {
            if count > placed {
                return Err(Error::Damaged);
            }
            all.try_reserve_exact(count).map_err(|_| Error::TooLarge)
        };
        match u32_at(sizes, 4).ok_or(Error::Damaged)? {
            0 => {
                let sizes: &[[u8; 4]] = entries(sizes, 8)?;
                reserve(sizes.len())?;
                all.extend(sizes.iter().map(|len| sample(u32::from_be_bytes(*len))));
            }
            // one size for all
            len => {
                let count = u32_at(sizes, 8).ok_or(Error::Damaged)?;
                let count = usize::try_from(count).unwrap_or(usize::MAX);
                if count > MAX_SAMPLES {
                    return Err(Error::TooLarge);
                }
                reserve(count)?;
                all.resize(count, sample(len));
            }
        }
        place(&mut all, table)?;
        let end = time(&mut all, table)?;
        let keys = match find(table, b"stss") {
            Some(keys) => {
                let keys: &[[u8; 4]] = entries(keys, 4)?;
                // counted from 1
                let keys = keys.iter().map(|key| u32::from_be_bytes(*key));
                Some(keys.filter_map(|key| key.checked_sub(1)).collect())
            }
            None => None,
        };
        let mut samples = Self {
            all,
            start: 0,
            end,
            keys,
        };
        samples.find_earliest();
        Ok(samples)
    }

    /// The last sample decoding can start at that shows at or before `time`, or the first.
    pub(super) fn key_before(&self, time: i64) -> usize {
        self.key_until(time).unwrap_or(0)
    }

    /// As [`key_before`](Self::key_before), `None` when there is none.
    pub(super) fn key_until(&self, time: i64) -> Option<usize> {
        let early = |at: usize| self.all.get(at).is_some_and(|sample| sample.time <= time);
        match &self.keys {
            Some(keys) => {
                let index = |key: u32| usize::try_from(key).unwrap_or(usize::MAX);
                let count = keys.partition_point(|&key| early(index(key)));
                count.checked_sub(1).map(|at| index(keys[at]))
            }
            // the first that shows later, or one before it: what they show may be out of order
            None => {
                let next = self.all.partition_point(|sample| sample.earliest <= time);
                (0..next).rev().find(|&at| early(at))
            }
        }
    }
}

/// How many samples the chunks have room for.
fn placed(table: &[u8]) -> Result<usize, Error> {
    let chunks = match find(table, b"stco") {
        Some(chunks) => entries::<4>(chunks, 4)?.len(),
        None => entries::<8>(find(table, b"co64").ok_or(Error::Damaged)?, 4)?.len(),
    };
    let per_chunk = entries::<12>(find(table, b"stsc").ok_or(Error::Damaged)?, 4)?;
    let mut total = 0_usize;
    // chunks count from 1, and an entry holds up to the first chunk of the next
    let mut end = chunks.saturating_add(1);
    for entry in per_chunk
        .iter()
        .rev()
        .filter_map(|entry| entry.first_chunk())
    {
        let (first, count) = pair(*entry);
        let first = usize::try_from(first).unwrap_or(usize::MAX);
        let count = usize::try_from(count).unwrap_or(usize::MAX);
        total = total.saturating_add(end.saturating_sub(first).saturating_mul(count));
        end = end.min(first);
    }
    Ok(total)
}

/// Fills in where each sample is: they lie one after the other in chunks.
fn place(all: &mut [Sample], table: &[u8]) -> Result<(), Error> {
    let per_chunk = find(table, b"stsc").ok_or(Error::Damaged)?;
    let per_chunk: &[[u8; 12]] = entries(per_chunk, 4)?;
    let mut per_chunk = per_chunk
        .iter()
        .filter_map(|entry| entry.first_chunk().map(|entry| pair(*entry)))
        .peekable();
    let mut samples = all.iter_mut();
    let mut count = 0;
    let mut fill = |chunk: usize, start: u64| {
        // chunks count from 1, and an entry holds up to the first chunk of the next
        while let Some((_, new)) =
            per_chunk.next_if(|(first, _)| usize::try_from(*first).is_ok_and(|at| at <= chunk + 1))
        {
            count = new;
        }
        let mut at = start;
        for _ in 0..count {
            let Some(sample) = samples.next() else { break };
            sample.at = at;
            at = at.saturating_add(sample.len.into());
        }
    };
    if let Some(chunks) = find(table, b"stco") {
        let chunks: &[[u8; 4]] = entries(chunks, 4)?;
        for (chunk, at) in chunks.iter().enumerate() {
            fill(chunk, u32::from_be_bytes(*at).into());
        }
    } else {
        let chunks: &[[u8; 8]] = entries(find(table, b"co64").ok_or(Error::Damaged)?, 4)?;
        for (chunk, at) in chunks.iter().enumerate() {
            fill(chunk, u64::from_be_bytes(*at));
        }
    }
    if samples.next().is_some() {
        return Err(Error::Damaged);
    }
    Ok(())
}

/// Fills in when each sample shows, and gives the tick after the last.
fn time(all: &mut [Sample], table: &[u8]) -> Result<i64, Error> {
    let steps = find(table, b"stts").ok_or(Error::Damaged)?;
    let mut steps = Runs::new(entries(steps, 4)?);
    // how much later than decoded, for pictures sent ahead of those that need them
    let offsets = match find(table, b"ctts") {
        Some(offsets) => entries(offsets, 4)?,
        None => &[],
    };
    let mut offsets = Runs::new(offsets);
    let mut decoded = 0_i64;
    for sample in all {
        let offset = offsets.next().unwrap_or(0);
        sample.time = decoded.saturating_add(offset.cast_signed().into());
        decoded = decoded.saturating_add(steps.next().unwrap_or(0).into());
    }
    Ok(decoded)
}
