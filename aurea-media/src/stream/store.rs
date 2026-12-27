//! The packets of one track, those there are.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::mem::take;
use core::ops::Range;
use core::time::Duration;

use super::{Cursor, Format, Next, Packet, Piece, duration};
use crate::Error;
use crate::seal::{Keys, Seal};

/// A shorter gap is none: the times of files are rounded, and pictures start a little after sound.
const GAP: i64 = 100_000_000;
/// How long a packet is when nothing tells.
const LENGTH: i64 = 33_000_000;
/// The longest a packet is trusted to be.
const LONGEST: i64 = 10_000_000_000;
/// The farthest time from 0, far enough from the largest number to add to it.
const FARTHEST: i64 = i64::MAX / 4;

/// A packet read.
#[derive(Clone, Copy, Debug)]
pub(super) struct Place {
    /// The run it is in.
    run: u64,
    decode: i64,
    /// When the next one is decoded.
    end: i64,
}

/// A packet, its times in nanoseconds.
#[derive(Debug)]
struct Stored {
    decode: i64,
    show: i64,
    length: i64,
    is_key: bool,
    /// The same for a key frame and those after it up to the next.
    run: u64,
    /// The same for packets that came one after the other.
    group: u64,
    data: Arc<[u8]>,
    seal: Option<Seal>,
    late: Duration,
    format: Arc<Format>,
}

impl Stored {
    fn end(&self) -> i64 {
        self.show.saturating_add(self.length)
    }

    fn place(&self) -> Place {
        Place {
            run: self.run,
            decode: self.decode,
            end: self.decode.saturating_add(self.length),
        }
    }

    /// `None` when its key is not there.
    fn packet(&self, keys: &Keys) -> Option<Packet> {
        let data = match &self.seal {
            Some(seal) => keys.open(seal, &self.data)?,
            None => Arc::clone(&self.data),
        };
        Some(Packet {
            time: duration(self.show),
            early: duration(self.show.saturating_neg()),
            late: self.late,
            is_key: self.is_key,
            data,
            format: Arc::clone(&self.format),
        })
    }
}

/// The packets that come one after the other.
#[derive(Debug)]
struct Group {
    id: u64,
    decode: i64,
    length: i64,
    /// Whether the last packet told how long it is.
    is_told: bool,
    /// When the last of them is over.
    end: i64,
}

#[derive(Debug, Default)]
pub(super) struct Store {
    format: Option<Arc<Format>>,
    /// In the order to decode.
    packets: Vec<Stored>,
    /// Where what is missing never comes, in order.
    skipped: Vec<Range<i64>>,
    /// What starts before this was there and was removed, so it can come again.
    gone: i64,
    group: Option<Group>,
    /// The numbers given to runs and groups so far.
    runs: u64,
    groups: u64,
    len: usize,
    /// The least and the most that a packet shows after it is decoded.
    least: i64,
    most: i64,
}

impl Store {
    pub(super) fn set_format(&mut self, format: Format) {
        if self.format.as_deref() != Some(&format) {
            self.format = Some(Arc::new(format));
        }
        self.end_group();
    }

    pub(super) fn format(&self) -> Option<&Arc<Format>> {
        self.format.as_ref()
    }

    pub(super) fn len(&self) -> usize {
        self.len
    }

    /// When the first one shows.
    pub(super) fn first(&self) -> Option<i64> {
        self.packets.iter().map(|packet| packet.show).min()
    }

    /// What follows starts with a key frame.
    pub(super) fn end_group(&mut self) {
        self.group = None;
    }

    /// Adds a packet, `offset` later than it tells.
    pub(super) fn push(&mut self, piece: Piece, offset: i64) -> Result<(), Error> {
        let Some(format) = self.format.clone() else {
            return Ok(());
        };
        let later = |time: i64| time.saturating_add(offset).clamp(-FARTHEST, FARTHEST);
        let mut decode = later(piece.decode);
        let show = later(piece.show);
        if let Some(group) = &mut self.group {
            let step = decode.saturating_sub(group.decode);
            if step < 0 || step > group.length.saturating_mul(2).saturating_add(GAP) {
                self.group = None;
            } else {
                // two at once would be one place
                decode = decode.max(group.decode + 1);
                if !group.is_told {
                    group.length = decode - group.decode;
                    let (last, length) = (group.decode, group.length);
                    self.set_length(last, length);
                }
            }
        }
        if self.group.is_none() && !piece.is_key {
            return Ok(());
        }
        let known = self.group.as_ref().map(|group| group.length);
        let length = piece.length.or(known).unwrap_or(LENGTH).clamp(1, LONGEST);
        let end = show.saturating_add(length);
        let (id, from) = match &self.group {
            Some(group) => (group.id, group.end),
            None => {
                self.groups += 1;
                (self.groups, show)
            }
        };
        self.clear(from, end, Some(id));
        self.make_place(self.group.as_ref().map(|group| group.decode), decode);
        if piece.is_key {
            self.runs += 1;
        }
        self.group = Some(Group {
            id,
            decode,
            length,
            is_told: piece.length.is_some(),
            end: end.max(from),
        });
        self.least = self.least.min(show.saturating_sub(decode));
        self.most = self.most.max(show.saturating_sub(decode));
        self.packets.try_reserve(1).map_err(|_| Error::TooLarge)?;
        self.len += piece.data.len();
        let at = self.after(decode);
        self.packets.insert(
            at,
            Stored {
                decode,
                show,
                length,
                is_key: piece.is_key,
                run: self.runs,
                group: id,
                data: piece.data,
                late: piece.late,
                seal: piece.seal,
                format,
            },
        );
        Ok(())
    }

    /// Drops the packets that would be between the one at `last` and a new one at `decode`, and
    /// those that would need what is before it.
    fn make_place(&mut self, last: Option<i64>, decode: i64) {
        let at = self.after(decode);
        let from = last.map_or(at, |last| self.after(last));
        let needs = self.packets[at..].iter().take_while(|p| !p.is_key);
        let to = at + needs.count();
        for packet in self.packets.drain(from..to) {
            self.len -= packet.data.len();
        }
    }

    /// The packet decoded at `decode` is `length` long.
    fn set_length(&mut self, decode: i64, length: i64) {
        let at = self.after(decode);
        if let Some(packet) = at.checked_sub(1).and_then(|at| self.packets.get_mut(at))
            && packet.decode == decode
        {
            packet.length = length;
        }
    }

    /// The first packet decoded after `decode`.
    fn after(&self, decode: i64) -> usize {
        self.packets
            .partition_point(|packet| packet.decode <= decode)
    }

    /// What is missing from `from` up to `to` never comes.
    pub(super) fn skip(&mut self, from: i64, to: i64) {
        if from < to {
            self.skipped.push(from..to);
            self.skipped = join(take(&mut self.skipped));
        }
    }

    pub(super) fn remove(&mut self, from: i64, to: i64) {
        let is_start = self.first().is_some_and(|first| from <= first);
        if let Some(last) = self.packets.last().filter(|_| is_start) {
            self.gone = self.gone.max(to.min(last.end()));
        }
        self.clear(from, to, None);
        if from < to {
            let left = self.skipped.iter().flat_map(|range| {
                let before = range.start..range.end.min(from);
                [before, range.start.max(to)..range.end]
            });
            self.skipped = left.filter(|range| !range.is_empty()).collect();
        }
        let last = self.group.as_ref().map(|group| group.decode);
        if last.is_some_and(|last| {
            let at = self.after(last);
            at == 0 || self.packets[at - 1].decode != last
        }) {
            self.end_group();
        }
    }

    /// Drops the packets that show from `from` up to `to`, and those that need them, except of the
    /// group `kept`.
    fn clear(&mut self, from: i64, to: i64, kept: Option<u64>) {
        if from >= to {
            return;
        }
        let first = self.after(from.saturating_sub(self.most).saturating_sub(1));
        let last = to.saturating_sub(self.least);
        let mut needs_gone = false;
        let mut end = first;
        let mut any = false;
        for packet in &self.packets[first..] {
            if packet.decode > last && !needs_gone {
                break;
            }
            end += 1;
            if Some(packet.group) == kept {
                continue;
            }
            let is_in = (from..to).contains(&packet.show);
            needs_gone = is_in || needs_gone && !packet.is_key;
            any |= needs_gone;
        }
        if !any {
            return;
        }
        let mut needs_gone = false;
        let mut len = 0;
        let gone = self.packets.extract_if(first..end, |packet| {
            if Some(packet.group) == kept {
                return false;
            }
            let is_in = (from..to).contains(&packet.show);
            needs_gone = is_in || needs_gone && !packet.is_key;
            needs_gone
        });
        gone.for_each(|packet| len += packet.data.len());
        self.len -= len;
    }

    pub(super) fn buffered(&self) -> Vec<Range<Duration>> {
        self.ranges()
            .into_iter()
            .map(|range| duration(range.start)..duration(range.end))
            .filter(|range| !range.is_empty())
            .collect()
    }

    fn ranges(&self) -> Vec<Range<i64>> {
        let shown = self.packets.iter().map(|p| p.show..p.end());
        join(shown.chain(self.skipped.iter().cloned()).collect())
    }

    /// Whether nothing comes any more between `last` and the packet decoded at `decode`.
    fn is_skipped(&self, last: &Place, decode: i64) -> bool {
        let from = last.end.saturating_add(self.most).saturating_add(GAP);
        let to = decode.saturating_add(self.least).saturating_sub(GAP);
        self.skipped
            .iter()
            .any(|range| range.start <= from && range.end >= to)
    }

    pub(super) fn next(&self, cursor: &mut Cursor, is_over: bool, keys: &Keys) -> Next {
        let is_over = is_over && (cursor.last.is_some() || cursor.goal >= self.gone);
        let missing = if is_over { Next::End } else { Next::Waiting };
        let found = match &cursor.last {
            Some(last) => self.following(last, is_over),
            None => self.start(cursor, is_over),
        };
        let Some(packet) = found.map(|at| &self.packets[at]) else {
            return missing;
        };
        let place = packet.place();
        let Some(packet) = packet.packet(keys) else {
            return Next::Waiting;
        };
        cursor.last = Some(place);
        Next::Packet(packet)
    }

    /// The packet to decode after `last`.
    fn following(&self, last: &Place, is_over: bool) -> Option<usize> {
        let at = self.after(last.decode);
        let packet = self.packets.get(at)?;
        // what is missing at the end of a stream never comes
        let is_gap = packet.decode > last.end.saturating_add(GAP);
        if is_gap && !is_over && !self.is_skipped(last, packet.decode) {
            return None;
        }
        if packet.is_key || packet.run == last.run {
            return Some(at);
        }
        self.key_of(at)
    }

    /// The key frame that the packet at `at` needs.
    fn key_of(&self, at: usize) -> Option<usize> {
        let run = self.packets[at].run;
        (0..=at)
            .rev()
            .find(|&at| self.packets[at].is_key && self.packets[at].run == run)
    }

    /// The last key frame that shows at or before where `cursor` starts, when all between them is
    /// there.
    fn start(&self, cursor: &Cursor, is_over: bool) -> Option<usize> {
        let goal = cursor.goal;
        let ranges = self.ranges();
        let holds = |range: &&Range<i64>| {
            range.start <= goal.saturating_add(GAP) && (range.end > goal || is_over)
        };
        let range = match ranges.iter().rfind(holds) {
            Some(range) => range,
            // what is missing at the end of a stream never comes
            None if is_over => ranges.first()?,
            None => return None,
        };
        let goal = goal.saturating_sub(cursor.lead).max(range.start);
        let is_early = |packet: &Stored| packet.is_key && range.contains(&packet.show);
        let key = self
            .packets
            .iter()
            .rposition(|packet| is_early(packet) && packet.show <= goal);
        key.or_else(|| self.packets.iter().position(is_early))
    }

    pub(super) fn earliest(&self, cursor: &Cursor, is_over: bool) -> Option<Duration> {
        let next = match &cursor.last {
            Some(last) => match self.following(last, is_over) {
                Some(at) => self.packets[at].decode,
                None if is_over => return None,
                None => last.end,
            },
            None => cursor.goal,
        };
        Some(duration(next.saturating_add(self.least)))
    }
}

/// The ranges in order, those that meet as one.
fn join(mut ranges: Vec<Range<i64>>) -> Vec<Range<i64>> {
    ranges.sort_unstable_by_key(|range| range.start);
    let mut out: Vec<Range<i64>> = Vec::new();
    for range in ranges {
        match out.last_mut() {
            Some(last) if range.start <= last.end.saturating_add(GAP) => {
                last.end = last.end.max(range.end);
            }
            _ => out.push(range),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Codec;
    use alloc::vec;

    const MS: i64 = 1_000_000;

    fn time(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn format(width: u32) -> Format {
        Format {
            codec: Codec::Vp8,
            size: (width, 48),
            quarter_turns: 0,
            transfer: 2,
        }
    }

    /// Adds packets of 200 ms from `start` on in the format `width`, every third a key frame.
    fn add(store: &mut Store, width: u32, start: i64, count: i64) {
        store.set_format(format(width));
        for nth in 0..count {
            let piece = Piece {
                seal: None,
                decode: (start + nth * 200) * MS,
                show: (start + nth * 200) * MS,
                length: Some(200 * MS),
                is_key: nth % 3 == 0,
                data: vec![0; 10].into(),
                late: Duration::ZERO,
            };
            store.push(piece, 0).expect("room");
        }
    }

    /// The time and width of all packets that follow at `cursor`.
    fn read(store: &Store, cursor: &mut Cursor) -> Vec<(u64, u32)> {
        let mut out = Vec::new();
        while let Next::Packet(packet) = store.next(cursor, false, &Keys::default()) {
            let ms = u64::try_from(packet.time.as_millis()).expect("small");
            out.push((ms, packet.format.size.0));
        }
        out
    }

    #[test]
    fn reading_waits_at_a_gap_until_it_is_filled() {
        let mut store = Store::default();
        add(&mut store, 1, 1200, 3);
        let mut cursor = Cursor::at(Duration::ZERO);
        assert_eq!(read(&store, &mut cursor), []);
        add(&mut store, 1, 0, 3);
        assert_eq!(
            store.buffered(),
            [time(0)..time(600), time(1200)..time(1800)]
        );
        assert_eq!(read(&store, &mut cursor), [(0, 1), (200, 1), (400, 1)]);
        add(&mut store, 1, 600, 3);
        assert_eq!(store.buffered(), [time(0)..time(1800)]);
        assert_eq!(read(&store, &mut cursor).len(), 6);
    }

    #[test]
    fn reading_goes_past_a_gap_that_is_skipped() {
        let mut store = Store::default();
        add(&mut store, 1, 0, 3);
        add(&mut store, 1, 1200, 3);
        store.skip(600 * MS, 1200 * MS);
        assert_eq!(store.buffered(), [time(0)..time(1800)]);
        assert_eq!(read(&store, &mut Cursor::at(Duration::ZERO)).len(), 6);
        assert_eq!(read(&store, &mut Cursor::at(time(900)))[0].0, 0);
        store.remove(0, 1000 * MS);
        assert_eq!(read(&store, &mut Cursor::at(time(1100)))[0].0, 1200);
        assert_eq!(read(&store, &mut Cursor::at(time(500))), []);
    }

    #[test]
    fn another_quality_takes_the_place_of_what_was_there() {
        let mut store = Store::default();
        add(&mut store, 1, 0, 9);
        let mut cursor = Cursor::at(Duration::ZERO);
        for _ in 0..2 {
            assert!(matches!(
                store.next(&mut cursor, false, &Keys::default()),
                Next::Packet(_)
            ));
        }
        // the picture at 1000 needs the one at 800, which is gone
        add(&mut store, 2, 800, 1);
        assert_eq!(
            read(&store, &mut cursor),
            [(400, 1), (600, 1), (800, 2)],
            "up to the hole"
        );
        assert_eq!(
            store.buffered(),
            [time(0)..time(1000), time(1200)..time(1800)]
        );
        assert_eq!(store.len(), 8 * 10);
    }

    #[test]
    fn a_change_of_what_was_read_goes_back_to_its_key_frame() {
        let mut store = Store::default();
        add(&mut store, 1, 0, 6);
        let mut cursor = Cursor::at(time(600));
        for _ in 0..2 {
            assert!(matches!(
                store.next(&mut cursor, false, &Keys::default()),
                Next::Packet(_)
            ));
        }
        add(&mut store, 2, 600, 3);
        assert_eq!(read(&store, &mut cursor), [(600, 2), (800, 2), (1000, 2)]);
    }

    #[test]
    fn a_seek_before_what_is_left_waits_after_the_end_too() {
        let mut store = Store::default();
        add(&mut store, 1, 0, 9);
        store.remove(0, 1200 * MS);
        let next = |store: &Store, ms| {
            let mut cursor = Cursor::at(time(ms));
            store.next(&mut cursor, true, &Keys::default())
        };
        assert!(matches!(next(&store, 300), Next::Waiting));
        assert!(matches!(next(&store, 1300), Next::Packet(_)));
        add(&mut store, 1, 0, 6);
        assert!(matches!(next(&store, 300), Next::Packet(_)));
    }

    #[test]
    fn a_seek_reads_from_the_key_frame_before() {
        let mut store = Store::default();
        add(&mut store, 1, 0, 9);
        for (ms, first) in [(0, 0), (599, 0), (600, 600), (1700, 1200)] {
            let mut cursor = Cursor::at(time(ms));
            assert_eq!(read(&store, &mut cursor)[0].0, first, "at {ms} ms");
        }
        assert_eq!(read(&store, &mut Cursor::at(time(10000))), []);
        store.remove(600 * MS, 800 * MS);
        assert_eq!(
            store.buffered(),
            [time(0)..time(600), time(1200)..time(1800)]
        );
    }
}
