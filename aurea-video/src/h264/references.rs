//! The pictures that are kept, and in which order slices count them.

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::picture::{Kept, Reference, order};
use super::sets::{Order, Sequence};
use super::slice::{Change, Header, Kind, Mark, Part};

/// A frame, or the fields of it that there are.
#[derive(Debug)]
struct Entry {
    /// `None` for one that was left out of the stream.
    kept: Option<Arc<Kept>>,
    orders: [i32; 2],
    /// The fields that were decoded, a bit for each. The same with those that are used.
    fields: u8,
    short: u8,
    long: u8,
    frame_num: u32,
    /// The number among those that stay.
    long_number: u32,
}

impl Entry {
    fn is_used(&self) -> bool {
        self.short | self.long != 0
    }

    fn order(&self) -> i32 {
        match self.fields {
            1 => self.orders[0],
            2 => self.orders[1],
            _ => order(self.orders, Part::Frame),
        }
    }

    /// Below the number of the current picture, even when numbers began anew.
    fn wrapped(&self, now: Now) -> i32 {
        let number = self.frame_num as i32;
        if self.frame_num > now.frame_num {
            number - now.end
        } else {
            number
        }
    }
}

/// The picture that is decoded.
#[derive(Clone, Copy, Debug)]
struct Now {
    frame_num: u32,
    /// Numbers are below it.
    end: i32,
    part: Part,
}

impl Now {
    /// The number of a field, or of a frame, by that of its frame.
    fn number(self, of: i32, part: Part) -> i32 {
        if self.part.is_field() {
            2 * of + i32::from(part == self.part)
        } else {
            of
        }
    }

    fn own(self) -> i32 {
        self.number(self.frame_num as i32, self.part)
    }

    fn parts(self) -> impl Iterator<Item = Part> {
        let parts: &[Part] = if self.part.is_field() {
            &[Part::Top, Part::Bottom]
        } else {
            &[Part::Frame]
        };
        parts.iter().copied()
    }
}

/// One picture of an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pick {
    entry: usize,
    part: Part,
    is_long: bool,
}

#[derive(Debug, Default)]
pub(super) struct References {
    entries: Vec<Entry>,
    /// The highest bits of the order, and the lowest ones, of the last reference.
    last_order: (i32, i32),
    /// What is added to numbers of frames, and the last of those numbers.
    last_offset: i32,
    last_frame_num: u32,
    /// The number of the last reference.
    last_reference: u32,
}

fn now(header: &Header, sequence: &Sequence) -> Now {
    Now {
        frame_num: header.frame_num,
        end: 1 << sequence.frame_num_bits,
        part: header.part,
    }
}

impl References {
    /// Makes it ready for a picture, and tells when its fields are shown. `is_second` for the second
    /// field of a frame.
    pub(super) fn begin(
        &mut self,
        header: &Header,
        sequence: &Sequence,
        is_second: bool,
    ) -> [i32; 2] {
        if header.is_key {
            self.last_order = (0, 0);
            self.last_offset = 0;
            self.last_frame_num = 0;
            self.last_reference = header.frame_num;
        } else if !is_second {
            self.fill_gap(header, sequence);
        }
        self.orders(header, sequence)
    }

    /// Adds the frames that were left out before this one.
    fn fill_gap(&mut self, header: &Header, sequence: &Sequence) {
        let end = 1 << sequence.frame_num_bits;
        if header.frame_num == self.last_reference {
            return;
        }
        let mut next = (self.last_reference + 1) % end;
        let count = (header.frame_num + end - next) % end;
        // those that leave again are not needed
        let most = sequence.references.max(1);
        if count > most {
            next = (header.frame_num + end - most) % end;
        }
        while next != header.frame_num {
            let left_out = Header {
                is_reference: true,
                frame_num: next,
                part: Part::Frame,
                order: [0; 3],
                marks: None,
                ..header.clone()
            };
            let orders = match sequence.order {
                Order::Bits(_) => [0; 2],
                _ => self.orders(&left_out, sequence),
            };
            self.slide(now(&left_out, sequence), sequence);
            self.entries.push(Entry {
                kept: None,
                orders,
                fields: 3,
                short: 3,
                long: 0,
                frame_num: next,
                long_number: 0,
            });
            self.last_reference = next;
            next = (next + 1) % end;
        }
    }

    /// When the fields of a picture are shown (8.2.1).
    fn orders(&mut self, header: &Header, sequence: &Sequence) -> [i32; 2] {
        let [first, second, _] = header.order;
        let end = 1 << sequence.frame_num_bits;
        let offset = if header.is_key {
            0
        } else if self.last_frame_num > header.frame_num {
            self.last_offset.wrapping_add(end)
        } else {
            self.last_offset
        };
        let number = offset.wrapping_add(header.frame_num as i32);
        let orders = match &sequence.order {
            Order::Bits(bits) => {
                let top = self.whole_order(header, *bits);
                [top, top.wrapping_add(second)]
            }
            Order::Cycle { bottom, .. } => {
                let order = cycled(&sequence.order, number, header.is_reference);
                let after = if header.part.is_field() { 0 } else { second };
                let top = order.wrapping_add(first);
                [top, top.wrapping_add(*bottom).wrapping_add(after)]
            }
            Order::Stored => [number.wrapping_mul(2) - i32::from(!header.is_reference); 2],
        };
        self.last_offset = offset;
        self.last_frame_num = header.frame_num;
        orders
    }

    /// The order of a picture that tells `bits` bits of it.
    fn whole_order(&mut self, header: &Header, bits: u32) -> i32 {
        let first = header.order[0];
        let (high, low) = self.last_order;
        let (end, half) = (1 << bits, 1 << (bits - 1));
        let high = if first < low && low - first >= half {
            high.wrapping_add(end)
        } else if first > low && first - low > half {
            high.wrapping_sub(end)
        } else {
            high
        };
        if header.is_reference {
            self.last_order = (high, first);
        }
        high.wrapping_add(first)
    }

    /// The lists that a slice counts its references in. Where one is missing there is the nearest.
    pub(super) fn lists(
        &self,
        header: &Header,
        sequence: &Sequence,
        own_order: i32,
    ) -> [Vec<Option<Reference>>; 2] {
        let now = now(header, sequence);
        let first = match header.kind {
            Kind::Intra => return [Vec::new(), Vec::new()],
            Kind::One => [self.by_number(now), Vec::new()],
            Kind::Two => self.by_order(now, own_order),
        };
        let mut at = 0;
        first.map(|list| {
            let count = header.references[at];
            let list = self.changed(list, &header.changes[at], count, now);
            at += 1;
            let mut list: Vec<_> = list.into_iter().map(|pick| self.reference(pick?)).collect();
            let nearest = list.iter().flatten().next().cloned();
            let nearest = nearest.or_else(|| self.newest(now));
            for missing in list.iter_mut().filter(|it| it.is_none()) {
                missing.clone_from(&nearest);
            }
            list
        })
    }

    fn reference(&self, pick: Pick) -> Option<Reference> {
        Some(Reference {
            kept: Arc::clone(self.entries[pick.entry].kept.as_ref()?),
            part: pick.part,
            is_long: pick.is_long,
        })
    }

    /// Any picture, for streams that lost some.
    fn newest(&self, now: Now) -> Option<Reference> {
        let kept = self
            .entries
            .iter()
            .rev()
            .find_map(|entry| entry.kept.as_ref());
        kept.map(|kept| Reference {
            kept: Arc::clone(kept),
            part: now.part,
            is_long: false,
        })
    }

    /// Entries with all of `fields`, or some of them, by `key`.
    fn sorted(
        &self,
        now: Now,
        of: impl Fn(&Entry) -> u8,
        key: impl Fn(&Entry) -> i32,
    ) -> Vec<usize> {
        let is_meant = |entry: &Entry| match now.part {
            Part::Frame => of(entry) == 3,
            _ => of(entry) != 0,
        };
        let all = 0..self.entries.len();
        let mut list: Vec<_> = all.filter(|&at| is_meant(&self.entries[at])).collect();
        list.sort_by_key(|&at| key(&self.entries[at]));
        list
    }

    fn long(&self, now: Now) -> Vec<Pick> {
        let list = self.sorted(now, |entry| entry.long, |entry| entry.long_number as i32);
        self.parts(&list, now, true)
    }

    /// The newest first.
    fn by_number(&self, now: Now) -> Vec<Pick> {
        let short = self.sorted(now, |entry| entry.short, |entry| -entry.wrapped(now));
        let mut list = self.parts(&short, now, false);
        list.extend(self.long(now));
        list
    }

    /// Those shown before and the ones after, the nearest first.
    fn by_order(&self, now: Now, own: i32) -> [Vec<Pick>; 2] {
        // nobody knows when one that was left out is shown
        let of = |entry: &Entry| if entry.kept.is_some() { entry.short } else { 0 };
        let mut after = self.sorted(now, of, Entry::order);
        let is_field = now.part.is_field();
        let count = after.iter().filter(|&&at| {
            let order = self.entries[at].order();
            order < own || is_field && order == own
        });
        let mut before: Vec<_> = after.drain(..count.count()).collect();
        before.reverse();
        let long = self.long(now);
        let list = |first: &[usize], then: &[usize]| {
            let mut list = self.parts(&[first, then].concat(), now, false);
            list.extend(&long);
            list
        };
        // the others are the furthest first
        let mut lists = [list(&before, &after), list(&after, &before)];
        if lists[1].len() > 1 && lists[0] == lists[1] {
            lists[1].swap(0, 1);
        }
        lists
    }

    /// Frames as they are, or their fields in turns (8.2.4.2.5).
    fn parts(&self, list: &[usize], now: Now, is_long: bool) -> Vec<Pick> {
        let pick = |entry: usize, part: Part| Pick {
            entry,
            part,
            is_long,
        };
        if !now.part.is_field() {
            return list.iter().map(|&at| pick(at, Part::Frame)).collect();
        }
        let has = |at: usize, part: Part| {
            let entry = &self.entries[at];
            let fields = if is_long { entry.long } else { entry.short };
            fields & part.fields() != 0
        };
        let of = |part: Part| {
            list.iter()
                .filter(move |&&at| has(at, part))
                .map(move |&at| pick(at, part))
        };
        let (mut own, mut other) = (of(now.part), of(now.part.other()));
        let mut out = Vec::new();
        loop {
            let pair = [own.next(), other.next()];
            out.extend(pair.iter().flatten());
            if pair.contains(&None) {
                // of one kind only
                out.extend(own);
                out.extend(other);
                return out;
            }
        }
    }

    /// The list with the changes of a slice (8.2.4.3).
    fn changed(
        &self,
        list: Vec<Pick>,
        changes: &[Change],
        count: usize,
        now: Now,
    ) -> Vec<Option<Pick>> {
        let mut list: Vec<_> = list.into_iter().map(Some).collect();
        list.resize(count, None);
        let end = if now.part.is_field() {
            2 * now.end
        } else {
            now.end
        };
        let mut last = now.own();
        for (at, change) in changes.iter().enumerate().take(count) {
            let pick = match *change {
                Change::Short(by) => {
                    last = last.wrapping_add(by).rem_euclid(end);
                    self.short_of(if last > now.own() { last - end } else { last }, now)
                }
                Change::Long(number) => self.long_of(number, now),
            };
            list.insert(at, pick);
            let mut place = 0;
            list.retain(|it| {
                place += 1;
                place <= at + 1 || pick.is_none() || *it != pick
            });
            list.resize(count, None);
        }
        list
    }

    fn short_of(&self, number: i32, now: Now) -> Option<Pick> {
        now.parts().find_map(|part| {
            let entry = self.entries.iter().position(|entry| {
                entry.short & part.fields() == part.fields()
                    && now.number(entry.wrapped(now), part) == number
            })?;
            Some(Pick {
                entry,
                part,
                is_long: false,
            })
        })
    }

    fn long_of(&self, number: u32, now: Now) -> Option<Pick> {
        now.parts().find_map(|part| {
            let entry = self.entries.iter().position(|entry| {
                entry.long & part.fields() == part.fields()
                    && now.number(entry.long_number as i32, part) == number as i32
            })?;
            Some(Pick {
                entry,
                part,
                is_long: true,
            })
        })
    }

    /// Takes a decoded picture and drops those that are no longer used (8.2.5).
    pub(super) fn end(&mut self, header: &Header, sequence: &Sequence, kept: &Arc<Kept>) {
        if !header.is_reference {
            return;
        }
        self.last_reference = header.frame_num;
        let now = now(header, sequence);
        let fields = header.part.fields();
        let is_same = |entry: &Entry| entry.kept.as_ref().is_some_and(|own| own.id == kept.id);
        if header.is_key {
            self.entries.retain(is_same);
        }
        let first = self.entries.iter().position(is_same);
        if header.marks.is_none() && first.is_none_or(|first| self.entries[first].short == 0) {
            self.slide(now, sequence);
        }
        let first = self.entries.iter().position(is_same);
        let own = first.unwrap_or_else(|| {
            self.entries.push(Entry {
                kept: None,
                orders: kept.orders,
                fields: 0,
                short: 0,
                long: 0,
                frame_num: header.frame_num,
                long_number: 0,
            });
            self.entries.len() - 1
        });
        let entry = &mut self.entries[own];
        entry.kept = Some(Arc::clone(kept));
        entry.orders = kept.orders;
        entry.fields |= fields;
        for mark in header.marks.iter().flatten() {
            self.mark(*mark, now, own);
        }
        let entry = &mut self.entries[own];
        if entry.long & fields == 0 {
            entry.short |= fields;
        }
        if header.drops_all() {
            self.begin_anew(header.part, own);
        }
        self.entries.retain(Entry::is_used);
        // no stream may have more
        if self.entries.len() > 16 {
            self.entries.remove(0);
        }
    }

    /// The picture is as if it were the first one.
    fn begin_anew(&mut self, part: Part, own: usize) {
        let entry = &mut self.entries[own];
        entry.frame_num = 0;
        self.last_order = (
            0,
            if part == Part::Bottom {
                0
            } else {
                entry.orders[0]
            },
        );
        self.last_offset = 0;
        self.last_frame_num = 0;
        self.last_reference = 0;
    }

    /// Drops the oldest one when there are as many as there may be.
    fn slide(&mut self, now: Now, sequence: &Sequence) {
        let most = sequence.references.max(1) as usize;
        while self.entries.len() >= most {
            let short = self.entries.iter().enumerate();
            let short = short.filter(|(_, entry)| entry.short != 0);
            let oldest = short.min_by_key(|(_, entry)| entry.wrapped(now));
            let Some((oldest, _)) = oldest else {
                // damaged, but it must not grow
                self.entries.remove(0);
                continue;
            };
            self.entries.remove(oldest);
        }
    }

    fn mark(&mut self, mark: Mark, now: Now, own: usize) {
        let number = |before: u32| now.own().wrapping_sub(before as i32).wrapping_sub(1);
        match mark {
            Mark::Drop(before) => {
                if let Some(pick) = self.short_of(number(before), now) {
                    self.entries[pick.entry].short &= !pick.part.fields();
                }
            }
            Mark::DropLong(number) => {
                if let Some(pick) = self.long_of(number, now) {
                    self.entries[pick.entry].long &= !pick.part.fields();
                }
            }
            Mark::Stay(before, long) => {
                if let Some(pick) = self.short_of(number(before), now) {
                    self.entries[pick.entry].short &= !pick.part.fields();
                    self.stay(pick.entry, pick.part, long);
                }
            }
            Mark::Limit(end) => {
                for entry in &mut self.entries {
                    if entry.long_number >= end {
                        entry.long = 0;
                    }
                }
            }
            Mark::DropAll => {
                for entry in &mut self.entries {
                    entry.short = 0;
                    entry.long = 0;
                }
            }
            Mark::StaySelf(long) => self.stay(own, now.part, long),
        }
    }

    /// Keeps a picture as `number`, which no other has then.
    fn stay(&mut self, own: usize, part: Part, number: u32) {
        for (at, entry) in self.entries.iter_mut().enumerate() {
            if entry.long != 0 && entry.long_number == number && at != own {
                entry.long = 0;
            }
        }
        let entry = &mut self.entries[own];
        if entry.long_number != number {
            entry.long = 0;
        }
        entry.long_number = number;
        entry.long |= part.fields();
    }

    /// Forgets all pictures.
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

/// The order that is expected for a frame by its number (8.2.1.2).
fn cycled(order: &Order, number: i32, is_reference: bool) -> i32 {
    let Order::Cycle { other, frames, .. } = order else {
        return 0;
    };
    let number = number - i32::from(!is_reference && number > 0);
    let sum = |frames: &[i32]| frames.iter().fold(0, |a: i32, &b| a.wrapping_add(b));
    let mut order = 0_i32;
    if number > 0 && !frames.is_empty() {
        let before = (number - 1) as usize;
        let (cycles, rest) = (before / frames.len(), before % frames.len());
        order = sum(frames).wrapping_mul(cycles as i32);
        order = order.wrapping_add(sum(&frames[..=rest]));
    }
    if !is_reference {
        order = order.wrapping_add(*other);
    }
    order
}

/// When the fields of a picture that drops all others are shown.
pub(super) fn anew(orders: [i32; 2], part: Part) -> [i32; 2] {
    let first = order(orders, part);
    orders.map(|order| order.wrapping_sub(first))
}
