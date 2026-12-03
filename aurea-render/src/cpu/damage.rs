//! What a frame has to repaint: the damage a new display list causes, and which items in it can be
//! skipped because something opaque covers them.

use alloc::vec::Vec;
use core::f32::consts::FRAC_1_SQRT_2;

use crate::scene::command::DrawCommand;
use crate::scene::display_list::{CacheKey, DisplayItem};
use aurea_raster::geometry::point::Point;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::paint::BlendMode;

use super::tiles::{item_overlaps_dirty_tiles, round_out_clamp, tile_range, tile_rect};

#[derive(Debug)]
pub(crate) enum FrameDamage {
    /// The list is positionally identical (same cache keys) to last frame.
    Unchanged,
    /// An item with unknown bounds changed; repaint everything.
    Full,
    /// Only this region changed.
    Region(Rect),
}

/// Feeds `add` the bounds of every item that changed since `old_items`, new and old. Items the
/// two lists share at the start and the end are matched by cache key, so drawing a different
/// number of items in the middle (a tile pyramid changing level) damages only the middle, not
/// everything after it. False when a changed item has no known bounds: all of it may differ.
fn each_change(
    new_items: &[DisplayItem],
    old_items: &[(CacheKey, Rect)],
    mut add: impl FnMut(Rect),
) -> bool {
    let same = |n: &DisplayItem, o: &(CacheKey, Rect)| n.cache_key == o.0;
    let prefix = new_items
        .iter()
        .zip(old_items)
        .take_while(|(n, o)| same(n, o))
        .count();
    let suffix = new_items[prefix..]
        .iter()
        .rev()
        .zip(old_items[prefix..].iter().rev())
        .take_while(|(n, o)| same(n, o))
        .count();
    let new_mid = &new_items[prefix..new_items.len() - suffix];
    let old_mid = &old_items[prefix..old_items.len() - suffix];
    let mut known = |r: Rect| {
        let ok = is_known_bounds(r);
        if ok {
            add(r);
        }
        ok
    };
    if new_mid.len() == old_mid.len() {
        new_mid
            .iter()
            .zip(old_mid)
            .all(|(n, o)| same(n, o) || (known(n.bounds) && known(o.1)))
    } else {
        new_mid
            .iter()
            .map(|n| n.bounds)
            .chain(old_mid.iter().map(|o| o.1))
            .all(&mut known)
    }
}

/// What changed since the last frame, as one region.
pub(crate) fn diff(new_items: &[DisplayItem], old_items: &[(CacheKey, Rect)]) -> FrameDamage {
    let mut acc: Option<Rect> = None;
    if !each_change(new_items, old_items, |r| {
        acc = Some(acc.map_or(r, |a| union_rect(a, r)));
    }) {
        return FrameDamage::Full;
    }
    match acc {
        Some(r) => FrameDamage::Region(r),
        None => FrameDamage::Unchanged,
    }
}

/// What changed since the last frame, as at most `most` regions: empty when nothing did, `None`
/// when all of it may have. Apart changes, a moved highlight and a counter, stay apart.
pub(crate) fn changed_rects(
    new_items: &[DisplayItem],
    old_items: &[(CacheKey, Rect)],
    most: usize,
) -> Option<Vec<Rect>> {
    let mut rects = Vec::new();
    if !each_change(new_items, old_items, |r| rects.push(r)) {
        return None;
    }
    merge_rects(&mut rects, most);
    Some(rects)
}

/// Joins `rects` down to `most`, each time the pair whose union adds the least area. Past 64,
/// all of them, which pairing would take too long over.
pub(crate) fn merge_rects(rects: &mut Vec<Rect>, most: usize) {
    let area = |r: Rect| r.width * r.height;
    if rects.len() > 64 {
        let all = rects.iter().copied().reduce(union_rect);
        rects.clear();
        rects.extend(all);
        return;
    }
    while rects.len() > most.max(1) {
        let mut best = (0, 1, f32::INFINITY);
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                let cost = area(union_rect(rects[i], rects[j])) - area(rects[i]) - area(rects[j]);
                if cost < best.2 {
                    best = (i, j, cost);
                }
            }
        }
        let (i, j, _) = best;
        let joined = union_rect(rects[i], rects[j]);
        rects.swap_remove(j);
        rects[i] = joined;
    }
}

pub(crate) fn is_known_bounds(r: Rect) -> bool {
    r.width > 0.0 && r.height > 0.0
}

pub(super) fn resolve_frame_damage(
    forced: Option<Rect>,
    diff: FrameDamage,
    bw: u32,
    bh: u32,
) -> Option<Option<Rect>> {
    match (forced, diff) {
        (None, FrameDamage::Unchanged) => None,
        (None, FrameDamage::Full) | (Some(_), FrameDamage::Full) => Some(None),
        (None, FrameDamage::Region(r)) => Some(Some(round_out_clamp(r, bw, bh))),
        (Some(p), FrameDamage::Unchanged) => Some(Some(p)),
        (Some(p), FrameDamage::Region(r)) => Some(Some(round_out_clamp(union_rect(p, r), bw, bh))),
    }
}

pub(super) fn should_render_item(
    item: &DisplayItem,
    occluded: &[bool],
    i: usize,
    dirty_tiles: &[bool],
    tiles_x: u32,
    tiles_y: u32,
) -> bool {
    if !is_known_bounds(item.bounds) {
        return true;
    }
    item_overlaps_dirty_tiles(item.bounds, dirty_tiles, tiles_x, tiles_y) && !occluded[i]
}

/// Marks the items opaque draws after them hide. Returns the last clear, with the tiles the draws
/// after it cover in `under_clear`.
pub(super) fn mark_occluded(
    items: &[DisplayItem],
    (tiles_x, tiles_y, bw, bh): (u32, u32, u32, u32),
    covered: &mut Vec<bool>,
    occluded: &mut Vec<bool>,
    under_clear: &mut Vec<bool>,
) -> Option<usize> {
    let tile_count = (tiles_x * tiles_y) as usize;
    covered.clear();
    covered.resize(tile_count, false);
    occluded.clear();
    occluded.resize(items.len(), false);
    if tile_count == 0 {
        return None;
    }

    let mut last_clear = None;
    for (i, item) in items.iter().enumerate().rev() {
        if last_clear.is_none() && matches!(item.command, DrawCommand::Clear(_)) {
            last_clear = Some(i);
            under_clear.clone_from(covered);
        }
        // A backdrop reads what is drawn before it, so nothing before it is hidden by what follows.
        if matches!(item.command, DrawCommand::Backdrop(..)) {
            covered.fill(false);
            continue;
        }
        if !is_known_bounds(item.bounds) {
            continue;
        }
        let (tx0, ty0, tx1, ty1) = tile_range(item.bounds, tiles_x, tiles_y);
        if tx0 == tx1 || ty0 == ty1 {
            continue;
        }

        occluded[i] = (ty0..ty1)
            .flat_map(|ty| (tx0..tx1).map(move |tx| (tx, ty)))
            .all(|(tx, ty)| covered[(ty * tiles_x + tx) as usize]);

        cover(item, (tiles_x, tiles_y, bw, bh), covered);
    }
    last_clear
}

/// Marks the tiles an opaque `item` paints over entirely.
fn cover(
    item: &DisplayItem,
    (tiles_x, tiles_y, bw, bh): (u32, u32, u32, u32),
    covered: &mut [bool],
) {
    if !item.opaque || item.blend_mode != BlendMode::Normal {
        return;
    }
    let Some(region) = covered_region(item) else {
        return;
    };
    let (cx0, cy0, cx1, cy1) = tile_range(region, tiles_x, tiles_y);
    for ty in cy0..cy1 {
        for tx in cx0..cx1 {
            if rect_contains(region, tile_rect(tx, ty, bw, bh)) {
                covered[(ty * tiles_x + tx) as usize] = true;
            }
        }
    }
}

/// Each run of tiles along a tile row that `covered` does not mark, as one rect.
pub(super) fn uncovered_runs(
    covered: &[bool],
    (tiles_x, tiles_y, bw, bh): (u32, u32, u32, u32),
    mut run: impl FnMut(Rect),
) {
    for ty in 0..tiles_y {
        let mut tx = 0;
        while tx < tiles_x {
            if covered[(ty * tiles_x + tx) as usize] {
                tx += 1;
                continue;
            }
            let first = tile_rect(tx, ty, bw, bh);
            while tx < tiles_x && !covered[(ty * tiles_x + tx) as usize] {
                tx += 1;
            }
            let last = tile_rect(tx - 1, ty, bw, bh);
            run(Rect::new(
                first.x,
                first.y,
                last.right() - first.x,
                first.height,
            ));
        }
    }
}

pub(crate) fn union_rect(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (a.x + a.width).max(b.x + b.width);
    let y1 = (a.y + a.height).max(b.y + b.height);
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

pub(super) fn rect_contains(outer: Rect, inner: Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.width <= outer.x + outer.width
        && inner.y + inner.height <= outer.y + outer.height
}

pub(super) fn covered_region(item: &DisplayItem) -> Option<Rect> {
    let solid = match &item.command {
        DrawCommand::DrawCircle(center, radius, _) => inscribed_square(*center, *radius),
        _ => item.bounds,
    };
    match item.clip {
        None => Some(solid),
        Some(clip) => intersect_rect(solid, clip),
    }
}

pub(super) fn inscribed_square(center: Point, radius: f32) -> Rect {
    let half = radius * FRAC_1_SQRT_2;
    Rect::new(center.x - half, center.y - half, half * 2.0, half * 2.0)
}

pub(super) fn intersect_rect(a: Rect, b: Rect) -> Option<Rect> {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.width).min(b.x + b.width);
    let y1 = (a.y + a.height).min(b.y + b.height);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
}

#[cfg(test)]
mod tests {
    use super::merge_rects;
    use aurea_raster::geometry::rect::Rect;

    fn covers(outer: Rect, inner: Rect) -> bool {
        outer.x <= inner.x
            && outer.y <= inner.y
            && outer.x + outer.width >= inner.x + inner.width
            && outer.y + outer.height >= inner.y + inner.height
    }

    #[test]
    fn merged_regions_are_few_and_cover_every_change() {
        let mut seed = 7u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            ((seed >> 8) % 1000) as f32
        };
        for count in [1usize, 2, 5, 9, 30, 80] {
            let rects: Vec<Rect> = (0..count)
                .map(|_| Rect::new(next(), next(), next() / 10.0 + 1.0, next() / 10.0 + 1.0))
                .collect();
            let mut merged = rects.clone();
            merge_rects(&mut merged, 4);
            assert!(merged.len() <= 4);
            for r in &rects {
                assert!(merged.iter().any(|m| covers(*m, *r)), "{r:?} left out");
            }
        }
        // two far apart stay two
        let mut apart = vec![
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Rect::new(500.0, 500.0, 10.0, 10.0),
        ];
        merge_rects(&mut apart, 4);
        assert_eq!(apart.len(), 2);
    }
}
