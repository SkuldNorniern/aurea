//! A headless UI to test canvas widgets against: frames drawn on the CPU with no window, input
//! sent by hand, a clock that moves only when told to, a clipboard of its own, and the
//! accessibility tree to find controls by role and name.
//!
//! Input takes effect on the next frame, as it does in an app. Every [`Harness`] holds the time and
//! the clipboard on its thread until it is dropped, so tooltips, carets, toasts, eased values
//! and [`Keymap::dispatch`](crate::input::keymap::Keymap::dispatch) all read the harness's [`Harness::now`].
//!
//! Needs the `test-harness` feature, which turns on `accessibility` for the tree.
//!
//! ```
//! use aurea::render::Rect;
//! use aurea::ui::Button;
//! use aurea::ui::accessibility::Role;
//! use aurea::ui::harness::{Harness, Invoke};
//!
//! let mut h = Harness::<u8>::new((200, 80));
//! let draw = |h: &mut Harness<u8>| {
//!     h.frame(|ui| {
//!         Button::new("Add")
//!             .show(ui, 1, Rect::new(10.0, 10.0, 80.0, 30.0))
//!             .expect("draw")
//!             .clicked
//!     })
//! };
//! draw(&mut h);
//! let add = h.find(Role::Button, "Add").expect("drawn");
//! assert!(h.invoke(&add, Invoke::Click));
//! assert!(draw(&mut h));
//! ```

use aurea_foundation::opaque_debug;
use std::time::{Duration, Instant};

pub use super::state::DuplicateId;
use super::widget::scroll::wheel_line_pixels;
use super::{Theme, Ui, UiState, WidgetId};
use crate::Size;
use crate::clock;
use crate::dispatch;
use crate::render::{CpuRasterizer, Renderer, SurfaceInfo};
use crate::ui::accessibility::{AccessibilityTree, AccessibleNode, Action, ActionData, Role};
use crate::ui::clipboard;
use crate::window::{
    KeyCode, Modifiers, MouseButton, MouseButtons, PointerKind, ScrollEvent, ScrollPhase,
    ScrollSource, WindowEvent,
};

/// A pointer move to `(x, y)` with `buttons` held.
pub(crate) fn mouse_move(x: impl Into<f64>, y: impl Into<f64>, buttons: u32) -> WindowEvent {
    WindowEvent::MouseMove {
        x: x.into(),
        y: y.into(),
        buttons: MouseButtons::from_bits(buttons),
        modifiers: Modifiers::default(),
        pointer: PointerKind::Mouse,
        time: Default::default(),
    }
}

/// The left button going down or up at `(x, y)`.
pub(crate) fn left_button(x: impl Into<f64>, y: impl Into<f64>, pressed: bool) -> WindowEvent {
    left_button_clicks(x, y, pressed, 1)
}

/// Like [`left_button`], as click `clicks` in a row.
pub(crate) fn left_button_clicks(
    x: impl Into<f64>,
    y: impl Into<f64>,
    pressed: bool,
    clicks: u8,
) -> WindowEvent {
    WindowEvent::MouseButton {
        button: MouseButton::Left,
        pressed,
        modifiers: Modifiers::default(),
        x: x.into(),
        y: y.into(),
        click_count: clicks,
        pointer: PointerKind::Mouse,
        time: Default::default(),
    }
}

/// A key going down with `modifiers`.
pub(crate) fn key_down(key: KeyCode, modifiers: Modifiers) -> WindowEvent {
    WindowEvent::KeyInput {
        key,
        pressed: true,
        modifiers,
    }
}

/// What to ask of a control with [`Harness::invoke`], as an assistive technology would.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Invoke {
    /// Press it.
    Click,
    /// Give it the keyboard.
    Focus,
    /// Step a number up.
    Increment,
    /// Step a number down.
    Decrement,
    /// Replace a field's text.
    SetValue(String),
    /// Set a number, such as a slider's.
    SetNumber(f64),
}

/// The thread's time and clipboard, held for as long as a harness lives.
struct Held {
    _clock: clock::Hold,
    _clipboard: clipboard::Hold,
}

/// A canvas, UI state and theme that frames are drawn into and input is fed to.
pub struct Harness<Id: WidgetId = u8> {
    pub(crate) raster: CpuRasterizer,
    pub(crate) state: UiState<Id>,
    pub(crate) theme: Theme,
    _held: Held,
}

impl<Id: WidgetId> Harness<Id> {
    /// A canvas of `size` at scale 1 with the dark theme. The clock stands still at the
    /// moment of the call, and the clipboard starts empty.
    pub fn new(size: impl Into<Size<u32>>) -> Self {
        let held = Held {
            _clock: clock::Hold::new(),
            _clipboard: clipboard::Hold::new(),
        };
        let mut state = UiState::new();
        state.set_accessibility_snapshots(true);
        Self {
            raster: CpuRasterizer::with_size(size),
            state,
            theme: Theme::dark(),
            _held: held,
        }
    }

    /// Like [`Self::new`], on a display of `scale` pixels per logical one. Sizes stay logical;
    /// [`Self::pixel`] counts device pixels.
    pub fn with_scale(size: impl Into<Size<u32>>, scale: f32) -> Self {
        let size = size.into();
        let mut harness = Self::new(size);
        harness
            .raster
            .configure(SurfaceInfo::with_size(size, scale))
            .expect("size");
        harness
    }

    /// Values land at once instead of easing.
    #[must_use]
    pub fn still(mut self) -> Self {
        self.state.set_reduced_motion(true);
        self
    }

    /// The state the frames draw with.
    pub fn state_mut(&mut self) -> &mut UiState<Id> {
        &mut self.state
    }

    /// The theme the frames draw with.
    pub fn theme_mut(&mut self) -> &mut Theme {
        &mut self.theme
    }

    /// Draws one frame with `draw`, the input sent since the last one taking effect.
    pub fn frame<R>(&mut self, draw: impl FnOnce(&mut Ui<'_, Id>) -> R) -> R {
        let mut ctx = self.raster.begin_frame().expect("frame");
        let out = draw(&mut self.state.frame(&mut *ctx, &self.theme));
        drop(ctx);
        self.raster.end_frame().expect("end");
        out
    }

    /// Runs the UI thread's calls and tasks that are ready, as an app's loop does before each frame,
    /// so an [`AsyncImage`](crate::ui::AsyncImage) can finish loading. The calls of
    /// [`on_ui_thread`](crate::task::on_ui_thread) may be those of a test on another thread.
    pub fn run_tasks(&mut self) {
        dispatch::drain();
    }

    /// The time the UI reads: it moves only with [`Self::advance`]. Hand it to
    /// [`Keymap::expire`](crate::input::keymap::Keymap::expire) and the like.
    pub fn now(&self) -> Instant {
        clock::now()
    }

    /// Moves the clock on by `by`. Eased values step at most a tenth of a second a frame, so draw
    /// several frames after a long advance, or use [`Self::still`].
    pub fn advance(&mut self, by: Duration) {
        clock::advance(by);
    }

    /// Hands `event` to the state; whether it changed anything.
    pub fn send(&mut self, event: WindowEvent) -> bool {
        self.state.handle(&event)
    }

    /// Moves the pointer to `(x, y)`, no button held.
    pub fn at(&mut self, x: impl Into<f64>, y: impl Into<f64>) {
        self.send(mouse_move(x, y, 0));
    }

    /// Moves the pointer to `(x, y)` with the left button held.
    pub fn drag_to(&mut self, x: impl Into<f64>, y: impl Into<f64>) {
        self.send(mouse_move(x, y, 1));
    }

    /// The left button going down or up at `(x, y)`.
    pub fn button(&mut self, x: impl Into<f64>, y: impl Into<f64>, pressed: bool) {
        self.send(left_button(x, y, pressed));
    }

    /// The left button going down at `(x, y)`.
    pub fn press(&mut self, x: impl Into<f64>, y: impl Into<f64>) {
        self.button(x, y, true);
    }

    /// The left button coming up at `(x, y)`.
    pub fn release(&mut self, x: impl Into<f64>, y: impl Into<f64>) {
        self.button(x, y, false);
    }

    /// A press and release at `(x, y)`, the pointer arriving first.
    pub fn click(&mut self, x: impl Into<f64> + Copy, y: impl Into<f64> + Copy) {
        self.at(x, y);
        self.press(x, y);
        self.release(x, y);
    }

    /// Two clicks at `(x, y)` in a row, the second counted as a double.
    pub fn double_click(&mut self, x: impl Into<f64> + Copy, y: impl Into<f64> + Copy) {
        self.click(x, y);
        self.send(left_button_clicks(x, y, true, 2));
        self.send(left_button_clicks(x, y, false, 2));
    }

    /// The pointer at `(x, y)` and the wheel turned by `(dx, dy)` notches.
    pub fn wheel(
        &mut self,
        x: impl Into<f64> + Copy,
        y: impl Into<f64> + Copy,
        dx: impl Into<f64>,
        dy: impl Into<f64>,
    ) {
        self.at(x, y);
        let line = f64::from(wheel_line_pixels());
        self.send(WindowEvent::Scroll(
            ScrollEvent::wheel(dx.into(), dy.into(), line, Modifiers::default())
                .at(x.into(), y.into()),
        ));
    }

    /// The pointer at `(x, y)` and a trackpad moving `(dx, dy)` pixels in `phase`.
    pub fn trackpad(
        &mut self,
        x: impl Into<f64> + Copy,
        y: impl Into<f64> + Copy,
        dx: impl Into<f64>,
        dy: impl Into<f64>,
        phase: ScrollPhase,
    ) {
        self.at(x, y);
        self.send(WindowEvent::Scroll(
            ScrollEvent::new(dx.into(), dy.into(), ScrollSource::Trackpad, phase)
                .inverted(true)
                .at(x.into(), y.into()),
        ));
    }

    /// `key` going down, no modifiers.
    pub fn key(&mut self, key: KeyCode) {
        self.key_with(key, Modifiers::default());
    }

    /// `key` going down with `modifiers` held.
    pub fn key_with(&mut self, key: KeyCode, modifiers: Modifiers) {
        self.send(key_down(key, modifiers));
    }

    /// Escape going down.
    pub fn escape(&mut self) {
        self.key(KeyCode::Escape);
    }

    /// `text` typed.
    pub fn type_text(&mut self, text: &str) {
        self.send(WindowEvent::TextInput {
            text: text.to_string(),
        });
    }

    /// The text on the harness's clipboard, if any.
    pub fn clipboard(&self) -> Option<String> {
        clipboard::text()
    }

    /// Puts `text` on the harness's clipboard.
    pub fn set_clipboard(&mut self, text: &str) {
        clipboard::set_text(text);
    }

    /// Puts `text` on the clipboard and presses the platform's paste shortcut.
    pub fn paste(&mut self, text: &str) {
        self.set_clipboard(text);
        let command = if cfg!(any(target_os = "macos", target_os = "ios")) {
            Modifiers {
                meta: true,
                ..Modifiers::default()
            }
        } else {
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            }
        };
        self.key_with(KeyCode::V, command);
    }

    /// Ids two widgets took in one frame, one per id, over every frame so far. A test asserts it is
    /// empty. Release builds do not look, so it is always empty there.
    ///
    /// ```
    /// use aurea::render::Rect;
    /// use aurea::ui::Button;
    /// use aurea::ui::harness::Harness;
    ///
    /// let mut h = Harness::<u8>::new((200, 80));
    /// h.frame(|ui| {
    ///     Button::new("Ok").show(ui, 1, Rect::new(10.0, 10.0, 60.0, 30.0))?;
    ///     Button::new("Cancel").show(ui, 2, Rect::new(80.0, 10.0, 60.0, 30.0))
    /// })
    /// .expect("draw");
    /// assert!(h.duplicate_ids().is_empty());
    /// ```
    pub fn duplicate_ids(&self) -> &[DuplicateId<Id>] {
        self.state.duplicate_ids()
    }

    /// The id of the widget that has the keyboard.
    pub fn focused(&self) -> Option<Id> {
        self.state.focus.map(|key| key.id)
    }

    /// The accessibility tree the last frame built.
    pub fn tree(&self) -> AccessibilityTree {
        self.state.accessibility_snapshot()
    }

    /// The first control with `role` and exactly `name`, as the last frame left it.
    pub fn find(&self, role: Role, name: &str) -> Option<AccessibleNode> {
        self.tree().find(role, name).cloned()
    }

    /// Asks `node` to do `what`, the way a screen reader would; it lands at the next frame.
    /// Whether the ask was made: a node the tree no longer holds, or a control that does not offer
    /// the action, does nothing then.
    pub fn invoke(&mut self, node: &AccessibleNode, what: Invoke) -> bool {
        let (action, data) = match what {
            Invoke::Click => (Action::Click, None),
            Invoke::Focus => (Action::Focus, None),
            Invoke::Increment => (Action::Increment, None),
            Invoke::Decrement => (Action::Decrement, None),
            Invoke::SetValue(text) => (Action::SetValue, Some(ActionData::Value(text.into()))),
            Invoke::SetNumber(number) => (Action::SetValue, Some(ActionData::NumericValue(number))),
        };
        let offered = self
            .tree()
            .nodes()
            .any(|held| held.id() == node.id() && held.actions().contains(&action));
        offered && self.state.accessibility_request(node.id(), action, data)
    }

    /// The drawn pixel at `(x, y)` in device pixels, as the frame stores it: B, G, R, A. A canvas
    /// nothing has been drawn on reads as all zero.
    ///
    /// The canvas is not cleared between frames: ink stays until something is drawn over it.
    ///
    /// # Panics
    ///
    /// When something has been drawn and `(x, y)` is outside the canvas.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let Some(frame) = self.raster.frame_output() else {
            return [0; 4];
        };
        let at = (y as usize * frame.width as usize + x as usize) * 4;
        let bytes = frame.bytes();
        [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]
    }

    /// The whole frame as `0xAARRGGBB` words, with its width and height in device pixels. `None`
    /// until something has been drawn.
    pub fn pixels(&self) -> Option<(&[u32], u32, u32)> {
        let frame = self.raster.frame_output()?;
        Some((frame.words(), frame.width, frame.height))
    }
}

opaque_debug! {
    [Id: WidgetId] Harness<Id>, "Harness" {}
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "accessibility")]
    use std::mem::take;

    use crate::input::keymap::{Chord, Dispatch, Keymap};
    use crate::render::{Point, Rect};
    use crate::task;
    use crate::ui::{Button, MenuItem, TextField};

    #[test]
    fn a_task_finishes_once_tasks_run() {
        let mut h = Harness::<u8>::new((20, 20));
        let task = task::spawn(async { 42 });
        h.run_tasks();
        assert_eq!(task.try_take(), Some(42));
    }

    #[cfg(feature = "accessibility")]
    #[test]
    fn a_button_found_by_role_and_name_is_clicked_with_the_pointer() {
        let mut h = Harness::<u8>::new((200, 80));
        let at = Rect::new(10.0, 10.0, 80.0, 30.0);
        let draw = |h: &mut Harness<u8>| {
            h.frame(|ui| Button::new("Add").show(ui, 1, at).expect("draw").clicked)
        };
        assert!(!draw(&mut h));
        let add = h.find(Role::Button, "Add").expect("in the tree");
        assert!(h.find(Role::Button, "Remove").is_none());
        let centre = add.bounds().expect("placed").center();
        h.click(centre.x, centre.y);
        assert!(draw(&mut h), "the click lands on the next frame");
        assert!(!draw(&mut h), "and only once");
    }

    #[cfg(feature = "accessibility")]
    #[test]
    fn invoke_is_false_for_an_action_not_offered_and_a_node_gone() {
        let mut h = Harness::<u8>::new((200, 80));
        let draw = |h: &mut Harness<u8>, shown: bool| {
            h.frame(|ui| {
                if shown {
                    Button::new("Add")
                        .show(ui, 1, Rect::new(10.0, 10.0, 80.0, 30.0))
                        .expect("draw");
                }
            });
        };
        draw(&mut h, true);
        let add = h.find(Role::Button, "Add").expect("in the tree");
        assert!(!h.invoke(&add, Invoke::SetNumber(3.0)));
        assert!(h.invoke(&add, Invoke::Click));
        draw(&mut h, false);
        assert!(!h.invoke(&add, Invoke::Click));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn two_widgets_with_one_id_are_reported_once() {
        let mut h = Harness::<u8>::new((200, 80));
        for _ in 0..3 {
            h.frame(|ui| {
                for x in [10.0, 80.0] {
                    Button::new("Add")
                        .show(ui, 1, Rect::new(x, 10.0, 60.0, 30.0))
                        .expect("draw");
                }
            });
        }
        let found = h.duplicate_ids();
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].id, found[0].first.x, found[0].second.x),
            (1, 10.0, 80.0)
        );
    }

    #[test]
    fn a_menu_opens_and_a_row_is_picked_by_keyboard() {
        let mut h = Harness::<u8>::new((300, 200)).still();
        let draw = |h: &mut Harness<u8>, open: bool| {
            h.frame(|ui| {
                if open {
                    let items = ["Cut", "Copy", "Paste"].map(MenuItem::new);
                    ui.open_menu(7, Point::new(20.0, 20.0), items);
                }
                (ui.menu_picked(7), ui.is_menu_open(7))
            })
        };
        assert_eq!(draw(&mut h, true), (None, true));
        h.key(KeyCode::Down);
        h.key(KeyCode::Down);
        assert_eq!(draw(&mut h, false), (None, true), "moving picks nothing");
        h.key(KeyCode::Enter);
        assert_eq!(draw(&mut h, false), (Some(1), false), "the second row");
    }

    #[cfg(feature = "accessibility")]
    #[test]
    fn escape_closes_a_card_and_the_keyboard_goes_back_to_its_opener() {
        let mut h = Harness::<u8>::new((320, 240)).still();
        let draw = |h: &mut Harness<u8>| {
            h.frame(|ui| {
                if Button::new("Settings")
                    .show(ui, 1, Rect::new(10.0, 10.0, 100.0, 30.0))
                    .expect("draw")
                    .clicked
                {
                    ui.open_popup_card(9, Rect::new(60.0, 60.0, 180.0, 100.0));
                }
                ui.popup_card(9, |ui, rect| {
                    let apply = Rect::new(rect.x, rect.y, rect.width, 30.0);
                    Button::new("Apply").show(ui, 3, apply).map(drop)
                })
                .expect("card");
            });
        };
        draw(&mut h);
        let opener = h.find(Role::Button, "Settings").expect("drawn").bounds();
        let at = opener.expect("placed").center();
        h.click(at.x, at.y);
        draw(&mut h);
        draw(&mut h);
        assert!(h.find(Role::Button, "Apply").is_some(), "the card is up");
        assert_ne!(h.focused(), Some(1));
        h.escape();
        draw(&mut h);
        draw(&mut h);
        assert!(h.find(Role::Button, "Apply").is_none(), "the card is gone");
        assert_eq!(h.focused(), Some(1));
    }

    #[test]
    fn escape_closes_a_dialog_and_the_keyboard_goes_back_to_its_opener() {
        use crate::ui::{Dialog, DialogAnswer};
        let mut h = Harness::<u8>::new((320, 240)).still();
        let mut open = false;
        let mut draw = |h: &mut Harness<u8>| {
            h.frame(|ui| {
                if Button::new("Ask")
                    .show(ui, 1, Rect::new(10.0, 10.0, 100.0, 30.0))
                    .expect("draw")
                    .clicked
                {
                    open = true;
                }
                if open
                    && Dialog::new("Sure?")
                        .buttons(&["No", "Yes"])
                        .show(ui, |i| 10 + u8::try_from(i).unwrap_or(0))
                        .expect("dialog")
                        != DialogAnswer::Open
                {
                    open = false;
                }
            });
        };
        draw(&mut h);
        h.click(60, 25);
        draw(&mut h);
        draw(&mut h);
        assert_ne!(h.focused(), Some(1), "the dialog has the keyboard");
        h.escape();
        draw(&mut h);
        draw(&mut h);
        assert_eq!(h.focused(), Some(1));
    }

    #[cfg(feature = "accessibility")]
    #[test]
    fn a_check_box_reads_on_after_the_click_action() {
        use crate::ui::Checkbox;
        use crate::ui::accessibility::Toggled;
        let mut h = Harness::<u8>::new((200, 60));
        let mut on = false;
        let draw = |h: &mut Harness<u8>, on: &mut bool| {
            h.frame(|ui| {
                Checkbox::new(on)
                    .label("Dark mode")
                    .show(ui, 1, Rect::new(10.0, 10.0, 160.0, 30.0))
                    .expect("draw");
            });
        };
        draw(&mut h, &mut on);
        let toggled = |h: &Harness<u8>| {
            h.find(Role::CheckBox, "Dark mode")
                .and_then(|n| n.toggled())
        };
        assert_eq!(toggled(&h), Some(Toggled::False));
        let node = h.find(Role::CheckBox, "Dark mode").expect("drawn");
        assert!(h.invoke(&node, Invoke::Click));
        draw(&mut h, &mut on);
        assert!(on);
        assert_eq!(toggled(&h), Some(Toggled::True));
        h.invoke(&node, Invoke::Click);
        draw(&mut h, &mut on);
        assert_eq!(toggled(&h), Some(Toggled::False));
    }

    #[test]
    fn paste_puts_the_clipboard_text_into_the_focused_field() {
        let mut h = Harness::<u8>::new((200, 60));
        let mut text = String::new();
        let draw = |h: &mut Harness<u8>, text: &mut String| {
            h.frame(|ui| {
                TextField::new(text)
                    .show(ui, 1, Rect::new(10.0, 10.0, 160.0, 30.0))
                    .expect("draw");
            });
        };
        draw(&mut h, &mut text);
        h.click(40.0, 25.0);
        draw(&mut h, &mut text);
        assert_eq!(h.focused(), Some(1));
        h.paste("pasted");
        draw(&mut h, &mut text);
        assert_eq!(text, "pasted");
        assert_eq!(h.clipboard().as_deref(), Some("pasted"));
    }

    #[test]
    fn a_tooltip_shows_once_the_clock_passes_its_delay() {
        let mut h = Harness::<u8>::new((240, 120)).still();
        let draw = |h: &mut Harness<u8>| {
            h.frame(|ui| {
                let save = Button::new("Save")
                    .show(ui, 1, Rect::new(10.0, 10.0, 80.0, 30.0))
                    .expect("draw");
                ui.tooltip(&save, "Save the file");
            });
        };
        // the strip under the button, where the tip goes
        let strip = |h: &Harness<u8>| -> Vec<[u8; 4]> {
            (46..70)
                .flat_map(|y| (10..120).map(move |x| (x, y)))
                .map(|(x, y)| h.pixel(x, y))
                .collect()
        };
        draw(&mut h);
        h.at(20, 20);
        draw(&mut h);
        let bare = strip(&h);
        h.advance(Duration::from_millis(200));
        draw(&mut h);
        assert_eq!(strip(&h), bare, "still within the delay");
        h.advance(Duration::from_millis(400));
        draw(&mut h);
        assert_ne!(strip(&h), bare, "the delay is up");
    }

    #[test]
    fn a_key_sequence_times_out_on_the_harness_clock() {
        let h = Harness::<u8>::new((10, 10));
        let ctrl = |key| Chord::key(key).ctrl();
        let mut map = Keymap::new();
        map.bind_sequence(&[ctrl(KeyCode::K), ctrl(KeyCode::C)], "comment");
        let key = |chord: Chord| key_down(chord.key, chord.modifiers);
        assert!(matches!(
            map.dispatch(&key(ctrl(KeyCode::K)), &[], false),
            Dispatch::Pending
        ));
        let mut h = h;
        h.advance(Duration::from_secs(30));
        assert!(
            !matches!(
                map.dispatch(&key(ctrl(KeyCode::C)), &[], false),
                Dispatch::Action(_)
            ),
            "too late to finish it"
        );
    }

    #[cfg(all(feature = "clipboard", feature = "test-harness"))]
    #[test]
    fn every_clipboard_call_stays_in_the_harness() {
        use crate::window::clipboard as calls;
        const APP: &str = "application/x-test";
        let mut h = Harness::<u8>::new((10, 10));
        h.set_clipboard("held");
        let text = || calls::data("text/plain", 100).expect("data");
        assert_eq!(text().as_deref(), Some(&b"held"[..]));
        assert_eq!(calls::formats(100).expect("formats"), ["text/plain"]);
        calls::set_data(&[calls::ClipboardData::new(APP, b"own")]).expect("set_data");
        assert_eq!((text(), h.clipboard()), (None, None));
        assert_eq!(calls::formats(100).expect("formats"), [APP]);
        calls::clear().expect("clear");
        assert_eq!(calls::data(APP, 100).expect("data"), None);
    }

    #[cfg(feature = "accessibility")]
    #[test]
    fn a_screen_reader_finds_the_suggestions_of_a_field_in_a_card() {
        let mut h = Harness::<u8>::new((320, 240)).still();
        let mut text = String::new();
        let mut open = true;
        for _ in 0..4 {
            h.frame(|ui| {
                if take(&mut open) {
                    ui.open_popup_card(9, Rect::new(10.0, 10.0, 260.0, 60.0));
                }
                ui.popup_card(9, |ui, rect| {
                    let at = Rect::new(rect.x, rect.y, rect.width, 30.0);
                    let field = TextField::new(&mut text).suggestions(&["Seoul", "Busan"]);
                    field.show(ui, 1, at).map(|_| ())
                })
                .expect("card");
            });
        }
        assert!(h.find(Role::MenuItem, "Busan").is_some());
    }

    #[test]
    fn harnesses_keep_the_clock_and_clipboard_apart_from_the_next_one() {
        let mut first = Harness::<u8>::new((10, 10));
        first.set_clipboard("kept");
        let start = first.now();
        first.advance(Duration::from_secs(5));
        assert_eq!(first.now(), start + Duration::from_secs(5));
        drop(first);
        let second = Harness::<u8>::new((10, 10));
        assert_eq!(second.clipboard(), None);
    }
}
