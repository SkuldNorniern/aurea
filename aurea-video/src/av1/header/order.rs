//! When frames are shown, and what that tells of their references (5.9.3, 5.9.22 and 7.8).

use super::{Known, References, SLOTS};
use crate::Error;
use crate::common::bits::Bits;

/// The part of a frame's place in the stream that it tells, in some bits. None without.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Clock {
    pub(in super::super) bits: u8,
}

impl Clock {
    /// How many frames `at` comes after `from`.
    pub(in super::super) fn distance(self, at: u8, from: u8) -> i32 {
        if self.bits == 0 {
            return 0;
        }
        let sign = 1 << (self.bits - 1);
        let distance = i32::from(at) - i32::from(from);
        (distance & (sign - 1)) - (distance & sign)
    }
}

/// Reads the slots of the first and fourth reference, and works out the others.
pub(super) fn read_short(
    bits: &mut Bits<'_>,
    known: &Known<'_>,
    clock: Clock,
    now: u8,
) -> Result<References, Error> {
    const GOLDEN: usize = 3;
    const BACKWARD: usize = 4;
    const BACKWARD_2: usize = 5;
    const LATEST: usize = 6;
    let [last, golden] = [bits.byte(3)?, bits.byte(3)?];
    let mut search = Search {
        distances: [0; SLOTS],
        used: [false; SLOTS],
    };
    for (distance, header) in search.distances.iter_mut().zip(known) {
        *distance = clock.distance(header.map_or(0, |header| header.order), now);
    }
    search.used[usize::from(last)] = true;
    search.used[usize::from(golden)] = true;
    let mut found = [None; 7];
    found[0] = Some(last);
    found[GOLDEN] = Some(golden);
    // the last of those shown later, then the next ones
    found[LATEST] = search.take(|distance| (distance >= 0).then_some(distance), true);
    for at in [BACKWARD, BACKWARD_2] {
        found[at] = search.take(|distance| (distance >= 0).then_some(-distance), false);
    }
    for at in [1, 2, BACKWARD, BACKWARD_2, LATEST] {
        if found[at].is_none() {
            found[at] = search.take(|distance| (distance < 0).then_some(distance), true);
        }
    }
    search.used = [false; SLOTS];
    let earliest = search.take(|distance| Some(-distance), false);
    Ok(found.map(|slot| slot.or(earliest).unwrap_or_default()))
}

struct Search {
    distances: [i32; SLOTS],
    used: [bool; SLOTS],
}

impl Search {
    /// The slot not taken before that has the highest `rank`, and takes it. Of alike ones it is the
    /// last or the first.
    fn take(&mut self, rank: impl Fn(i32) -> Option<i32>, last: bool) -> Option<u8> {
        let mut best: Option<(i32, usize)> = None;
        for (slot, &distance) in self.distances.iter().enumerate() {
            let Some(rank) = rank(distance).filter(|_| !self.used[slot]) else {
                continue;
            };
            if best.is_none_or(|(most, _)| rank > most || last && rank == most) {
                best = Some((rank, slot));
            }
        }
        let (_, slot) = best?;
        self.used[slot] = true;
        Some(slot as u8)
    }
}

/// The two references that blocks without anything told are predicted from. `orders` are those of
/// the references.
pub(super) fn skip_pair(orders: &[u8], clock: Clock, now: u8) -> Option<[i8; 2]> {
    // the first of the ones nearest before `limit`, or after
    let nearest = |limit: u8, sign: i32| {
        let distances = orders
            .iter()
            .map(|&order| sign * clock.distance(order, limit));
        let ahead = distances.enumerate().filter(|&(_, distance)| distance > 0);
        ahead
            .min_by_key(|&(_, distance)| distance)
            .map(|(at, _)| at)
    };
    let before = nearest(now, -1)?;
    let other = nearest(now, 1).or_else(|| nearest(orders[before], -1))?;
    let (first, second) = (before.min(other), before.max(other));
    Some([first as i8 + 1, second as i8 + 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLOCK: Clock = Clock { bits: 4 };

    #[test]
    fn distances_wrap_around() {
        assert_eq!(CLOCK.distance(1, 15), 2);
        assert_eq!(CLOCK.distance(15, 1), -2);
        assert_eq!(Clock::default().distance(3, 1), 0);
    }

    #[test]
    fn skipped_blocks_use_the_nearest_frames() {
        // one on each side
        assert_eq!(skip_pair(&[2, 1, 4, 3, 8, 7, 9], CLOCK, 5), Some([3, 6]));
        // only ones before
        assert_eq!(skip_pair(&[4, 4, 1, 2, 4, 1, 1], CLOCK, 5), Some([1, 4]));
        assert_eq!(skip_pair(&[4; 7], CLOCK, 5), None);
    }
}
