//! A splitter: two panes and the line between them, dragged or stepped with the arrow keys.

use super::look::Look;
use crate::AureaResult;
use crate::render::{Color, Rect};
use crate::ui::accessibility::Role;
use crate::ui::component::FocusRing;
use crate::ui::frame::{Response, Ui};
use crate::ui::paint::Component;
use crate::ui::state::{Channel, Interaction, Sense, WidgetId};
use crate::ui::theme::Theme;
use crate::window::{CursorIcon, KeyCode, PointerKind};

const GRAB: Channel = Channel::Custom(0xED00);

/// What a splitter draws in its gap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SplitterHandle {
    /// Nothing; the app draws it, or the gap stays empty.
    None,
    /// A thin divider across the gap.
    #[default]
    Line,
    /// A short pill centred on the gap, for a grip to take hold of.
    Grip,
}

/// How a splitter looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitterStyle {
    /// The handle at rest.
    pub line: Color,
    /// The handle hovered.
    pub hover: Color,
    /// The handle dragged.
    pub active: Color,
    /// What the handle is drawn as.
    pub handle: SplitterHandle,
    /// How thick the line is, between the panes.
    pub thickness: f32,
    /// How wide a mouse can catch it; the hit area is this, wider than the drawn handle.
    pub grab: f32,
    /// How wide a finger can catch it.
    pub touch_grab: f32,
}

impl SplitterStyle {
    /// Creates the default style from `theme`: a line that warms to the accent as it is hovered
    /// and dragged.
    pub fn new(theme: &Theme) -> Self {
        Self {
            line: theme.palette.border,
            hover: theme.palette.border.mix(theme.palette.accent, 0.5),
            active: theme.palette.accent,
            handle: SplitterHandle::Line,
            thickness: theme.border_width.max(1.0),
            grab: 8.0,
            touch_grab: 24.0,
        }
    }
}

/// Length of a grip along the splitter, and its width across it, logical pixels.
const GRIP_LEN: f32 = 28.0;
const GRIP_WIDTH: f32 = 4.0;

/// Two panes side by side, or stacked. `at` is the first pane's size in pixels, and drags and keys
/// update it.
///
/// ```rust,no_run
/// # use aurea::ui::{Splitter, Ui};
/// # fn f(ui: &mut Ui<'_, u8>, left_width: &mut f32) -> aurea::AureaResult<()> {
/// let at = aurea::Rect::new(0.0, 0.0, 800.0, 600.0);
/// let (left, right, _) = Splitter::new(left_width).min(120.0, 200.0).show(ui, 1, at)?;
/// ui.fill(left, ui.theme.palette.surface)?;
/// ui.fill(right, ui.theme.palette.surface)?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct Splitter<'v> {
    at: &'v mut f32,
    stacked: bool,
    min: (f32, f32),
    threshold: f32,
    step: f32,
    whole_pixels: bool,
    focusable: bool,
    label: &'v str,
    style: Option<SplitterStyle>,
}

impl<'v> Splitter<'v> {
    /// Creates a splitter with panes side by side, the first `at` pixels wide.
    pub fn new(at: &'v mut f32) -> Self {
        Self {
            at,
            stacked: false,
            min: (0.0, 0.0),
            threshold: 0.0,
            step: 8.0,
            whole_pixels: false,
            focusable: true,
            label: "",
            style: None,
        }
    }

    /// One pane over the other.
    #[must_use]
    pub fn stacked(mut self) -> Self {
        self.stacked = true;
        self
    }

    /// The smallest each pane goes. When the rect cannot fit both, it is shared in the ratio of
    /// these.
    #[must_use]
    pub fn min(mut self, first: f32, second: f32) -> Self {
        self.min = (first.max(0.0), second.max(0.0));
        self
    }

    /// How far a press must move before the line follows, so a click on it does not nudge it.
    #[must_use]
    pub fn threshold(mut self, distance: f32) -> Self {
        self.threshold = distance.max(0.0);
        self
    }

    /// How far an arrow key moves the line; 8 by default.
    #[must_use]
    pub fn step(mut self, step: f32) -> Self {
        self.step = step.max(0.0);
        self
    }

    /// Keeps the line on whole device pixels, so it and the panes' edges stay crisp.
    #[must_use]
    pub fn whole_pixels(mut self, whole: bool) -> Self {
        self.whole_pixels = whole;
        self
    }

    /// Whether Tab and a press give it the keyboard for the arrow keys; on by default. Off, only
    /// the pointer moves it.
    #[must_use]
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// What a screen reader calls it.
    #[must_use]
    pub fn label(mut self, label: &'v str) -> Self {
        self.label = label;
        self
    }

    /// Sets the style.
    #[must_use]
    pub fn style(mut self, style: SplitterStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// Draws the line in `rect` and gives the two panes' rects and the input.
    pub fn show<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<(Rect, Rect, Response)> {
        let look = self.look(ui, id, rect);
        look.paint_default(ui)?;
        Ok((look.parts.first, look.parts.second, look.response))
    }

    /// Takes the input as [`Splitter::show`] does and works out what it would draw, without
    /// drawing: the app draws it, or [`Look::paint_default`] does, or [`Look::paint_line`]. The
    /// panes' rects are in the parts.
    pub fn look<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> Look<SplitterParts> {
        let style = self.style.unwrap_or_else(|| SplitterStyle::new(ui.theme));
        let length = if self.stacked {
            rect.height
        } else {
            rect.width
        };
        let gap = split_gap(&style);
        let room = (length - gap).max(0.0);
        let before = *self.at;
        let mut at = settle(before, room, self.min);
        let grab = if ui.pointer_kind() == PointerKind::Touch {
            style.touch_grab
        } else {
            style.grab
        };
        let reach = line_rect(rect, self.stacked, at + gap / 2.0 - grab / 2.0, grab);
        let input = if self.focusable {
            ui.interact(id, 0, reach, Sense::Adjust, true)
        } else {
            ui.interact_without_focus(id, 0, reach, Sense::Adjust, true)
        };

        at = moved(
            ui,
            id,
            input,
            rect,
            self.stacked,
            at,
            room,
            (self.threshold, self.step),
        );
        at = settle(at, room, self.min);
        if self.whole_pixels {
            at = snap(at, ui.scale(), room, self.min);
        }
        *self.at = at;

        let eased = ui.eased(id, 0, input);
        if input.hovered || input.held {
            ui.set_cursor(if self.stacked {
                CursorIcon::ResizeVertical
            } else {
                CursorIcon::ResizeHorizontal
            });
        }
        ui.accessible_description(id, 0, Role::Splitter, self.label, None);
        let line = line_rect(rect, self.stacked, at, gap);

        let changed = at != before;
        if changed {
            ui.mark_changed();
        }
        let mut response = Response::new(reach, input);
        response.changed = changed;
        let (first, second) = panes(rect, self.stacked, at, gap);
        Look {
            rect,
            state: eased,
            held_at: ui.held_at(id, 0),
            response,
            parts: SplitterParts {
                line,
                first,
                second,
                stacked: self.stacked,
                style,
            },
        }
    }
}

/// What a [`Splitter`] draws, from [`Splitter::look`].
#[derive(Clone, Copy, Debug)]
pub struct SplitterParts {
    /// The gap between the panes, where the handle is drawn, after this frame's drag or keys.
    pub line: Rect,
    /// The first pane, left of or above the line.
    pub first: Rect,
    /// The second pane, right of or below the line.
    pub second: Rect,
    /// Whether one pane is over the other.
    pub stacked: bool,
    /// The style it draws with, the theme's unless one was given.
    pub style: SplitterStyle,
}

impl Look<SplitterParts> {
    /// The splitter's own look: the line.
    pub fn paint_default<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        self.paint_line(ui)
    }

    /// The handle in the gap, warmed as it is hovered and dragged, with its focus ring.
    pub fn paint_line<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        let style = &self.parts.style;
        let color = style
            .line
            .mix(style.hover, self.state.hover)
            .mix(style.active, self.state.press);
        let line = self.parts.line;
        match style.handle {
            SplitterHandle::None => {}
            SplitterHandle::Line => ui.fill(line, color)?,
            SplitterHandle::Grip => {
                let grip = if self.parts.stacked {
                    centred(line, GRIP_LEN, GRIP_WIDTH)
                } else {
                    centred(line, GRIP_WIDTH, GRIP_LEN)
                };
                ui.round(grip, GRIP_WIDTH / 2.0, color)?;
            }
        }
        FocusRing::new(ui.theme, 0.0, self.state.focus).paint(ui, line)
    }
}

/// The gap the panes are split around: the line's thickness, or the grip's width when that is more,
/// so that panes drawn after the grip leave it whole.
fn split_gap(style: &SplitterStyle) -> f32 {
    match style.handle {
        SplitterHandle::Grip => style.thickness.max(GRIP_WIDTH),
        SplitterHandle::None | SplitterHandle::Line => style.thickness,
    }
}

/// A `width` by `height` rect centred in `rect`.
fn centred(rect: Rect, width: f32, height: f32) -> Rect {
    Rect::new(
        rect.x + (rect.width - width) / 2.0,
        rect.y + (rect.height - height) / 2.0,
        width,
        height,
    )
}

/// Where this frame's drag or keys put the line at `at`.
#[allow(clippy::too_many_arguments)]
fn moved<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    input: Interaction,
    rect: Rect,
    stacked: bool,
    mut at: f32,
    room: f32,
    (threshold, step): (f32, f32),
) -> f32 {
    let origin = start(rect, stacked);
    // Where in the line the press landed, so it does not jump to the pointer.
    if let Some(press) = ui.press(id, 0) {
        let off = along(press.at.x, press.at.y, stacked) - origin - at;
        ui.set_animated(id, 0, GRAB, off);
    }
    if input.held {
        let off = ui.animated(id, 0, GRAB).unwrap_or(0.0);
        // Only setting it keeps it past this frame.
        ui.set_animated(id, 0, GRAB, off);
        let far = threshold <= 0.0 || ui.dragged_past(id, 0, input, threshold);
        if far && let Some(p) = ui.pointer() {
            at = along(p.x, p.y, stacked) - origin - off;
        }
    }
    if !input.focused {
        return at;
    }
    let (back, ahead) = if stacked {
        (KeyCode::Up, KeyCode::Down)
    } else {
        (KeyCode::Left, KeyCode::Right)
    };
    for (key, _) in ui.keys() {
        match key {
            k if k == back => at -= step,
            k if k == ahead => at += step,
            KeyCode::Home => at = 0.0,
            KeyCode::End => at = room,
            _ => {}
        }
    }
    at
}

fn along(x: f32, y: f32, stacked: bool) -> f32 {
    if stacked { y } else { x }
}

fn start(rect: Rect, stacked: bool) -> f32 {
    along(rect.x, rect.y, stacked)
}

fn line_rect(rect: Rect, stacked: bool, at: f32, thickness: f32) -> Rect {
    if stacked {
        Rect::new(rect.x, rect.y + at, rect.width, thickness)
    } else {
        Rect::new(rect.x + at, rect.y, thickness, rect.height)
    }
}

fn panes(rect: Rect, stacked: bool, at: f32, thickness: f32) -> (Rect, Rect) {
    if stacked {
        rect.split_top(at, thickness)
    } else {
        rect.split_left(at, thickness)
    }
}

/// `at` on a whole device pixel at `scale`, still inside what [`settle`] allows.
fn snap(at: f32, scale: f32, room: f32, (first, second): (f32, f32)) -> f32 {
    let scale = scale.max(f32::EPSILON);
    let lo = (first * scale).ceil() / scale;
    let hi = ((room - second) * scale).floor() / scale;
    let snapped = (at * scale).round() / scale;
    if lo > hi {
        snapped
    } else {
        snapped.clamp(lo, hi)
    }
}

/// `at` kept inside `room`, each pane at its least. When both do not fit, `room` is shared in the
/// ratio of the two least.
fn settle(at: f32, room: f32, (first, second): (f32, f32)) -> f32 {
    let least = first + second;
    if least > room {
        return if least > 0.0 {
            room * first / least
        } else {
            0.0
        };
    }
    at.clamp(first, room - second)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::TextField;
    use crate::ui::rig::Rig;
    use std::cell::Cell;

    const AREA: Rect = Rect::new(0.0, 0.0, 400.0, 200.0);

    fn show(rig: &mut Rig, at: &mut f32) -> (Rect, Rect, Response) {
        rig.frame(|ui| {
            Splitter::new(at)
                .min(50.0, 100.0)
                .show(ui, 1, AREA)
                .expect("draw")
        })
    }

    #[test]
    fn panes_fill_the_rect_around_the_line() {
        let mut rig = Rig::new(400, 200).still();
        let mut at = 120.0;
        let (first, second, _) = show(&mut rig, &mut at);
        let thick = SplitterStyle::new(&rig.theme).thickness;
        assert_eq!(first, Rect::new(0.0, 0.0, 120.0, 200.0));
        assert_eq!(second.x, 120.0 + thick);
        assert_eq!(second.right(), 400.0);
    }

    #[test]
    fn dragging_follows_the_pointer_and_stops_at_the_least() {
        let mut rig = Rig::new(400, 200).still();
        let mut at = 120.0;
        show(&mut rig, &mut at);
        rig.at(122, 50);
        show(&mut rig, &mut at);
        rig.button(122, 50, true);
        show(&mut rig, &mut at);
        rig.drag_to(202, 50);
        let (.., response) = show(&mut rig, &mut at);
        assert_eq!(at, 200.0, "the press's place in the line stays under it");
        assert!(response.changed);
        for x in [212, 230] {
            rig.drag_to(x, 50);
            show(&mut rig, &mut at);
            assert_eq!(at, x as f32 - 2.0, "and keeps there for the whole drag");
        }
        rig.drag_to(399, 50);
        show(&mut rig, &mut at);
        let thick = SplitterStyle::new(&rig.theme).thickness;
        assert_eq!(at, 400.0 - thick - 100.0);
        rig.drag_to(0, 50);
        show(&mut rig, &mut at);
        assert_eq!(at, 50.0);
    }

    #[test]
    fn a_threshold_holds_the_line_until_the_press_moves_past_it() {
        let mut rig = Rig::new(400, 200).still();
        let mut at = 120.0;
        let show = |rig: &mut Rig, at: &mut f32| {
            rig.frame(|ui| {
                Splitter::new(at)
                    .threshold(6.0)
                    .show(ui, 1, AREA)
                    .expect("draw")
            })
        };
        show(&mut rig, &mut at);
        rig.at(122, 50);
        show(&mut rig, &mut at);
        rig.button(122, 50, true);
        show(&mut rig, &mut at);
        rig.drag_to(126, 50);
        show(&mut rig, &mut at);
        assert_eq!(at, 120.0, "a small wobble does not move it");
        rig.drag_to(140, 50);
        show(&mut rig, &mut at);
        assert_eq!(
            at, 138.0,
            "past it, the press's place in the line is under it again"
        );
        rig.drag_to(124, 50);
        show(&mut rig, &mut at);
        assert_eq!(
            at, 122.0,
            "and it keeps following back inside the threshold"
        );
    }

    #[test]
    fn whole_pixels_keeps_the_line_on_device_pixels() {
        let mut rig = Rig::new(400, 200).still();
        let mut at = 120.4;
        rig.frame(|ui| {
            Splitter::new(&mut at)
                .whole_pixels(true)
                .min(50.3, 0.0)
                .show(ui, 1, AREA)
                .expect("draw")
        });
        assert_eq!(at, 120.0);
        let mut at = 10.0;
        rig.frame(|ui| {
            Splitter::new(&mut at)
                .whole_pixels(true)
                .min(50.3, 0.0)
                .show(ui, 1, AREA)
                .expect("draw")
        });
        assert_eq!(at, 51.0, "rounding never takes a pane below its least");
        assert_eq!(snap(10.2, 2.0, 400.0, (0.0, 0.0)), 10.0);
        assert_eq!(
            snap(10.3, 2.0, 400.0, (0.0, 0.0)),
            10.5,
            "half pixels at 2x"
        );
    }

    #[test]
    fn arrow_keys_step_it_once_it_has_the_keyboard() {
        let mut rig = Rig::new(400, 200).still();
        let mut at = 120.0;
        show(&mut rig, &mut at);
        rig.key(KeyCode::Tab);
        show(&mut rig, &mut at);
        rig.key(KeyCode::Right);
        show(&mut rig, &mut at);
        assert_eq!(at, 128.0);
        rig.key(KeyCode::Home);
        show(&mut rig, &mut at);
        assert_eq!(at, 50.0);
    }

    #[test]
    fn an_unfocusable_one_is_no_tab_stop_and_still_drags() {
        let mut rig = Rig::new(400, 200).still();
        let mut at = 120.0;
        let show = |rig: &mut Rig, at: &mut f32| {
            rig.frame(|ui| {
                Splitter::new(at)
                    .focusable(false)
                    .show(ui, 1, AREA)
                    .expect("draw")
            })
        };
        show(&mut rig, &mut at);
        rig.key(KeyCode::Tab);
        let (.., response) = show(&mut rig, &mut at);
        assert!(!response.focused, "Tab passes it by");
        rig.key(KeyCode::Right);
        show(&mut rig, &mut at);
        assert_eq!(at, 120.0);
        rig.at(122, 50);
        show(&mut rig, &mut at);
        rig.button(122, 50, true);
        let (.., response) = show(&mut rig, &mut at);
        assert!(!response.focused, "a press does not focus it");
        rig.drag_to(152, 50);
        show(&mut rig, &mut at);
        assert_eq!(at, 150.0, "it still drags");
    }

    #[test]
    fn a_press_on_an_unfocusable_one_leaves_the_focus_in_the_field() {
        let mut rig = Rig::new(400, 200).still();
        let (mut field, mut next, mut at) = (String::new(), String::new(), 120.0_f32);
        let mut show = |rig: &mut Rig, at: &mut f32| {
            rig.frame(|ui| {
                let a = TextField::new(&mut field)
                    .show(ui, 1, Rect::new(0.0, 0.0, 400.0, 30.0))
                    .expect("draw");
                Splitter::new(at)
                    .focusable(false)
                    .show(ui, 2, Rect::new(0.0, 40.0, 400.0, 100.0))
                    .expect("draw");
                let b = TextField::new(&mut next)
                    .show(ui, 3, Rect::new(0.0, 150.0, 400.0, 30.0))
                    .expect("draw");
                (a.focused, b.focused)
            })
        };
        show(&mut rig, &mut at);
        rig.click(50, 15);
        assert_eq!(show(&mut rig, &mut at), (true, false));
        rig.at(122, 90);
        show(&mut rig, &mut at);
        rig.button(122, 90, true);
        assert_eq!(show(&mut rig, &mut at), (true, false), "the press keeps it");
        rig.drag_to(152, 90);
        show(&mut rig, &mut at);
        rig.button(152, 90, false);
        assert_eq!(show(&mut rig, &mut at), (true, false));
        assert_eq!(at, 150.0, "it still drags");
        rig.key(KeyCode::Tab);
        assert_eq!(
            show(&mut rig, &mut at),
            (false, true),
            "Tab goes on past the field"
        );
    }

    #[test]
    fn step_sets_how_far_a_key_moves_it() {
        let mut rig = Rig::new(400, 200).still();
        let mut at = 120.0;
        let show = |rig: &mut Rig, at: &mut f32| {
            rig.frame(|ui| Splitter::new(at).step(1.0).show(ui, 1, AREA).expect("draw"))
        };
        show(&mut rig, &mut at);
        rig.key(KeyCode::Tab);
        show(&mut rig, &mut at);
        rig.key(KeyCode::Right);
        show(&mut rig, &mut at);
        assert_eq!(at, 121.0);
    }

    #[test]
    fn look_draws_the_apps_line_and_still_drags() {
        let mut rig = Rig::new(400, 200).still();
        let mut at = 120.0;
        let show = |rig: &mut Rig, at: &mut f32| {
            rig.frame(|ui| {
                let split = Splitter::new(at).min(50.0, 100.0).look(ui, 1, AREA);
                ui.fill(split.parts.line, Color::rgb(0, 200, 0))
                    .expect("draw");
                (split.parts.first, split.response)
            })
        };
        show(&mut rig, &mut at);
        assert_eq!(
            rig.pixel(120, 100),
            [0, 200, 0, 255],
            "the app's line, not the default"
        );
        rig.at(122, 50);
        show(&mut rig, &mut at);
        rig.button(122, 50, true);
        show(&mut rig, &mut at);
        rig.drag_to(152, 50);
        let (first, response) = show(&mut rig, &mut at);
        assert_eq!(at, 150.0, "the click still drags it");
        assert_eq!(first.width, 150.0);
        assert!(response.changed);
    }

    #[test]
    fn stacked_splits_the_height() {
        let mut rig = Rig::new(400, 200).still();
        let mut at = 60.0;
        let (first, second, _) = rig.frame(|ui| {
            Splitter::new(&mut at)
                .stacked()
                .show(ui, 1, AREA)
                .expect("draw")
        });
        assert_eq!(first, Rect::new(0.0, 0.0, 400.0, 60.0));
        assert!(second.y > 60.0 && second.bottom() == 200.0);
    }

    #[test]
    fn the_handle_is_a_line_a_grip_or_nothing() {
        let mut rig = Rig::new(400, 200).still();
        let draw = |rig: &mut Rig, handle: SplitterHandle| {
            let style = SplitterStyle {
                handle,
                ..SplitterStyle::new(&rig.theme)
            };
            let mut at = 120.0;
            rig.frame(|ui| {
                ui.fill(AREA, Color::rgb(10, 10, 10)).expect("draw");
                Splitter::new(&mut at)
                    .style(style)
                    .show(ui, 1, AREA)
                    .expect("draw");
            });
        };
        draw(&mut rig, SplitterHandle::None);
        let empty = rig.pixel(120, 100);
        assert_eq!(rig.pixel(120, 5), empty);
        draw(&mut rig, SplitterHandle::Grip);
        assert_ne!(
            rig.pixel(120, 100),
            empty,
            "the grip is on the gap's centre"
        );
        assert_eq!(rig.pixel(120, 5), empty, "and short of the top");
        draw(&mut rig, SplitterHandle::Line);
        assert_ne!(rig.pixel(120, 5), empty, "the line runs the whole height");
    }

    #[test]
    fn a_grip_keeps_its_pixels_under_panes_drawn_after_it() {
        let mut rig = Rig::new(400, 200).still();
        let style = SplitterStyle {
            handle: SplitterHandle::Grip,
            ..SplitterStyle::new(&rig.theme)
        };
        let surface = Color::rgb(40, 40, 60);
        let mut at = 200.0;
        rig.frame(|ui| {
            let (first, second, _) = Splitter::new(&mut at)
                .style(style)
                .show(ui, 1, AREA)
                .expect("draw");
            ui.fill(first, surface).expect("draw");
            ui.fill(second, surface).expect("draw");
        });
        let grip = [style.line.b, style.line.g, style.line.r, 255];
        for x in [200, 202, 203] {
            assert_eq!(rig.pixel(x, 100), grip, "the grip's column {x}");
        }
        assert_eq!(rig.pixel(199, 100), [60, 40, 40, 255], "the first pane");
    }

    #[test]
    fn too_small_a_rect_shares_it_by_the_least() {
        assert_eq!(settle(10.0, 30.0, (20.0, 40.0)), 10.0);
        assert_eq!(settle(90.0, 0.0, (0.0, 0.0)), 0.0);
        assert_eq!(settle(90.0, 100.0, (0.0, 20.0)), 80.0);
    }

    /// Draws the splitter with a button and a list in its first pane, and records whether each is
    /// hovered.
    fn panes(ui: &mut Ui<'_, u8>, at: &mut f32, button: &Cell<bool>, row: &Cell<bool>) {
        let (first, _, _) = Splitter::new(at)
            .min(50.0, 100.0)
            .show(ui, 1, AREA)
            .expect("split");
        let picked = crate::ui::Button::new("Pick")
            .show(ui, 2, Rect::new(first.x, first.y, 50.0, 30.0))
            .expect("button");
        button.set(picked.hovered);
        let mut offset = 0.0;
        crate::ui::ListView::new(&mut offset, 10, 30.0)
            .show(ui, 3, Rect::new(first.x, 40.0, 50.0, 160.0), |ui, r| {
                if r.index == 0 {
                    row.set(r.hovered);
                }
                ui.fill(r.rect, ui.theme.palette.surface)
            })
            .expect("list");
    }

    #[test]
    fn a_drag_past_the_least_hovers_nothing_until_release() {
        let mut rig = Rig::new(400, 200).still();
        let (button, row) = (Cell::new(false), Cell::new(false));
        let mut at = 120.0;
        let draw = |rig: &mut Rig, at: &mut f32| {
            rig.frame(|ui| panes(ui, at, &button, &row));
        };
        draw(&mut rig, &mut at);
        rig.at(121, 100);
        draw(&mut rig, &mut at);
        rig.button(121, 100, true);
        draw(&mut rig, &mut at);
        rig.drag_to(10, 20);
        draw(&mut rig, &mut at);
        draw(&mut rig, &mut at);
        assert_eq!(at, 50.0, "the drag stopped at the least");
        assert!(!button.get(), "the button under the pointer is not hovered");
        rig.drag_to(10, 50);
        draw(&mut rig, &mut at);
        draw(&mut rig, &mut at);
        assert!(!row.get(), "the list row under the pointer is not hovered");
        rig.button(10, 50, false);
        draw(&mut rig, &mut at);
        rig.at(10, 50);
        draw(&mut rig, &mut at);
        draw(&mut rig, &mut at);
        assert!(row.get(), "hover works again after release");
        rig.at(10, 20);
        draw(&mut rig, &mut at);
        draw(&mut rig, &mut at);
        assert!(button.get(), "and on the button");
    }
}
