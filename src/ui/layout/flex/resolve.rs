//! CSS flexbox 9.7: how a line's free space is split among its items.

use super::{Basis, Item};
use crate::ui::layout::{EPS, clamp, finite};

/// One item on its way to a main size.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Slot {
    /// Flex base size.
    pub(super) base: f32,
    /// The base held between the item's min and max.
    pub(super) hyp: f32,
    /// Resolved main size.
    pub(super) main: f32,
    /// Item cross size, if it has one.
    pub(super) cross: Option<f32>,
    pub(super) min_main: f32,
    pub(super) max_main: f32,
    pub(super) min_cross: f32,
    pub(super) max_cross: f32,
    pub(super) frozen: bool,
}

impl Slot {
    /// The slot of `item` on a main axis of `room`; `col` when the main axis is vertical.
    pub(super) fn of(item: &Item, col: bool, room: f32) -> Self {
        let size = |v: Option<f32>| v.filter(|v| v.is_finite());
        let (main, cross) = super::pick(col, size(item.width), size(item.height));
        let (min_main, min_cross) = super::pick(col, finite(item.min.0), finite(item.min.1));
        let (max_main, max_cross) = super::pick(col, item.max.0, item.max.1);
        let base = match item.basis {
            Basis::Auto => main.unwrap_or(0.0),
            Basis::Px(px) => px,
            Basis::Fraction(f) => f * room,
        };
        let base = finite(base).max(0.0);
        Self {
            base,
            hyp: clamp(base, min_main, max_main),
            main: 0.0,
            cross,
            min_main,
            max_main,
            min_cross,
            max_cross,
            frozen: false,
        }
    }
}

/// How an item takes part: its flex factor, growing or shrinking.
fn factor(growing: bool, item: &Item, slot: &Slot) -> f32 {
    if growing {
        finite(item.grow)
    } else {
        finite(item.shrink) * slot.base
    }
}

/// Sets `main` of each of `slots`, the items of one line, to fit `room` less `gaps`.
pub(super) fn resolve(slots: &mut [Slot], items: &[Item], room: f32, gaps: f32) {
    let avail = room - gaps;
    let growing = slots.iter().map(|s| s.hyp).sum::<f32>() < avail;
    for (slot, item) in slots.iter_mut().zip(items) {
        let inflexible = if growing { item.grow } else { item.shrink } <= 0.0;
        let wrong_way = if growing {
            slot.base > slot.hyp
        } else {
            slot.base < slot.hyp
        };
        slot.frozen = inflexible || wrong_way;
        slot.main = if slot.frozen { slot.hyp } else { slot.base };
    }
    let initial = avail - slots.iter().map(|s| s.main).sum::<f32>();
    for _ in 0..=slots.len() {
        if slots.iter().all(|s| s.frozen) {
            return;
        }
        distribute(slots, items, avail, initial, growing);
    }
}

/// One round: shares the free room among the unfrozen, then freezes the ones a min or max held.
fn distribute(slots: &mut [Slot], items: &[Item], avail: f32, initial: f32, growing: bool) {
    let sum: f32 = slots
        .iter()
        .zip(items)
        .filter(|(s, _)| !s.frozen)
        .map(|(s, i)| factor(growing, i, s))
        .sum();
    let used = |s: &Slot| if s.frozen { s.main } else { s.base };
    let mut free = avail - slots.iter().map(used).sum::<f32>();
    if growing {
        free = free.max(0.0);
        if sum < 1.0 && initial * sum < free {
            free = initial * sum;
        }
    } else {
        free = free.min(0.0);
    }
    let mut total = 0.0;
    for (slot, item) in slots.iter_mut().zip(items).filter(|(s, _)| !s.frozen) {
        let share = if sum > 0.0 {
            free * factor(growing, item, slot) / sum
        } else {
            0.0
        };
        let target = slot.base + share;
        slot.main = clamp(target, slot.min_main, slot.max_main);
        total += slot.main - target;
    }
    for slot in slots.iter_mut().filter(|s| !s.frozen) {
        slot.frozen = total.abs() <= EPS
            || (total > 0.0 && slot.main <= slot.min_main + EPS)
            || (total < 0.0 && slot.main >= slot.max_main - EPS);
    }
}
