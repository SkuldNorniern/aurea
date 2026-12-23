//! Display list management with cacheability metadata.

use crate::scene::command::DrawCommand;
use crate::types::InteractiveId;
use alloc::sync::Arc;
use alloc::vec::Vec;
use aurea_raster::geometry::path::Path;
use aurea_raster::geometry::path::PathCommand;
use aurea_raster::geometry::rect::Rect;
use aurea_raster::paint::BlendMode;
use aurea_raster::paint::gradient::{GradientStop, INLINE_STOPS};
use core::mem::take;

/// Where an item sits in this frame's display list.
///
/// ```
/// use aurea_render::DisplayIndex;
///
/// let first = DisplayIndex::new();
/// let second = DisplayIndex::new();
/// assert_ne!(first, second);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DisplayIndex(pub u64);

impl DisplayIndex {
    /// A process-unique value, for a caller that needs one outside a frame. Repeats after 2^32
    /// calls on 32-bit targets.
    pub fn new() -> Self {
        use core::sync::atomic::{AtomicUsize, Ordering};
        static COUNTER: AtomicUsize = AtomicUsize::new(1);
        Self(COUNTER.fetch_add(1, Ordering::Relaxed) as u64)
    }
}

impl Default for DisplayIndex {
    fn default() -> Self {
        Self::new()
    }
}

/// Identifies an item's drawing for caches: a hash of its content, style, scale and font.
///
/// ```
/// use aurea_render::CacheKey;
///
/// let key = CacheKey::compute(7, 3, 2.0, 11);
/// assert_eq!(key, CacheKey::compute(7, 3, 2.0, 11));
/// assert_ne!(key, CacheKey::compute(7, 3, 1.0, 11), "another scale");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CacheKey(pub u64);

impl CacheKey {
    /// A key that is `hash` as it is.
    pub fn from_hash(hash: u64) -> Self {
        Self(hash)
    }

    /// A key from the content, style, scale and font hashes. Equal inputs give equal keys.
    pub fn compute(content_hash: u64, style_hash: u64, scale: f32, font_hash: u64) -> Self {
        use aurea_foundation::FastHasher;
        use core::hash::{Hash, Hasher};

        let mut hasher = FastHasher::default();
        content_hash.hash(&mut hasher);
        style_hash.hash(&mut hasher);
        (scale.to_bits()).hash(&mut hasher);
        font_hash.hash(&mut hasher);
        Self(hasher.finish())
    }
}

/// One draw command with the state it was recorded under: bounds, clip, opacity, blend mode and
/// cache key.
///
/// ```
/// use aurea_render::{BlendMode, CacheKey, Color, DisplayIndex, DisplayItem, DrawCommand, Rect};
///
/// let command = DrawCommand::Clear(Color::rgb(0, 0, 0));
/// let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
/// let index = DisplayIndex(1);
/// let item = DisplayItem::new(index, CacheKey(2), bounds, true, BlendMode::Normal, command)
///     .opacity(1.5);
/// assert_eq!(item.opacity, 1.0, "opacity stays within 0 to 1");
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct DisplayItem {
    /// Stable identity for this item.
    pub index: DisplayIndex,
    /// Cache key for this item (hash of content + style + scale + font).
    pub cache_key: CacheKey,
    /// Bounding rectangle for damage calculation.
    pub bounds: Rect,
    /// Whether this item is fully opaque (skips damage for covered regions).
    pub opaque: bool,
    /// Interactive ID if this shape should respond to mouse/touch events.
    pub interactive_id: Option<InteractiveId>,
    /// Blend mode when compositing this item.
    pub blend_mode: BlendMode,
    /// Opacity this item was recorded under, `0.0..=1.0`.
    pub opacity: f32,
    /// Active clip when this item was recorded, in physical pixels.
    pub clip: Option<Rect>,
    /// Non-rectangular clips this item was recorded under, in physical pixels; `clip` holds
    /// their bounds.
    pub clip_paths: Option<Arc<[Path]>>,
    /// The actual draw command.
    pub command: DrawCommand,
}

impl DisplayItem {
    /// An item with full opacity, no clip and no interactive ID. Set the clip and opacity with
    /// [`clip`](Self::clip) and [`opacity`](Self::opacity).
    pub fn new(
        index: DisplayIndex,
        cache_key: CacheKey,
        bounds: Rect,
        opaque: bool,
        blend_mode: BlendMode,
        command: DrawCommand,
    ) -> Self {
        Self {
            index,
            cache_key,
            bounds,
            opaque,
            interactive_id: None,
            blend_mode,
            opacity: 1.0,
            clip: None,
            clip_paths: None,
            command,
        }
    }

    /// Sets the clip this item was recorded under.
    #[must_use]
    pub fn clip(mut self, clip: Option<Rect>) -> Self {
        self.clip = clip;
        self
    }

    /// Old name of [`clip`](Self::clip).
    #[deprecated(since = "0.2.0", note = "use `clip`")]
    #[must_use]
    pub fn with_clip(self, clip: Option<Rect>) -> Self {
        self.clip(clip)
    }

    /// Sets the non-rectangular clips this item was recorded under.
    #[must_use]
    pub fn clip_paths(mut self, paths: Option<Arc<[Path]>>) -> Self {
        self.clip_paths = paths;
        self
    }

    /// Old name of [`clip_paths`](Self::clip_paths).
    #[deprecated(since = "0.2.0", note = "use `clip_paths`")]
    #[must_use]
    pub fn with_clip_paths(self, paths: Option<Arc<[Path]>>) -> Self {
        self.clip_paths(paths)
    }

    /// Sets the opacity this item was recorded under.
    #[must_use]
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity.clamp(0.0, 1.0);
        self
    }

    /// Old name of [`opacity`](Self::opacity).
    #[deprecated(since = "0.2.0", note = "use `opacity`")]
    #[must_use]
    pub fn with_opacity(self, opacity: f32) -> Self {
        self.opacity(opacity)
    }

    /// Create a new interactive display item.
    pub fn new_interactive(
        index: DisplayIndex,
        cache_key: CacheKey,
        bounds: Rect,
        opaque: bool,
        interactive_id: InteractiveId,
        blend_mode: BlendMode,
        command: DrawCommand,
    ) -> Self {
        Self {
            index,
            cache_key,
            bounds,
            opaque,
            interactive_id: Some(interactive_id),
            blend_mode,
            opacity: 1.0,
            clip: None,
            clip_paths: None,
            command,
        }
    }

    /// Check if this item intersects with a damage region.
    pub fn intersects(&self, damage: &Rect) -> bool {
        self.bounds.x < damage.x + damage.width
            && self.bounds.x + self.bounds.width > damage.x
            && self.bounds.y < damage.y + damage.height
            && self.bounds.y + self.bounds.height > damage.y
    }
}

/// The draw commands for one frame, in submission order.
///
/// ```
/// use aurea_render::{
///     BlendMode, CacheKey, Color, DisplayIndex, DisplayItem, DisplayList, DrawCommand, Rect,
/// };
///
/// let mut list = DisplayList::new();
/// let clear = DrawCommand::Clear(Color::rgb(0, 0, 0));
/// let bounds = Rect::new(0.0, 0.0, 4.0, 4.0);
/// let index = DisplayIndex(0);
/// list.push(DisplayItem::new(index, CacheKey(0), bounds, true, BlendMode::Normal, clear));
/// assert_eq!(list.items().len(), 1);
///
/// list.clear();
/// assert!(list.items().is_empty());
/// ```
#[derive(Debug, Default)]
pub struct DisplayList {
    items: Vec<DisplayItem>,
    last_clear: usize,
    /// Last frame's path storage.
    spare_commands: Vec<Vec<PathCommand>>,
    /// Commands the spare path storage can hold between them.
    spare_capacity: usize,
    /// Last frame's stop storage of gradients past the inline stops.
    spare_stops: Vec<Vec<GradientStop>>,
    /// Clip path sets with their hashes, for the next item under the same clips to share.
    clip_sets: Vec<(u64, Arc<[Path]>)>,
}

// about 2 MB of path storage at most.
const MAX_SPARE_PATHS: usize = 4096;
const MAX_SPARE_CAPACITY: usize = 64 * 1024;
const MAX_SPARE_STOPS: usize = 256;
const MAX_CLIP_SETS: usize = 256;
const MAX_STOPS: usize = 32;

/// Keeps `stops` for reuse, if there is room.
fn keep_stops(spare: &mut Vec<Vec<GradientStop>>, stops: Option<Vec<GradientStop>>) {
    if let Some(mut stops) = stops
        && stops.capacity() > 0
        && stops.capacity() <= MAX_STOPS
        && spare.len() < MAX_SPARE_STOPS
    {
        stops.clear();
        spare.push(stops);
    }
}

impl DisplayList {
    /// An empty list.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends an item.
    pub fn push(&mut self, item: DisplayItem) {
        if matches!(item.command, DrawCommand::Clear(_)) {
            self.last_clear = self.items.len();
        }
        self.items.push(item);
    }

    /// The items, in submission order.
    pub fn items(&self) -> &[DisplayItem] {
        &self.items
    }

    pub(crate) fn items_since_clear(&self) -> &[DisplayItem] {
        &self.items[self.last_clear..]
    }

    /// Drops every item, keeping the allocation for the next frame.
    pub fn clear(&mut self) {
        let mut items = take(&mut self.items);
        for item in items.drain(..) {
            self.recycle(item.command);
        }
        self.items = items;
        self.last_clear = 0;
    }

    /// Keeps the items `keep` says yes to, in order, and drops the rest. Call it after recording,
    /// before the frame is drawn, to split a frame's cost by part.
    ///
    /// ```
    /// use aurea_render::{
    ///     BlendMode, CacheKey, Color, DisplayIndex, DisplayItem, DisplayList, DrawCommand, Rect,
    /// };
    ///
    /// let mut list = DisplayList::new();
    /// let bounds = Rect::new(0.0, 0.0, 4.0, 4.0);
    /// for i in 0..3 {
    ///     let rect = DrawCommand::Clear(Color::rgb(i, 0, 0));
    ///     let item = DisplayItem::new(DisplayIndex(i as u64), CacheKey(0), bounds, true, BlendMode::Normal, rect);
    ///     list.push(item);
    /// }
    /// list.retain(|item| item.index != DisplayIndex(1));
    /// assert_eq!(list.len(), 2);
    /// ```
    pub fn retain(&mut self, mut keep: impl FnMut(&DisplayItem) -> bool) {
        let mut items = take(&mut self.items);
        let mut kept = 0;
        self.last_clear = 0;
        for at in 0..items.len() {
            if keep(&items[at]) {
                if matches!(items[at].command, DrawCommand::Clear(_)) {
                    self.last_clear = kept;
                }
                items.swap(kept, at);
                kept += 1;
            }
        }
        for item in items.drain(kept..) {
            self.recycle(item.command);
        }
        self.items = items;
    }

    /// Keeps a dropped command's path and stop storage for the next frame.
    fn recycle(&mut self, command: DrawCommand) {
        match command {
            DrawCommand::DrawPath(path, _) => self.give_commands(path.commands),
            DrawCommand::FillLinearGradient(mut grad, _) => {
                let stops = grad.take_stop_vec();
                keep_stops(&mut self.spare_stops, stops);
            }
            DrawCommand::FillRadialGradient(mut grad, _) => {
                let stops = grad.take_stop_vec();
                keep_stops(&mut self.spare_stops, stops);
            }
            _ => {}
        }
    }

    /// The set of `base` then `top` as clip paths, which hash to `hash`. Equal sets are shared
    /// from one frame to the next, and one nobody holds is rewritten in place, so a steady
    /// frame allocates nothing for its clips.
    pub(crate) fn clip_set(&mut self, hash: u64, base: &[Path], top: Option<&Path>) -> Arc<[Path]> {
        let len = base.len() + usize::from(top.is_some());
        let same = |set: &[Path]| {
            set.len() == len
                && set[..base.len()] == *base
                && top.is_none_or(|top| set[base.len()] == *top)
        };
        if let Some((_, set)) = self
            .clip_sets
            .iter()
            .rev()
            .find(|(at, set)| *at == hash && same(set))
        {
            return Arc::clone(set);
        }
        for (at, set) in &mut self.clip_sets {
            if set.len() == len
                && let Some(slots) = Arc::get_mut(set)
            {
                for (slot, path) in slots.iter_mut().zip(base.iter().chain(top)) {
                    slot.commands.clear();
                    slot.commands.extend_from_slice(&path.commands);
                    slot.fill_rule = path.fill_rule;
                }
                *at = hash;
                return Arc::clone(set);
            }
        }
        let set: Arc<[Path]> = base.iter().chain(top).cloned().collect();
        if self.clip_sets.len() >= MAX_CLIP_SETS {
            self.clip_sets.remove(0);
        }
        self.clip_sets.push((hash, Arc::clone(&set)));
        set
    }

    /// Keeps path storage for reuse, if there is room.
    pub(crate) fn give_commands(&mut self, mut commands: Vec<PathCommand>) {
        let capacity = commands.capacity();
        if capacity > 0
            && self.spare_commands.len() < MAX_SPARE_PATHS
            && self.spare_capacity + capacity <= MAX_SPARE_CAPACITY
        {
            commands.clear();
            self.spare_capacity += capacity;
            self.spare_commands.push(commands);
        }
    }

    /// Empty path storage, reused if any.
    pub(crate) fn take_commands(&mut self) -> Vec<PathCommand> {
        let commands = self.spare_commands.pop().unwrap_or_default();
        self.spare_capacity = self.spare_capacity.saturating_sub(commands.capacity());
        commands
    }

    /// Spare stop storage holding `stops`, or none while they fit inline.
    pub(crate) fn spilled_stops(&mut self, stops: &[GradientStop]) -> Option<Vec<GradientStop>> {
        if stops.len() <= INLINE_STOPS {
            return None;
        }
        let mut own = self.spare_stops.pop().unwrap_or_default();
        own.extend_from_slice(stops);
        Some(own)
    }

    /// Drops the spare storage.
    pub(crate) fn trim_memory(&mut self) {
        self.spare_commands = Vec::new();
        self.spare_capacity = 0;
        self.spare_stops = Vec::new();
        self.clip_sets = Vec::new();
    }

    /// How many items the list holds.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the list holds nothing.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aurea_raster::geometry::point::Point;
    use aurea_raster::paint::Paint;
    use aurea_raster::paint::color::Color;

    fn path_item(commands: Vec<PathCommand>) -> DisplayItem {
        let mut path = Path::new();
        path.commands = commands;
        DisplayItem::new(
            DisplayIndex(0),
            CacheKey::from_hash(0),
            Rect::new(0.0, 0.0, 1.0, 1.0),
            false,
            BlendMode::Normal,
            DrawCommand::DrawPath(path, Paint::new()),
        )
    }

    #[test]
    fn clearing_keeps_path_storage_for_the_next_frame() {
        let mut list = DisplayList::new();
        let commands = vec![PathCommand::MoveTo(Point::new(1.0, 2.0))];
        let storage = commands.as_ptr();
        list.push(path_item(commands));
        list.clear();
        let reused = list.take_commands();
        assert_eq!(reused.as_ptr(), storage);
        assert!(reused.is_empty());
    }

    #[test]
    fn retaining_keeps_order_the_last_clear_and_dropped_storage() {
        let mut list = DisplayList::new();
        let marked = |at: u64, command: DrawCommand| {
            let bounds = Rect::new(0.0, 0.0, 1.0, 1.0);
            let index = DisplayIndex(at);
            DisplayItem::new(
                index,
                CacheKey(0),
                bounds,
                false,
                BlendMode::Normal,
                command,
            )
        };
        let clear = || DrawCommand::Clear(Color::rgb(0, 0, 0));
        let path = || {
            let commands = vec![PathCommand::Close];
            DrawCommand::DrawPath(
                Path {
                    commands,
                    ..Path::new()
                },
                Paint::new(),
            )
        };
        list.push(marked(0, clear()));
        list.push(marked(1, path()));
        list.push(marked(2, clear()));
        list.push(marked(3, path()));
        list.retain(|item| item.index != DisplayIndex(1) && item.index != DisplayIndex(2));
        let order: Vec<u64> = list.items().iter().map(|i| i.index.0).collect();
        assert_eq!(order, [0, 3]);
        assert_eq!(list.items_since_clear().len(), 2);
        assert_eq!(
            list.take_commands().capacity(),
            1,
            "the dropped path's storage"
        );
    }

    #[test]
    fn clearing_drops_paths_past_the_budget() {
        let mut list = DisplayList::new();
        list.push(path_item(Vec::with_capacity(MAX_SPARE_CAPACITY + 1)));
        list.clear();
        assert_eq!(list.take_commands().capacity(), 0);
    }

    #[test]
    fn equal_clip_sets_are_shared_and_a_free_one_is_rewritten_in_place() {
        let mut list = DisplayList::new();
        let line = |x: f32| {
            let mut path = Path::new();
            path.commands = vec![PathCommand::MoveTo(Point::new(x, 0.0))];
            path
        };
        let first = list.clip_set(1, &[], Some(&line(1.0)));
        let again = list.clip_set(1, &[], Some(&line(1.0)));
        assert!(Arc::ptr_eq(&first, &again));
        let at = Arc::as_ptr(&first);
        drop((first, again));
        // nobody else holds the set now, so a different one of the same size reuses it
        let other = list.clip_set(2, &[], Some(&line(2.0)));
        assert_eq!(Arc::as_ptr(&other), at);
        assert_eq!(other[0], line(2.0));
    }

    #[test]
    fn trimming_drops_the_spare_storage() {
        let mut list = DisplayList::new();
        list.push(path_item(vec![PathCommand::Close]));
        list.clear();
        list.trim_memory();
        assert_eq!(list.take_commands().capacity(), 0);
    }
}
