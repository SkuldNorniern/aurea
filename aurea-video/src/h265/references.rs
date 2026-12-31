//! Which pictures others are predicted from (8.3 of the specification).

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::picture::{Kept, Moment};
use super::sets::Sequence;
use super::slice::{Header, Kind, Unit};
use crate::Error;

#[derive(Clone, Debug)]
pub(super) struct Reference {
    pub(super) kept: Arc<Kept>,
    pub(super) is_long: bool,
}

impl Reference {
    pub(super) fn moment(&self) -> Moment {
        Moment {
            order: self.kept.order,
            is_long: self.is_long,
        }
    }
}

/// The pictures that later ones may be predicted from.
#[derive(Debug, Default)]
pub(super) struct References {
    all: Vec<Reference>,
    /// The order that those of the next pictures build on.
    order: i32,
}

/// The references of a picture. Those that are not there are `None`.
#[derive(Debug, Default)]
pub(super) struct Used {
    pub(super) all: Vec<Option<Reference>>,
    /// How many are before it, after it, and long.
    counts: [usize; 3],
}

impl References {
    pub(super) fn clear(&mut self) {
        self.all.clear();
    }

    /// The order of a picture. `is_new` tells that nothing before it counts.
    pub(super) fn order(
        &mut self,
        header: &Header,
        sequence: &Sequence,
        (unit, is_new): (Unit, bool),
    ) -> i32 {
        let turn = 1 << sequence.order_bits;
        let low = header.order as i32;
        let mut order = low;
        if !is_new {
            let last = self.order & (turn - 1);
            order = (self.order - last).wrapping_add(low);
            if low < last && last - low >= turn / 2 {
                order = order.wrapping_add(turn);
            } else if low > last && low - last > turn / 2 {
                order = order.wrapping_sub(turn);
            }
        }
        if unit.has_order() {
            self.order = order;
        }
        order
    }

    /// Takes those that a picture of an order uses, and forgets those that nobody does.
    pub(super) fn take(&mut self, header: &Header, sequence: &Sequence, order: i32) -> Used {
        let needed = &header.needed;
        let turn = 1_i32 << sequence.order_bits;
        let mut used = Used::default();
        let mut later = Vec::new();
        let mut long = Vec::new();
        for of in &needed.long {
            let low = of.order as i32;
            let found = self.all.iter().position(|reference| {
                let own = reference.kept.order;
                match of.turns {
                    Some(turns) => {
                        let first = order - (order & (turn - 1));
                        let back = turn.wrapping_mul(turns as i32);
                        own == first.wrapping_sub(back).wrapping_add(low)
                    }
                    None => own & (turn - 1) == low,
                }
            });
            let found = found.map(|at| Reference {
                is_long: true,
                ..self.all.swap_remove(at)
            });
            if of.is_used {
                long.push(found);
            } else {
                later.extend(found);
            }
        }
        for (list, count) in [&needed.moments.before, &needed.moments.after]
            .into_iter()
            .zip(&mut used.counts)
        {
            for &(step, is_used) in list {
                let found = self.all.iter().position(|reference| {
                    !reference.is_long && reference.kept.order == order.wrapping_add(step)
                });
                let found = found.map(|at| self.all.swap_remove(at));
                if is_used {
                    *count += 1;
                    used.all.push(found);
                } else {
                    later.extend(found);
                }
            }
        }
        used.counts[2] = long.len();
        used.all.extend(long);
        self.all = later;
        self.all.extend(used.all.iter().flatten().cloned());
        used
    }

    /// Adds a decoded picture.
    pub(super) fn add(&mut self, kept: Arc<Kept>) {
        self.all.push(Reference {
            kept,
            is_long: false,
        });
    }
}

impl Used {
    /// The lists of a slice, as places in [`all`](Self::all).
    pub(super) fn lists(&self, header: &Header) -> Result<[Vec<u8>; 2], Error> {
        let [before, after, long] = self.counts;
        let mut lists = [Vec::new(), Vec::new()];
        if header.kind == Kind::Intra {
            return Ok(lists);
        }
        if self.all.is_empty() {
            return Err(Error::Damaged);
        }
        let first = 0..before;
        let second = before..before + after;
        let third = before + after..before + after + long;
        let orders = [
            first.clone().chain(second.clone()).chain(third.clone()),
            second.chain(first).chain(third),
        ];
        for ((list, order), (&count, own)) in lists
            .iter_mut()
            .zip(orders)
            .zip(header.counts.iter().zip(&header.lists))
        {
            let order: Vec<_> = order.collect();
            for at in 0..count {
                let at = own.as_ref().map_or(at, |own| own[at].into());
                let slot = order[at % order.len()];
                if self.all[slot].is_none() {
                    return Err(Error::Damaged);
                }
                list.push(slot as u8);
            }
        }
        Ok(lists)
    }
}
