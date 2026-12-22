//! Track sizing, a reduction of CSS grid 12 to one size per item: an item's width or height is
//! both its min and max content.

use super::{Limit, Track};
use crate::ui::layout::{EPS, finite};

/// A track on its way to a size.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Tr {
    pub(super) base: f32,
    limit: f32,
    flex: f32,
    /// Grows with the content of its items.
    content: bool,
    settled: bool,
    pub(super) size: f32,
    pub(super) at: f32,
}

impl Tr {
    pub(super) fn new(track: Track) -> Self {
        let free = |base, limit, flex, content| Self {
            base,
            limit,
            flex,
            content,
            settled: false,
            size: 0.0,
            at: 0.0,
        };
        let size = |v: f32| finite(v).max(0.0);
        match track {
            Track::Px(px) => free(size(px), size(px), 0.0, false),
            Track::Fr(f) => free(0.0, f32::INFINITY, size(f), false),
            Track::Auto => free(0.0, f32::INFINITY, 0.0, true),
            Track::MinMax(min, max) => {
                let min = size(min);
                match max {
                    Limit::Px(px) => free(min, size(px).max(min), 0.0, true),
                    Limit::Auto => free(min, f32::INFINITY, 0.0, true),
                    Limit::Fr(f) => free(min, f32::INFINITY, size(f), false),
                }
            }
        }
    }
}

/// What an item asks of the tracks it spans on one axis.
#[derive(Clone, Copy, Debug)]
pub(super) struct Ask {
    pub(super) start: usize,
    pub(super) span: usize,
    pub(super) size: f32,
}

/// Sets `size` of each of `tracks` to fill `room`, with `gap` between them, given what `asks`
/// (sorted by span) want.
pub(super) fn size(tracks: &mut [Tr], asks: &[Ask], room: f32, gap: f32) {
    for ask in asks {
        content(&mut tracks[ask.start..ask.start + ask.span], ask.size, gap);
    }
    let room = room - gap * tracks.len().saturating_sub(1) as f32;
    for t in tracks.iter_mut() {
        t.size = t.base;
    }
    let free = room - tracks.iter().map(|t| t.base).sum::<f32>();
    let free = maximize(tracks, free);
    if tracks.iter().any(|t| t.flex > 0.0) {
        flexible(tracks, room);
    } else {
        stretch(tracks, free);
    }
}

/// Grows the content tracks of `span`, the ones an item covers, to hold an item of `size`.
fn content(span: &mut [Tr], size: f32, gap: f32) {
    let grown = span.iter().filter(|t| t.content).count();
    if grown == 0 {
        return;
    }
    if let [t] = span {
        t.base = t.base.max(size.min(t.limit));
        return;
    }
    let have = span.iter().map(|t| t.base).sum::<f32>() + gap * (span.len() - 1) as f32;
    if size > have {
        let share = (size - have) / grown as f32;
        for t in span.iter_mut().filter(|t| t.content) {
            t.base = (t.base + share).min(t.limit.max(t.base));
        }
    }
}

/// Grows tracks with a px max toward it, equally; the room that is left.
fn maximize(tracks: &mut [Tr], mut free: f32) -> f32 {
    let open = |t: &Tr| t.flex == 0.0 && t.content && t.limit.is_finite() && t.size < t.limit - EPS;
    for _ in 0..=tracks.len() {
        let count = tracks.iter().filter(|t| open(t)).count();
        if free <= EPS || count == 0 {
            break;
        }
        let share = free / count as f32;
        for t in tracks.iter_mut().filter(|t| open(t)) {
            let by = share.min(t.limit - t.size);
            t.size += by;
            free -= by;
        }
    }
    free
}

/// Gives `free` room to the auto tracks, equally.
fn stretch(tracks: &mut [Tr], free: f32) {
    let open = |t: &Tr| t.content && t.limit.is_infinite();
    let count = tracks.iter().filter(|t| open(t)).count();
    if free > EPS && count > 0 {
        let share = free / count as f32;
        for t in tracks.iter_mut().filter(|t| open(t)) {
            t.size += share;
        }
    }
}

/// Splits what the other tracks leave among the `fr` tracks; one that would fall under its min
/// keeps the min and leaves the rest to the others.
fn flexible(tracks: &mut [Tr], room: f32) {
    for t in tracks.iter_mut() {
        t.settled = false;
    }
    let mut unit = 0.0;
    for _ in 0..=tracks.len() {
        let mut left = room;
        let mut sum = 0.0;
        for t in tracks.iter() {
            if t.flex > 0.0 && !t.settled {
                sum += t.flex;
            } else {
                left -= t.size;
            }
        }
        unit = left.max(0.0) / sum.max(1.0);
        let mut again = false;
        for t in tracks.iter_mut() {
            if t.flex > 0.0 && !t.settled && unit * t.flex < t.base {
                t.settled = true;
                again = true;
            }
        }
        if !again {
            break;
        }
    }
    for t in tracks.iter_mut().filter(|t| t.flex > 0.0 && !t.settled) {
        t.size = (unit * t.flex).max(t.base);
    }
}
