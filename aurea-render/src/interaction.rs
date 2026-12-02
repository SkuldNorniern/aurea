//! Click and hover callbacks for shapes drawn with an interactive ID.

use crate::collections::HashMap;
use crate::cpu::hit_test;
use crate::scene::command::DrawCommand;
use crate::scene::display_list::{DisplayItem, DisplayList};
use crate::types::InteractiveId;
use alloc::sync::Arc;
use alloc::vec::Vec;
use aurea_foundation::AureaResult;
use aurea_foundation::sync::Mutex;
use aurea_foundation::sync::PoisonError;
use aurea_raster::geometry::point::Point;

/// Callback for click events. Gets the point clicked.
pub type ClickCallback = Arc<dyn Fn(Point) -> AureaResult<()> + Send + Sync>;

/// Callback for hover events. Gets the point, and `true` on entering a shape or `false` on
/// leaving it.
pub type HoverCallback = Arc<dyn Fn(Point, bool) -> AureaResult<()> + Send + Sync>;

/// Click and hover callbacks, keyed by [`InteractiveId`]. Shapes drawn with an ID (through
/// `draw_interactive_*` on a recording context) are the ones hit. Hit tests read the display list
/// of the last frame.
///
/// ```
/// use std::sync::{Arc, Mutex};
///
/// use aurea_foundation::AureaResult;
/// use aurea_render::recording::RecordingContext;
/// use aurea_render::{
///     Color, DisplayList, InteractionRegistry, InteractiveId, Paint, Point, Rect,
/// };
///
/// fn main() -> AureaResult<()> {
///     let mut list = DisplayList::new();
///     let mut ctx = RecordingContext::new(&mut list, 100, 100);
///     let ink = Paint::new().color(Color::rgb(0, 0, 0));
///     ctx.draw_interactive_rect(InteractiveId(7), Rect::new(10.0, 10.0, 40.0, 40.0), &ink)?;
///     drop(ctx);
///
///     let clicks = Arc::new(Mutex::new(0));
///     let seen = Arc::clone(&clicks);
///     let registry = InteractionRegistry::new();
///     registry.register_click(
///         InteractiveId(7),
///         Arc::new(move |_| {
///             *seen.lock().unwrap() += 1;
///             Ok(())
///         }),
///     );
///     registry.handle_click(&list, Point::new(20.0, 20.0))?;
///     assert_eq!(*clicks.lock().unwrap(), 1);
///     Ok(())
/// }
/// ```
pub struct InteractionRegistry {
    click_callbacks: Mutex<HashMap<InteractiveId, ClickCallback>>,
    hover_callbacks: Mutex<HashMap<InteractiveId, HoverCallback>>,
    hover_state: Mutex<HashMap<InteractiveId, bool>>,
}

impl InteractionRegistry {
    /// Creates an empty registry.
    pub fn new() -> Self {
        Self {
            click_callbacks: Mutex::new(HashMap::default()),
            hover_callbacks: Mutex::new(HashMap::default()),
            hover_state: Mutex::new(HashMap::default()),
        }
    }

    /// Sets the click callback for `id`, replacing any before it.
    pub fn register_click(&self, id: InteractiveId, callback: ClickCallback) {
        let mut callbacks = self
            .click_callbacks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        callbacks.insert(id, callback);
    }

    /// Sets the hover callback for `id`, replacing any before it.
    pub fn register_hover(&self, id: InteractiveId, callback: HoverCallback) {
        let mut callbacks = self
            .hover_callbacks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        callbacks.insert(id, callback);
    }

    /// Drops the click and hover callbacks for `id`, and its hover state.
    pub fn unregister(&self, id: InteractiveId) {
        let mut click_callbacks = self
            .click_callbacks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        click_callbacks.remove(&id);

        let mut hover_callbacks = self
            .hover_callbacks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        hover_callbacks.remove(&id);

        let mut hover_state = self
            .hover_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        hover_state.remove(&id);
    }

    /// Clicks at `point`. Only the topmost interactive shape under it gets the click: its callback
    /// runs if it has one, and nothing below it does.
    pub fn handle_click(&self, display_list: &DisplayList, point: Point) -> AureaResult<()> {
        let items = display_list.items();

        for item in items.iter().rev() {
            if let Some(interactive_id) = item.interactive_id {
                if !item_hit(item, point) {
                    continue;
                }

                let callback = self
                    .click_callbacks
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&interactive_id)
                    .cloned();
                if let Some(callback) = callback {
                    callback(point)?;
                }
                return Ok(());
            }
        }

        Ok(())
    }

    /// Pointer at `point`. Calls the hover callbacks of every interactive shape under it that was
    /// not under the last call, with `true`, and of every one that was but no longer is, with
    /// `false`. Call it on each move.
    pub fn handle_hover(&self, display_list: &DisplayList, point: Point) -> AureaResult<()> {
        let current_hovered = self.hovered_ids(display_list, point);
        self.dispatch_hover_changes(point, &current_hovered)
    }

    fn hovered_ids(
        &self,
        display_list: &DisplayList,
        point: Point,
    ) -> HashMap<InteractiveId, bool> {
        let items = display_list.items();
        let mut current_hovered = HashMap::default();

        for item in items.iter().rev() {
            if let Some(interactive_id) = item.interactive_id.filter(|_| item_hit(item, point)) {
                current_hovered.insert(interactive_id, true);
            }
        }

        current_hovered
    }

    fn dispatch_hover_changes(
        &self,
        point: Point,
        current_hovered: &HashMap<InteractiveId, bool>,
    ) -> AureaResult<()> {
        let pending: Vec<(HoverCallback, bool)> = {
            let mut hover_state = self
                .hover_state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let hover_callbacks = self
                .hover_callbacks
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let mut pending = Vec::new();

            for id in current_hovered.keys() {
                if !hover_state.get(id).copied().unwrap_or(false) {
                    if let Some(callback) = hover_callbacks.get(id) {
                        pending.push((Arc::clone(callback), true));
                    }
                    hover_state.insert(*id, true);
                }
            }

            let previous_hovered: Vec<InteractiveId> = hover_state.keys().copied().collect();
            for id in previous_hovered {
                if !current_hovered.contains_key(&id) {
                    if let Some(callback) = hover_callbacks.get(&id) {
                        pending.push((Arc::clone(callback), false));
                    }
                    hover_state.remove(&id);
                }
            }

            pending
        };

        for (callback, entered) in pending {
            callback(point, entered)?;
        }

        Ok(())
    }
}

fn item_hit(item: &DisplayItem, point: Point) -> bool {
    if !hit_test::hit_test_rect(item.bounds, point) {
        return false;
    }

    if let Some(clip) = item.clip
        && !hit_test::hit_test_rect(clip, point)
    {
        return false;
    }

    match &item.command {
        DrawCommand::DrawRect(rect, _) => hit_test::hit_test_rect(*rect, point),
        DrawCommand::DrawRoundRect(rect, radius, _) => {
            hit_test::hit_test_round_rect(*rect, *radius, point)
        }
        DrawCommand::DrawCircle(center, radius, _) => {
            hit_test::hit_test_circle(*center, *radius, point)
        }
        DrawCommand::DrawPath(path, _) => hit_test::hit_test_path(path, point),
        _ => false,
    }
}

impl Default for InteractionRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::command::DrawCommand;
    use crate::scene::display_list::{CacheKey, DisplayIndex, DisplayItem};
    use aurea_raster::geometry::rect::Rect;
    use aurea_raster::paint::BlendMode;
    use aurea_raster::paint::Paint;
    use core::sync::atomic::{AtomicUsize, Ordering};

    fn interactive_rect(id: InteractiveId, rect: Rect) -> DisplayItem {
        DisplayItem::new_interactive(
            DisplayIndex(0),
            CacheKey::from_hash(1),
            rect,
            false,
            id,
            BlendMode::Normal,
            DrawCommand::DrawRect(rect, Paint::new()),
        )
    }

    #[test]
    fn a_click_outside_the_clip_misses() {
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut item = interactive_rect(InteractiveId(1), bounds);
        item.clip = Some(Rect::new(0.0, 0.0, 20.0, 100.0));

        assert!(item_hit(&item, Point::new(10.0, 50.0)), "inside the clip");
        assert!(
            !item_hit(&item, Point::new(60.0, 50.0)),
            "clipped away, so not on screen and not clickable"
        );
    }

    #[test]
    fn an_unclipped_shape_is_interactive_throughout() {
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        let item = interactive_rect(InteractiveId(1), bounds);

        assert!(item_hit(&item, Point::new(60.0, 50.0)));
    }

    #[test]
    fn click_callback_can_reenter_the_registry() {
        let registry = Arc::new(InteractionRegistry::new());
        let inner = Arc::clone(&registry);
        let ran = Arc::new(AtomicUsize::new(0));
        let ran_clone = Arc::clone(&ran);

        registry.register_click(
            InteractiveId(1),
            Arc::new(move |_| {
                inner.register_click(InteractiveId(2), Arc::new(|_| Ok(())));
                inner.unregister(InteractiveId(2));
                ran_clone.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }),
        );

        let mut list = DisplayList::new();
        list.push(interactive_rect(
            InteractiveId(1),
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ));

        registry
            .handle_click(&list, Point::new(5.0, 5.0))
            .expect("handle_click");
        assert_eq!(ran.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn hover_callback_can_reenter_the_registry() {
        let registry = Arc::new(InteractionRegistry::new());
        let inner = Arc::clone(&registry);
        let ran = Arc::new(AtomicUsize::new(0));
        let ran_clone = Arc::clone(&ran);

        registry.register_hover(
            InteractiveId(1),
            Arc::new(move |_, _| {
                inner.register_hover(InteractiveId(2), Arc::new(|_, _| Ok(())));
                inner.unregister(InteractiveId(2));
                ran_clone.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }),
        );

        let mut list = DisplayList::new();
        list.push(interactive_rect(
            InteractiveId(1),
            Rect::new(0.0, 0.0, 10.0, 10.0),
        ));

        registry
            .handle_hover(&list, Point::new(5.0, 5.0))
            .expect("enter");
        registry
            .handle_hover(&list, Point::new(50.0, 50.0))
            .expect("leave");
        assert_eq!(ran.load(Ordering::Relaxed), 2, "enter and leave both ran");
    }
}
