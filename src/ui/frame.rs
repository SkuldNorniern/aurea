//! One frame of canvas widgets: [`Ui`] draws them and answers what the input did to each.

use crate::ui::clip::Clip;
use crate::ui::paint::Label;
use crate::ui::text_edit::TextEdit;
use aurea_unicode::grapheme;
use std::borrow::Cow;
use std::fmt::{self, Write};
use std::mem;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::scroll_input::ScrollInput;
use super::state::{
    Channel, DRAG_SLOP, Fonts, Interaction, Key, Press, Sense, Typed, UiState, WidgetId,
    caret_flip_in, caret_on,
};
use super::theme::Theme;
use super::tokens::Tokens;
use super::widget::scroll::wheel_line_pixels;
use super::widget::tooltip::{Tooltip, TooltipOptions};
use crate::AureaResult;
use crate::clock;
use crate::render::{
    Color, DrawingContext, Font, LayoutOptions, Paint, PaintStyle, Path, Point, Rect, TextMetrics,
    layout_text,
};
use crate::screen::{Screen, screen};
use crate::window::{CursorIcon, KeyCode, Modifiers, PointerKind};

/// What [`Ui::reach`] adds around a rect for a finger.
const FINGER_REACH: f32 = 10.0;
/// What [`Ui::reach`] adds around a rect for a pen.
const PEN_REACH: f32 = 4.0;

/// Where something sits in the room it is given: text in its box, a layout item in its line or
/// cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Align {
    /// At the start.
    #[default]
    Start,
    /// In the middle.
    Center,
    /// At the end.
    End,
    /// Fills the room, for a layout item with no size of its own on that axis. Text takes it as
    /// `Start`.
    Stretch,
}

impl Align {
    /// Offset and size of an item of `size` in `room`. Without a size only `Stretch` has any.
    pub(crate) fn place(self, room: f32, size: Option<f32>) -> (f32, f32) {
        let size = match (self, size) {
            (Self::Stretch, None) => room,
            (_, size) => size.unwrap_or(0.0),
        };
        let offset = match self {
            Self::Start | Self::Stretch => 0.0,
            Self::End => room - size,
            Self::Center => (room - size) * 0.5,
        };
        (offset, size)
    }
}

/// What the input did to a widget this frame.
///
/// ```rust,no_run
/// # use aurea::ui::{Button, Ui};
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let save = Button::new("Save").show(ui, 1, aurea::Rect::new(20.0, 20.0, 96.0, 30.0))?;
/// if save.clicked {
///     println!("saving");
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Response {
    /// Where the widget was drawn.
    pub rect: Rect,
    /// The pointer is over it.
    pub hovered: bool,
    /// It is being pressed or dragged.
    pub held: bool,
    /// It was clicked, or activated from the keyboard.
    pub clicked: bool,
    /// It was clicked twice in quick succession, with no drag between.
    pub double_clicked: bool,
    /// The secondary button went down on it: open its context menu.
    pub secondary_clicked: bool,
    /// Its value changed this frame.
    pub changed: bool,
    /// It has the keyboard.
    pub focused: bool,
    /// Enter was pressed in a text field.
    pub submitted: bool,
    /// Escape was pressed in a text field, which let go of the keyboard.
    pub cancelled: bool,
    /// A text editor acquired focus this frame.
    pub editing_started: bool,
    /// A text editor released focus this frame, including Escape or disabling.
    pub focus_lost: bool,
    /// Explicit submission, or dirty text committed by opt-in commit-on-blur.
    pub committed: bool,
    /// A list's pick was opened: double-clicked, or Enter pressed on it.
    pub activated: bool,
    /// A list row was pressed: its index, even when it was already the pick.
    pub row_clicked: Option<usize>,
    /// A text field's suggestion was picked, by Enter or a click: its index.
    pub suggestion_picked: Option<usize>,
    /// Characters a text field's `max_chars` turned away this frame.
    pub refused: usize,
}

impl Response {
    /// The response for `input` on `rect`, nothing changed yet.
    pub fn new(rect: Rect, input: Interaction) -> Self {
        Self {
            rect,
            hovered: input.hovered,
            held: input.held,
            clicked: input.clicked,
            double_clicked: input.double_clicked,
            secondary_clicked: input.secondary_clicked,
            activated: false,
            changed: false,
            focused: input.focused,
            submitted: false,
            cancelled: false,
            editing_started: false,
            focus_lost: false,
            committed: false,
            row_clicked: None,
            suggestion_picked: None,
            refused: 0,
        }
    }
}

/// How far along hover, press and focus are for a widget, each `0..=1`, eased by the theme's
/// motion.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Eased {
    /// Hover amount.
    pub hover: f32,
    /// Press amount.
    pub press: f32,
    /// The focus ring: only for focus that came from the keyboard.
    pub focus: f32,
    /// `1` enabled, faded towards the theme's disabled look when not.
    pub enabled: f32,
}

impl Eased {
    /// The amounts, for drawing a widget in a state of the app's choosing.
    pub const fn new(hover: f32, press: f32, focus: f32, enabled: f32) -> Self {
        Self {
            hover,
            press,
            focus,
            enabled,
        }
    }
}

/// One thing typed for the widget that has the keyboard; see [`Ui::typed`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TypedInput<'a> {
    /// A key pressed, with the modifiers held.
    Key(KeyCode, Modifiers),
    /// Text to insert in place of the selection; empty text deletes it.
    Text(&'a str),
    /// Text an input method is still composing, and the cursor in it.
    Preedit(&'a str, Option<usize>),
    /// The input method asks to select this text, counted in characters from the end of the
    /// selection; the text or composition after it takes its place. [`TextEdit::select_near`]
    /// does it.
    Select(i32, i32),
}

/// A press that landed on a widget this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct PressAt {
    /// Where the press landed.
    pub at: Point,
    /// 1 for a click, 2 for a double click, and so on.
    pub clicks: u8,
    /// Whether shift was held; also in `modifiers`.
    pub shift: bool,
    /// The modifier keys held: alt for another caret, ctrl or command to follow a link.
    pub modifiers: Modifiers,
}

/// What a press turned into, from [`Ui::press_drag`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum PressDrag {
    /// Let go without moving past the threshold.
    Tap,
    /// Moved past the threshold and still held; how far the pointer is from where the press landed.
    Drag(Point),
}

/// One frame's drawing with widgets.
pub struct Ui<'a, Id: WidgetId = u32> {
    /// The canvas, for drawing anything the widgets do not.
    pub ctx: &'a mut dyn DrawingContext,
    /// Colours, sizes and fonts.
    pub theme: &'a Theme,
    pub(crate) state: &'a mut UiState<Id>,
}

impl<Id: WidgetId> UiState<Id> {
    /// Starts a frame on `ctx`, styled by `theme`.
    ///
    /// ```rust,no_run
    /// # use aurea::render::{Canvas, RendererBackend};
    /// # use aurea::ui::{Button, Theme, UiState};
    /// # use std::{cell::RefCell, rc::Rc};
    /// # fn main() -> aurea::AureaResult<()> {
    /// # let canvas = Canvas::new((400, 300), RendererBackend::Cpu)?;
    /// #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    /// enum Id { Save }
    ///
    /// let ui = Rc::new(RefCell::new(UiState::<Id>::new()));
    /// let theme = Theme::dark();
    /// canvas.set_draw_callback(move |ctx| {
    ///     let mut state = ui.borrow_mut();
    ///     let mut ui = state.frame(ctx, &theme);
    ///     let at = aurea::Rect::new(20.0, 20.0, 96.0, 30.0);
    ///     if Button::new("Save").primary().show(&mut ui, Id::Save, at)?.clicked {
    ///         // save
    ///     }
    ///     Ok(())
    /// })?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn frame<'a>(
        &'a mut self,
        ctx: &'a mut dyn DrawingContext,
        theme: &'a Theme,
    ) -> Ui<'a, Id> {
        self.begin(theme);
        Ui {
            ctx,
            theme,
            state: self,
        }
    }
}

/// What a frame asks of its host when it is done. A draw closure may end with this, or with
/// `Ok(())` for neither.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FrameAsk {
    /// Something moves: draw again right away.
    pub animate: bool,
    /// Work runs elsewhere with no way to wake the UI: look again soon.
    pub busy: bool,
}

impl From<()> for FrameAsk {
    fn from((): ()) -> Self {
        Self::default()
    }
}

/// How often a frame that said it is busy looks again.
const BUSY_WAKE: Duration = Duration::from_millis(100);

impl<Id: WidgetId> Drop for Ui<'_, Id> {
    fn drop(&mut self) {
        if let Err(e) = super::widget::beside::draw(self) {
            log::warn!("beside: {e}");
        }
        if let Err(e) = super::widget::popup::draw(self) {
            log::warn!("popup: {e}");
        }
        if let Err(e) = super::widget::tooltip::draw(self) {
            log::warn!("tooltip: {e}");
        }
        if let Err(e) = super::drag::draw(self) {
            log::warn!("drag: {e}");
        }
        self.state.end();
    }
}

impl<'a, Id: WidgetId> Ui<'a, Id> {
    /// Puts part `part` of widget `id` on this frame's hit list at `rect`, and says how the input
    /// meets it. Where rects overlap, the one registered last gets the pointer. Asking again for
    /// the same part is fine at the same rect. At another rect in one frame it counts as two
    /// widgets with one id: debug builds log it, see `Harness::duplicate_ids`.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{Sense, Ui};
    /// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
    /// let rect = aurea::Rect::new(20.0, 20.0, 80.0, 40.0);
    /// let input = ui.interact(1, 0, rect, Sense::Click, true);
    /// if input.clicked {
    ///     println!("clicked");
    /// }
    /// let color = ui.theme.palette.raised;
    /// ui.fill(rect, color)
    /// # }
    /// ```
    pub fn interact(
        &mut self,
        id: Id,
        part: u16,
        rect: Rect,
        sense: Sense,
        enabled: bool,
    ) -> Interaction {
        self.state
            .interact(Key::new(id, part), rect, sense, enabled)
    }

    /// Like [`Ui::interact`], but never a Tab stop nor focused by a press, and a press leaves the
    /// keyboard focus where it is, for a control the pointer alone works, such as a splitter in a
    /// tool layout.
    pub fn interact_without_focus(
        &mut self,
        id: Id,
        part: u16,
        rect: Rect,
        sense: Sense,
        enabled: bool,
    ) -> Interaction {
        self.state
            .interact_with_focus(Key::new(id, part), rect, sense, enabled, false, true)
    }

    /// Sets where the widgets drawn from here on come in the Tab order: a lower place first, and in
    /// drawing order within a place. Every frame starts at 0. For a panel drawn before what Tab
    /// should visit first. A dialog or a card keeps its own order.
    ///
    /// ```rust,no_run
    /// # use aurea::Rect;
    /// # use aurea::ui::{Button, Ui};
    /// # fn f(ui: &mut Ui<'_, u8>, side: Rect, page: Rect) -> aurea::AureaResult<()> {
    /// ui.set_tab_order(1);
    /// Button::new("Settings").show(ui, 1, side)?;
    /// ui.set_tab_order(0);
    /// Button::new("Save").show(ui, 2, page)?; // Tab comes here first
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_tab_order(&mut self, place: i32) {
        self.state.tab_places.now = place;
    }

    /// Asks for a frame on every pointer move over part `part` of widget `id`, for a readout or a
    /// crosshair that follows the pointer. Call it in the frame that draws the part, before or
    /// after [`Ui::interact`]; it does nothing if the part is not drawn that frame. Other hits ask
    /// for a frame only when the pointer enters or leaves them.
    pub fn track_pointer(&mut self, id: Id, part: u16) {
        self.state.track_pointer(Key::new(id, part));
    }

    /// Whether the pointer rests on `rect` and nothing drawn over it takes the pointer, for an
    /// app's own tooltip or highlight. Widgets under `rect` keep the pointer and their clicks.
    /// Only hits registered after this call over `rect` hide it. The answer is last frame's, as
    /// hover is, and the pointer entering or leaving `rect` asks for a frame.
    pub fn hover_test(&mut self, id: Id, part: u16, rect: Rect) -> bool {
        self.state.hover_test(Key::new(id, part), rect)
    }

    /// Hover, press and focus for `input` on that part, eased.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{Sense, Ui};
    /// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
    /// let rect = aurea::Rect::new(20.0, 20.0, 80.0, 40.0);
    /// let input = ui.interact(1, 0, rect, Sense::Click, true);
    /// let state = ui.eased(1, 0, input);
    /// let (raised, hover) = (ui.theme.palette.raised, ui.theme.palette.hover);
    /// ui.fill(rect, raised.mix(hover, state.hover))
    /// # }
    /// ```
    pub fn eased(&mut self, id: Id, part: u16, input: Interaction) -> Eased {
        let key = Key::new(id, part);
        let m = self.theme.motion;
        let hover = self.ease(key, Channel::Hover, flag(input.hovered), m.hover);
        let target = flag(input.held);
        let press = self
            .state
            .tweens
            .towards((key, Channel::Press), target, m.press, m.release);
        let focus = self.ease(key, Channel::Focus, flag(input.focus_visible), m.focus);
        let enabled = if input.enabled {
            1.0
        } else {
            self.theme.disabled_alpha
        };
        Eased {
            hover,
            press,
            focus,
            enabled,
        }
    }

    /// `channel` of that part moved towards `target` at `rate` per second.
    pub fn animate(&mut self, id: Id, part: u16, channel: Channel, target: f32, rate: f32) -> f32 {
        self.ease(Key::new(id, part), channel, target, rate)
    }

    /// Like [`Ui::animate`], but a tween read for the first time, or again after it was forgotten
    /// for not being read in a frame, starts at `start` and eases towards `target` from there.
    pub fn animate_from(
        &mut self,
        id: Id,
        part: u16,
        channel: Channel,
        start: f32,
        target: f32,
        rate: f32,
    ) -> f32 {
        self.state
            .tweens
            .from_to((Key::new(id, part), channel), start, target, rate)
    }

    /// Puts `channel` of that part at `value` now, for something the user drags, which should
    /// follow the pointer exactly.
    pub fn set_animated(&mut self, id: Id, part: u16, channel: Channel, value: f32) {
        self.state.tweens.set((Key::new(id, part), channel), value);
    }

    /// Where `channel` of that part is now, if it is animating; reading it does not keep it.
    pub fn animated(&self, id: Id, part: u16, channel: Channel) -> Option<f32> {
        self.state.tweens.get((Key::new(id, part), channel))
    }

    pub(crate) fn ease(&mut self, key: Key<Id>, channel: Channel, target: f32, rate: f32) -> f32 {
        self.state.tweens.to((key, channel), target, rate)
    }

    /// How many times that part was activated this frame: a pointer let go on it, Enter or
    /// Space, or an assistive action, each counted. `Response::clicked` is whether it is above
    /// zero, so an increment button reads two quick clicks here.
    pub fn click_count(&self, id: Id, part: u16) -> usize {
        let key = Key::new(id, part);
        self.state.clicked.iter().filter(|k| **k == key).count()
    }

    /// The activations of that part this frame that did not come from a pointer let go.
    pub(crate) fn keyed_clicks(&self, id: Id, part: u16) -> usize {
        let key = Key::new(id, part);
        let pointer = self
            .state
            .pointer_clicked
            .iter()
            .filter(|k| **k == key)
            .count();
        self.click_count(id, part).saturating_sub(pointer)
    }

    /// Where the press holding that part landed, while a pointer holds it.
    pub fn held_at(&self, id: Id, part: u16) -> Option<Point> {
        let key = Key::new(id, part);
        if self.state.active != Some(key) {
            return None;
        }
        self.state
            .drag_from
            .filter(|(from, ..)| *from == key)
            .map(|(_, at, _)| at)
    }

    /// Where a press that began on that part ended this frame, wherever it was let go. A widget
    /// that drags uses it for a release that came with the last move, before it drew again.
    pub(crate) fn let_go_at(&self, id: Id, part: u16) -> Option<Point> {
        let key = Key::new(id, part);
        self.state
            .let_go
            .filter(|(owner, _)| *owner == key)
            .map(|(_, at)| at)
    }

    /// The press that landed on that part this frame, if one did.
    pub fn press(&self, id: Id, part: u16) -> Option<PressAt> {
        let key = Key::new(id, part);
        self.state
            .press
            .filter(|press: &Press<Id>| press.key == key)
            .map(|press| PressAt {
                at: press.at,
                clicks: press.clicks,
                shift: press.modifiers.shift,
                modifiers: press.modifiers,
            })
    }

    /// Press position of `id` and `part`, if inside `rect`.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{Sense, Ui};
    /// # fn f(ui: &mut Ui<'_, u8>) {
    /// let rect = aurea::Rect::new(20.0, 20.0, 80.0, 40.0);
    /// let _ = ui.interact(1, 0, rect, Sense::Click, true);
    /// if let Some(at) = ui.pressed_in(1, 0, rect) {
    ///     println!("pressed at {}, {}", at.x, at.y);
    /// }
    /// # }
    /// ```
    pub fn pressed_in(&self, id: Id, part: u16, rect: Rect) -> Option<Point> {
        self.press(id, part)
            .map(|press| press.at)
            .filter(|at| rect.contains(*at))
    }

    /// Whether the press on that part has gone more than `distance` from where it landed, so a tap
    /// and a drag from the same press can be told apart. Stays true until it lifts, wherever the
    /// pointer goes back to.
    pub fn dragged_past(&mut self, id: Id, part: u16, input: Interaction, distance: f32) -> bool {
        let pointer = self.pointer();
        let Some((key, from, past)) = &mut self.state.drag_from else {
            return false;
        };
        if !input.held || *key != Key::new(id, part) {
            return false;
        }
        *past = *past || pointer.is_some_and(|at| (at.x - from.x).hypot(at.y - from.y) > distance);
        *past
    }

    /// What the press on that part became: `None` while it is held and still undecided, or after
    /// a drag lets go; `Drag` with the move from the press point once past `slop` (4 px when
    /// `None`); `Tap` the frame it lifts without having got that far. Same for mouse, pen and
    /// touch. Call it every frame with the part's `input`.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{PressDrag, Sense, Ui};
    /// # fn f(ui: &mut Ui<'_, u8>) {
    /// let rect = aurea::Rect::new(0.0, 0.0, 200.0, 24.0);
    /// let input = ui.interact(1, 0, rect, Sense::Click, true);
    /// match ui.press_drag(1, 0, input, None) {
    ///     Some(PressDrag::Drag(by)) => println!("scrub {}", by.x),
    ///     Some(PressDrag::Tap) => println!("tapped"),
    ///     _ => {}
    /// }
    /// # }
    /// ```
    pub fn press_drag(
        &mut self,
        id: Id,
        part: u16,
        input: Interaction,
        slop: Option<f32>,
    ) -> Option<PressDrag> {
        let slop = slop.unwrap_or(DRAG_SLOP);
        let (key, from, past) = self.state.drag_from?;
        if key != Key::new(id, part) {
            return None;
        }
        if input.held {
            let at = self.pointer()?;
            return self
                .dragged_past(id, part, input, slop)
                .then(|| PressDrag::Drag(Point::new(at.x - from.x, at.y - from.y)));
        }
        let lifted = self.state.released_at?;
        let far = past || (lifted.x - from.x).hypot(lifted.y - from.y) > slop;
        (input.clicked && !far).then_some(PressDrag::Tap)
    }

    /// Marks `rect` as covered this frame, and [`UiState::shielded`] is true for a press there. Use it
    /// to not start a canvas stroke under an edge slider. Widgets are unaffected.
    pub fn shield(&mut self, rect: Rect) {
        self.state.shields.push(rect);
    }

    /// Draws `args` as [`Self::text`] does, formatted into a buffer kept between frames, so a
    /// number's readout needs no `String` of its own.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{Align, Ui};
    /// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
    /// let font = ui.theme.font(11.0);
    /// let dim = ui.theme.palette.dim;
    /// let level = 42.5_f32;
    /// let at = aurea::Rect::new(0.0, 0.0, 80.0, 20.0);
    /// ui.text_fmt(format_args!("{level:.1}%"), at, &font, dim, Align::End)
    /// # }
    /// ```
    pub fn text_fmt(
        &mut self,
        args: fmt::Arguments<'_>,
        rect: Rect,
        font: &Font,
        color: Color,
        align: Align,
    ) -> AureaResult<()> {
        let mut text = mem::take(&mut self.state.formatted);
        text.clear();
        let written = text.write_fmt(args);
        let drawn = if written.is_ok() {
            self.text(&text, rect, font, color, align)
        } else {
            Ok(())
        };
        self.state.formatted = text;
        drawn
    }

    /// Draws a [`Label`] of `args`, formatted into the same buffer as [`Self::text_fmt`]. `style`
    /// builds the label from the text. `Label::fmt(format_args!(..), color).small().paint(ui,
    /// rect)` does the same without a closure.
    pub fn label_fmt(
        &mut self,
        args: fmt::Arguments<'_>,
        rect: Rect,
        style: impl for<'t> FnOnce(&'t str) -> Label<'t>,
    ) -> AureaResult<()> {
        let mut text = mem::take(&mut self.state.formatted);
        text.clear();
        let written = text.write_fmt(args);
        let drawn = if written.is_ok() {
            style(&text).paint(self, rect)
        } else {
            Ok(())
        };
        self.state.formatted = text;
        drawn
    }

    /// `rect` grown by the reach the last pointer needs beyond a mouse, for the rect handed to
    /// [`Self::interact`] of a small handle: most for a finger, a little for a pen.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{Sense, Ui};
    /// # fn f(ui: &mut Ui<'_, u8>) {
    /// let handle = aurea::Rect::new(100.0, 20.0, 6.0, 40.0);
    /// let hit = ui.reach(handle);
    /// let _ = ui.interact(1, 0, hit, Sense::Adjust, true);
    /// # }
    /// ```
    pub fn reach(&self, rect: Rect) -> Rect {
        let by = match self.pointer_kind() {
            PointerKind::Touch => FINGER_REACH,
            PointerKind::Pen => PEN_REACH,
            PointerKind::Mouse if self.state.touch_scrolling => FINGER_REACH,
            _ => 0.0,
        };
        rect.inset(-by)
    }

    /// What was typed since the last frame for the widget that has the keyboard, in order: keys,
    /// text, and what an input method is still composing. A widget gets text and composing text
    /// when it senses [`Sense::Text`] or [`Sense::Typing`].
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{Sense, TypedInput, Ui};
    /// # fn f(ui: &mut Ui<'_, u8>) {
    /// let rect = aurea::Rect::new(20.0, 20.0, 200.0, 30.0);
    /// let _ = ui.interact(1, 0, rect, Sense::Text, true);
    /// let mut typed = String::new();
    /// for input in ui.typed() {
    ///     if let TypedInput::Text(text) = input {
    ///         typed.push_str(text);
    ///     }
    /// }
    /// # }
    /// ```
    pub fn typed(&self) -> impl Iterator<Item = TypedInput<'_>> + '_ {
        self.state
            .typed
            .iter()
            .zip(&self.state.typed_targets)
            .filter(|(_, target)| **target == self.state.focus)
            .map(|(typed, _)| match typed {
                Typed::Key(key, mods) => TypedInput::Key(*key, *mods),
                Typed::Text(text) => TypedInput::Text(text),
                Typed::Preedit(text, cursor) => TypedInput::Preedit(text, *cursor),
                Typed::Select(from, to) => TypedInput::Select(*from, *to),
            })
    }

    /// Where the caret of a widget being typed into is, so an input method's window opens next to
    /// it; aurea's own fields set it themselves. Pass it on with [`UiState::sync_window`].
    pub fn set_ime_area(&mut self, area: Rect) {
        self.state.ime_area = Some(area);
    }

    /// Gives the input method the `text` of a widget being typed into, without what is being
    /// composed, and the `selection` in it. It can then convert or correct text already typed, and
    /// asks for it with [`TypedInput::Select`]. Call it each frame next to
    /// [`set_ime_area`](Self::set_ime_area); aurea's own fields do it themselves. Only the part
    /// near the selection is kept, so `text` may be one paragraph or all of it. Never pass a
    /// password.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{TypedInput, Ui, text_edit::{Rules, TextEdit}};
    /// # fn f(ui: &mut Ui<'_, u8>, edit: &mut TextEdit, text: &mut String, caret: aurea::Rect) {
    /// for input in ui.typed() {
    ///     match input {
    ///         TypedInput::Select(from, to) => edit.select_near(text, from, to),
    ///         TypedInput::Text(typed) => {
    ///             edit.insert(text, typed, Rules::default());
    ///         }
    ///         TypedInput::Preedit(composing, at) => edit.set_preedit(text, composing, at),
    ///         _ => {}
    ///     }
    /// }
    /// ui.set_ime_area(caret);
    /// ui.set_ime_text(text, edit.selection());
    /// # }
    /// ```
    pub fn set_ime_text(&mut self, text: &str, selection: Range<usize>) {
        self.state.ime_text.set(text, selection);
    }

    /// For an app's own editor (`Sense::Typing`) that typed its composition `composed` in as keyboard
    /// focus left it, with [`TextEdit::commit_composition`](crate::ui::text_edit::TextEdit::commit_composition):
    /// the window's input method drops its own copy, so the next widget does not get it too.
    /// aurea's own fields do this themselves.
    pub fn finish_composition(&mut self, composed: &str) {
        self.state.finish_composition(composed);
    }

    /// For an app's own editor that took Enter as "done": a dialog around it answers as for Enter in
    /// a field, with its last button. aurea's own fields do this themselves. Call it inside the
    /// dialog's body; anywhere else in the frame it is ignored.
    pub fn submit_text(&mut self) {
        self.state.text_submitted = true;
    }

    /// For an app's own editor that took Escape as "cancel": a dialog around it is dismissed, as for
    /// Escape in a field. aurea's own fields do this themselves. Call it inside the dialog's body;
    /// anywhere else in the frame it is ignored.
    pub fn cancel_text(&mut self) {
        self.state.text_cancelled = true;
    }

    /// The keys pressed since the last frame, in order, for the widget that has the keyboard.
    pub fn keys(&self) -> impl Iterator<Item = (KeyCode, Modifiers)> + '_ {
        self.typed().filter_map(|typed| match typed {
            TypedInput::Key(key, mods) => Some((key, mods)),
            _ => None,
        })
    }

    /// Whether Escape was pressed since the last frame and no text field or open menu or card
    /// took it. A focused button or nothing focused leaves it here, so an app's own modal can close
    /// on it. A focused text field keeps Escape for itself.
    pub fn is_escape_pressed(&self) -> bool {
        self.state.escaped
    }

    /// Old name of [`is_escape_pressed`](Self::is_escape_pressed).
    #[deprecated(since = "0.2.0", note = "use `is_escape_pressed`")]
    pub fn escaped(&self) -> bool {
        self.is_escape_pressed()
    }

    /// The editing state of text field `id`; see [`UiState::text_edit`].
    pub fn text_edit(&mut self, id: Id, part: u16) -> Option<&mut TextEdit> {
        self.state.text_edit(id, part)
    }

    /// Whether a scroll area is pulling its content this frame: a drag that began inside it has
    /// gone past its edge. Content that pulls too should skip its own pull while this is true, so
    /// the drag moves the area once.
    pub fn is_scroll_pulling(&self) -> bool {
        self.state.pulling
    }

    /// Old name of [`is_scroll_pulling`](Self::is_scroll_pulling).
    #[deprecated(since = "0.2.0", note = "use `is_scroll_pulling`")]
    pub fn scroll_pulling(&self) -> bool {
        self.is_scroll_pulling()
    }

    /// Notes that a widget's value changed, so the frame after shows it everywhere it is drawn.
    pub fn mark_changed(&mut self) {
        self.state.changed = true;
    }

    /// Takes the keyboard away from whatever has it.
    pub fn clear_focus(&mut self) {
        self.state.clear_focus();
    }

    /// The safe area, gesture zones, corners and cutouts around the UI; all zero on the desktop.
    pub fn screen(&self) -> Screen {
        screen()
    }

    /// Device pixels per logical pixel.
    pub fn scale(&self) -> f32 {
        self.ctx.scale_factor()
    }

    /// One device pixel in logical pixels, for a line that stays thin.
    pub fn hairline(&self) -> f32 {
        1.0 / self.scale().max(1.0)
    }

    /// Modifier keys held now, OR'd with the latched ones; see [`Self::set_sticky_modifiers`].
    pub fn modifiers(&self) -> Modifiers {
        self.state.merged_modifiers()
    }

    /// Latches `mods` as if held, for an on-screen modifier strip with no key to hold. They show in
    /// every [`Self::modifiers`] read until set back to none.
    pub fn set_sticky_modifiers(&mut self, mods: Modifiers) {
        self.state.set_sticky_modifiers(mods);
    }

    /// The latched modifiers set by [`Self::set_sticky_modifiers`].
    pub fn sticky_modifiers(&self) -> Modifiers {
        self.state.sticky_modifiers()
    }

    /// The pointer position over the canvas, if any.
    pub fn pointer(&self) -> Option<Point> {
        self.state.pointer()
    }

    /// The kind of the last pointer input: lets an app show a touch layout while fingers are on
    /// the screen, or let the pen draw while fingers pan.
    pub fn pointer_kind(&self) -> PointerKind {
        self.state.pointer_kind()
    }

    /// Sets the pointer to `icon` this frame, such as a splitter's arrows or a tool's crosshair. Call it
    /// after [`Self::interact`] for that part:
    /// a part registered later sets its own shape when the pointer is on it.
    pub fn set_cursor(&mut self, icon: CursorIcon) {
        self.state.cursor = icon;
    }

    /// Scroll since the last frame that nothing took, in logical pixels, x right and y up
    /// positive; a wheel click is a line of the user's setting. Zero once something took it.
    pub fn scroll_delta(&self) -> Point {
        self.state.scroll_delta()
    }

    /// [`Self::scroll_delta`], taken so nothing drawn after scrolls with it too: the innermost
    /// scrolling area under the pointer takes it first.
    pub fn take_scroll_delta(&mut self) -> Point {
        let delta = self.state.scroll_delta();
        self.state.scroll = ScrollInput::default();
        delta
    }

    /// [`Self::take_scroll_delta`], only with the pointer over `rect`, else zero.
    pub fn take_scroll_delta_in(&mut self, rect: Rect) -> Point {
        if self.pointer().is_some_and(|at| rect.contains(at)) {
            self.take_scroll_delta()
        } else {
            Point::new(0.0, 0.0)
        }
    }

    /// Consumes the `used` pixels of [`Self::scroll_delta`], leaving each axis's remainder for an
    /// enclosing scroll area. A part against the scroll's direction, or NaN, consumes nothing.
    pub fn consume_scroll_delta(&mut self, used: Point) {
        let have = self.state.scroll_delta();
        self.consume_scroll((share(used.x, have.x), share(used.y, have.y)));
    }

    /// [`Self::scroll_delta`] with a wheel click counting as `step` pixels on each axis: a
    /// scroller's own step for wheels, the trackpad's pixels as they are.
    pub fn scroll_delta_stepped(&self, step: Point) -> Point {
        let (x, y) = self.state.scroll.pixels((step.x, step.y));
        Point::new(x, y)
    }

    /// Old form of [`scroll_delta`](Self::scroll_delta).
    #[deprecated(since = "0.2.0", note = "use `scroll_delta`")]
    pub fn wheel(&self) -> (f32, f32) {
        pair(self.scroll_delta())
    }

    /// Old form of [`take_scroll_delta`](Self::take_scroll_delta).
    #[deprecated(since = "0.2.0", note = "use `take_scroll_delta`")]
    pub fn take_wheel(&mut self) -> (f32, f32) {
        pair(self.take_scroll_delta())
    }

    /// Old form of [`take_scroll_delta_in`](Self::take_scroll_delta_in).
    #[deprecated(since = "0.2.0", note = "use `take_scroll_delta_in`")]
    pub fn wheel_in(&mut self, rect: Rect) -> (f32, f32) {
        pair(self.take_scroll_delta_in(rect))
    }

    /// Old form of [`consume_scroll_delta`](Self::consume_scroll_delta).
    #[deprecated(since = "0.2.0", note = "use `consume_scroll_delta`")]
    pub fn consume_wheel(&mut self, used: (f32, f32)) {
        self.consume_scroll_delta(Point::new(used.0, used.1));
    }

    /// Old form of [`scroll_delta_stepped`](Self::scroll_delta_stepped).
    #[deprecated(since = "0.2.0", note = "use `scroll_delta_stepped`")]
    pub fn scroll_pixels(&self, step: (f32, f32)) -> (f32, f32) {
        pair(self.scroll_delta_stepped(Point::new(step.0, step.1)))
    }

    /// Consumes `used` fractions of each axis of the scroll.
    pub(crate) fn consume_scroll(&mut self, used: (f32, f32)) {
        self.state.scroll.consume(used);
    }

    /// The scroll came from a trackpad or fingers: it is smooth already, so no easing on top.
    pub fn is_scroll_smooth(&self) -> bool {
        self.state.scroll.fingers
    }

    /// Old name of [`is_scroll_smooth`](Self::is_scroll_smooth).
    #[deprecated(since = "0.2.0", note = "use `is_scroll_smooth`")]
    pub fn scroll_is_smooth(&self) -> bool {
        self.is_scroll_smooth()
    }

    /// Whole steps up (positive) or down for a control that steps once a wheel click, out of the
    /// vertical scroll; a trackpad steps once a line of travel. A flick's momentum steps nothing.
    /// `room_up` and `room_down` are the steps the control has left each way: what goes past them
    /// is left for its parent, as is a direction it cannot go at all.
    pub fn take_wheel_steps(&mut self, room_up: f32, room_down: f32) -> i32 {
        let scroll = self.state.scroll;
        let line = wheel_line_pixels();
        let wanted = scroll.clicks.1 + scroll.smooth.1 / line;
        let room = if wanted > 0.0 { room_up } else { room_down };
        if wanted == 0.0 || scroll.momentum || room < 1.0 {
            self.state.step_carry.reset();
            return 0;
        }
        let steps = self
            .state
            .step_carry
            .take(scroll.clicks.1, scroll.smooth.1, line);
        let fits = room.floor();
        if (steps.unsigned_abs() as f32) <= fits {
            self.consume_scroll((0.0, 1.0));
            return steps;
        }
        // past the end: take what fits, the rest goes to the parent
        self.state.step_carry.reset();
        self.state.scroll.take_steps_y(fits.copysign(wanted), line);
        fits_steps(fits) * steps.signum()
    }

    /// Clips drawing and the pointer to `rect`, inside any clip already in force, until the
    /// [`Clip`] ends: what scrolls out of a list is neither seen nor clicked.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{Button, Ui};
    /// # fn f(ui: &mut Ui<'_>) -> aurea::AureaResult<()> {
    /// let view = aurea::Rect::new(0.0, 0.0, 120.0, 40.0);
    /// let mut clip = ui.begin_clip(view)?;
    /// Button::new("Save").show(clip.ui(), 1, view.inset(4.0))?;
    /// clip.end()
    /// # }
    /// ```
    pub fn begin_clip(&mut self, rect: Rect) -> AureaResult<Clip<'_, 'a, Id>> {
        Clip::begin(self, rect)
    }

    /// [`Self::begin_clip`] around `f`.
    pub fn clipped<R>(
        &mut self,
        rect: Rect,
        f: impl FnOnce(&mut Self) -> AureaResult<R>,
    ) -> AureaResult<R> {
        let mut clip = self.begin_clip(rect)?;
        let result = f(clip.ui());
        clip.end()?;
        result
    }

    /// Puts the clip on; what was in force before, for [`Self::pop_clip`].
    pub(crate) fn push_clip(&mut self, rect: Rect) -> AureaResult<Option<Rect>> {
        let outer = self.state.clip;
        let inner = match outer {
            Some(clip) => rect
                .intersection(clip)
                .unwrap_or_else(|| Rect::new(rect.x, rect.y, 0.0, 0.0)),
            None => rect,
        };
        self.ctx.save()?;
        if let Err(e) = self.ctx.clip_rect(inner) {
            self.ctx.restore()?;
            return Err(e);
        }
        self.state.clip = Some(inner);
        Ok(outer)
    }

    pub(crate) fn pop_clip(&mut self, outer: Option<Rect>) -> AureaResult<()> {
        self.state.clip = outer;
        self.ctx.restore()
    }

    /// Where the secondary button went down on that part this frame.
    pub fn secondary_at(&self, id: Id, part: u16) -> Option<Point> {
        let key = Key::new(id, part);
        self.state
            .secondary
            .filter(|(k, _)| *k == key)
            .map(|(_, at)| at)
    }

    /// Seconds since the state was made, for looping effects.
    pub fn time(&self) -> f32 {
        self.state.tweens.time_at(clock::now())
    }

    /// Asks for another frame after this one, for something the app animates itself. Reduced
    /// motion does not stop it: what moves is the app's to decide, see [`Self::is_motion_reduced`].
    pub fn keep_animating(&mut self) {
        self.state.wants_frame = true;
    }

    /// Asks for another frame for a decorative loop, such as a spinner, unless motion is reduced.
    pub(crate) fn keep_easing(&mut self) {
        self.state.tweens.keep_busy();
    }

    /// Whether the user asked for reduced motion, or [`UiState::set_reduced_motion`] did: eased
    /// values jump to their targets, and decorative loops hold still.
    pub fn is_motion_reduced(&self) -> bool {
        self.state.tweens.is_instant()
    }

    /// Old name of [`is_motion_reduced`](Self::is_motion_reduced).
    #[deprecated(since = "0.2.0", note = "use `is_motion_reduced`")]
    pub fn reduced_motion(&self) -> bool {
        self.is_motion_reduced()
    }

    /// Acts on `ask`: keeps animating, or wakes after `BUSY_WAKE`.
    pub fn ask(&mut self, ask: FrameAsk) {
        if ask.animate {
            self.keep_animating();
        }
        if ask.busy {
            self.wake_at(clock::now() + BUSY_WAKE);
        }
    }

    /// Asks for a frame at `when`, for something that changes later with nothing else going on.
    /// Read back from [`UiState::next_frame_at`]; ask again each frame.
    pub fn wake_at(&mut self, when: Instant) {
        let due = self.state.wake_at.get_or_insert(when);
        *due = (*due).min(when);
    }

    /// Whether a blinking caret shows now, so custom editors blink with the built-in fields.
    pub fn is_caret_on(&self) -> bool {
        caret_on(self.theme.caret_blink, clock::since(self.state.blink_from))
    }

    /// Old name of [`is_caret_on`](Self::is_caret_on).
    #[deprecated(since = "0.2.0", note = "use `is_caret_on`")]
    pub fn caret_on(&self) -> bool {
        self.is_caret_on()
    }

    /// When [`Self::is_caret_on`] flips next, `None` once the caret stays on: a custom editor passes
    /// it to [`Self::wake_at`] and sleeps until then.
    pub fn caret_flips_at(&self) -> Option<Instant> {
        caret_flip_in(self.theme.caret_blink, clock::since(self.state.blink_from))
            .map(|wait| clock::now() + wait)
    }

    /// Shows the caret solid again, for after the app moves its caret.
    pub fn restart_blink(&mut self) {
        self.state.blink_from = clock::now();
    }

    /// Shows `text` under `response`'s rect while the pointer rests on it or the keyboard focus
    /// is on it, after a short delay. Escape hides it. Use
    /// [`Tooltip`] to add a shortcut, body text or an image.
    pub fn tooltip(&mut self, response: &Response, text: &str) {
        Tooltip::new(text).show(self, response);
    }

    /// Shows `text` next to `at`, such as under a squiggle the app found the pointer resting on,
    /// after the same delay; call it each frame it should stay.
    pub fn tooltip_at(&mut self, at: Point, text: &str) {
        Tooltip::new(text).show_at(self, at);
    }

    /// The design tokens every widget and app drawing follows.
    pub fn tokens(&self) -> Tokens {
        self.state.tokens
    }

    /// Sets the design tokens from now on; they stay until set again.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{Shape, Tokens, Ui};
    /// # fn f(ui: &mut Ui<'_, u8>) {
    /// ui.set_tokens(Tokens::new().shapes(2.0, 6.0, 12.0));
    /// let medium = ui.tokens().shape(Shape::Medium);
    /// assert_eq!(medium, 6.0);
    /// # }
    /// ```
    pub fn set_tokens(&mut self, tokens: Tokens) {
        self.state.set_tokens(tokens);
    }

    /// How every tooltip behaves from now on.
    pub fn set_tooltip_options(&mut self, options: TooltipOptions) {
        self.state.tip.options = options;
    }

    /// The theme's fonts, made once per theme.
    pub fn fonts(&self) -> Rc<Fonts> {
        self.state
            .fonts
            .clone()
            .unwrap_or_else(|| Rc::new(Fonts::new(self.theme)))
    }

    /// Measures `text`, from a cache while it keeps being drawn. Line breaks start new lines: the
    /// width is the widest line's, the height the lines' added up.
    pub fn measure(&mut self, text: &str, font: &Font) -> TextMetrics {
        // tabs, carriage returns and the like measured as `text` draws them
        if text.chars().any(char::is_control) {
            let mut total: Option<TextMetrics> = None;
            for line in hard_lines(text) {
                let m = self.measure(&line, font);
                total = Some(total.map_or(m, |t| {
                    t.width(t.width.max(m.width)).height(t.height + m.height)
                }));
            }
            if let Some(total) = total {
                return total;
            }
        }
        let ctx = &mut *self.ctx;
        let spacing = self.state.tracking;
        self.state.measure(text, font, || {
            let plain = ctx
                .measure_text(text, font)
                .unwrap_or_else(|_| estimate(text, font));
            spaced(plain, text, font, spacing)
        })
    }

    /// Sets the letter spacing that [`Self::measure`] and the line drawing use, from now on; zero
    /// is none. Returns the one it had, to set back.
    pub(crate) fn track(&mut self, spacing: f32) -> f32 {
        let spacing = if spacing.is_finite() { spacing } else { 0.0 };
        mem::replace(&mut self.state.tracking, spacing)
    }

    /// The width `text` takes in `font`: the widest line's, with line breaks honoured.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::Ui;
    /// # fn f(ui: &mut Ui<'_, u8>) {
    /// let font = ui.theme.font(13.0);
    /// let width = ui.text_width("Save", &font);
    /// println!("{width}");
    /// # }
    /// ```
    pub fn text_width(&mut self, text: &str, font: &Font) -> f32 {
        self.measure(text, font).width
    }

    /// `text` across `rect`, centred top to bottom. Each line, split at `\n`, is drawn in turn,
    /// the lines stacked and the block centred. Lines past `rect` are drawn past it; use
    /// [`Self::text_clipped`] to keep them in.
    pub fn text(
        &mut self,
        text: &str,
        rect: Rect,
        font: &Font,
        color: Color,
        align: Align,
    ) -> AureaResult<()> {
        let lines = hard_lines(text).count();
        for (i, line) in hard_lines(text).enumerate() {
            self.draw_line(&line, line_rect(rect, font, lines, i), font, color, align)?;
        }
        Ok(())
    }

    /// One line of text, already free of line breaks and control characters.
    fn draw_line(
        &mut self,
        text: &str,
        rect: Rect,
        font: &Font,
        color: Color,
        align: Align,
    ) -> AureaResult<()> {
        if text.is_empty() || color.a == 0 {
            return Ok(());
        }
        let m = self.measure(text, font);
        let x = match align {
            Align::Start | Align::Stretch => rect.x,
            Align::Center => rect.x + (rect.width - m.width) / 2.0,
            Align::End => rect.right() - m.width,
        };
        let baseline = baseline_in(rect, &m, font);
        let at = Point::new(x, baseline);
        let spacing = self.state.tracking;
        if spacing != 0.0 {
            return self
                .ctx
                .draw_text_tracked(text, at, font, &fill(color), None, spacing);
        }
        self.ctx.draw_text_with_font(text, at, font, &fill(color))
    }

    /// Like [`Self::text`], but within `rect`: the lines that fit its height, the first always,
    /// and the last one shown ends with an ellipsis when it is cut or lines are left out. A line
    /// wider than `rect` is cut the same way. Returns whether anything was cut.
    pub fn text_clipped(
        &mut self,
        text: &str,
        rect: Rect,
        font: &Font,
        color: Color,
        align: Align,
    ) -> AureaResult<bool> {
        let all = hard_lines(text).count();
        let shown = all.min(fitting_lines(rect, font)).max(1);
        let hidden = all > shown;
        let mut cut = hidden;
        for (i, line) in hard_lines(text).take(shown).enumerate() {
            let at = line_rect(rect, font, shown, i);
            let more = hidden && i + 1 == shown;
            cut |= self.clip_line(&line, at, font, color, align, more)?;
        }
        Ok(cut)
    }

    /// One line in `rect`, cut with an ellipsis when it is wider, or when `more` lines follow it.
    fn clip_line(
        &mut self,
        text: &str,
        rect: Rect,
        font: &Font,
        color: Color,
        align: Align,
        more: bool,
    ) -> AureaResult<bool> {
        if !more && self.text_width(text, font) <= rect.width {
            self.draw_line(text, rect, font, color, align)?;
            return Ok(false);
        }
        let fits = self.longest_prefix(text, font, rect.width);
        let mut shown = mem::take(&mut self.state.scratch);
        shown.clear();
        shown.push_str(text[..fits].trim_end());
        shown.push('\u{2026}');
        let result = self.draw_line(&shown, rect, font, color, align);
        self.state.scratch = shown;
        result.map(|()| true)
    }

    /// The width of the widest line of `text` in `font`.
    pub fn lines_width(&mut self, text: &str, font: &Font) -> f32 {
        let mut widest = 0.0_f32;
        for line in hard_lines(text) {
            widest = widest.max(self.text_width(&line, font));
        }
        widest
    }

    /// How many lines `text` takes when wrapped to `width`, hard breaks included.
    pub fn wrapped_lines(&mut self, text: &str, font: &Font, width: f32) -> usize {
        let mut wrapped = mem::take(&mut self.state.scratch);
        self.wrap_into(text, font, width, &mut wrapped);
        let lines = hard_lines(&wrapped).count();
        self.state.scratch = wrapped;
        lines
    }

    fn longest_prefix(&mut self, text: &str, font: &Font, width: f32) -> usize {
        let end_of = |chars: usize| {
            text.char_indices()
                .nth(chars)
                .map_or(text.len(), |(i, _)| i)
        };
        let mut probe = mem::take(&mut self.state.probe);
        let (mut lo, mut hi) = (0, text.chars().count());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            probe.clear();
            probe.push_str(&text[..end_of(mid)]);
            probe.push('\u{2026}');
            if self.text_width(&probe, font) <= width {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        self.state.probe = probe;
        end_of(lo)
    }

    /// `text` wrapped to `rect`'s width, from its top, lines `line_height` apart. Line breaks in
    /// `text` start new paragraphs, and an empty paragraph keeps its line. Returns the height drawn.
    pub fn text_wrapped(
        &mut self,
        text: &str,
        rect: Rect,
        font: &Font,
        color: Color,
        line_height: f32,
    ) -> AureaResult<f32> {
        let mut wrapped = mem::take(&mut self.state.scratch);
        self.wrap_into(text, font, rect.width, &mut wrapped);
        let result = self.draw_wrapped(&wrapped, rect, font, color, line_height);
        self.state.scratch = wrapped;
        result
    }

    #[allow(clippy::cast_precision_loss)]
    fn draw_wrapped(
        &mut self,
        wrapped: &str,
        rect: Rect,
        font: &Font,
        color: Color,
        line_height: f32,
    ) -> AureaResult<f32> {
        let mut lines = 0;
        for line in hard_lines(wrapped) {
            // whole lines only: one past the rect's bottom is left out
            if line_height * (lines + 1) as f32 > rect.height + 0.5 {
                break;
            }
            let at = Rect::new(
                rect.x,
                rect.y + line_height * lines as f32,
                rect.width,
                line_height,
            );
            self.draw_line(&line, at, font, color, Align::Start)?;
            lines += 1;
        }
        Ok(line_height * lines as f32)
    }

    /// Breaks `text` into lines of at most `width`, `\n` between them. Lines break at spaces, and
    /// also after a `-` or `/` inside a word, which stays at the line's end. A piece wider than
    /// `width` is broken, after the last character that fits, onto lines of its own.
    fn wrap_into(&mut self, text: &str, font: &Font, width: f32, out: &mut String) {
        out.clear();
        let space = self.text_width(" ", font);
        for (n, paragraph) in hard_lines(text).enumerate() {
            if n > 0 {
                out.push('\n');
            }
            let mut line_w = 0.0;
            let mut empty = true;
            for word in paragraph.split_whitespace() {
                for (i, piece) in word.split_inclusive(['-', '/']).enumerate() {
                    let piece_w = self.text_width(piece, font);
                    // a piece after a space gets one; one after a hyphen or slash joins it
                    let spaced = i == 0 && !empty;
                    if !empty {
                        let at = (line_w, piece_w, space);
                        let joined = self.joined_width(out, (piece, spaced), at, font);
                        if joined <= width {
                            if spaced {
                                out.push(' ');
                            }
                            out.push_str(piece);
                            line_w = joined;
                            continue;
                        }
                        out.push('\n');
                    }
                    let mut rest = piece;
                    line_w = piece_w;
                    while line_w > width && !rest.is_empty() {
                        let cut = self.fitting_prefix(rest, font, width);
                        out.push_str(&rest[..cut]);
                        out.push('\n');
                        rest = &rest[cut..];
                        line_w = self.text_width(rest, font);
                    }
                    out.push_str(rest);
                    empty = false;
                }
            }
        }
    }

    /// The width of the line `out` ends with once `piece` joins it, after a space if `spaced`.
    /// `(line, piece, space)` are the widths measured alone. With letter spacing each join adds
    /// some, so the whole line is measured, as it is drawn.
    fn joined_width(
        &mut self,
        out: &str,
        (piece, spaced): (&str, bool),
        (line_w, piece_w, space): (f32, f32, f32),
        font: &Font,
    ) -> f32 {
        let gap = if spaced { space } else { 0.0 };
        if self.state.tracking == 0.0 {
            return line_w + gap + piece_w;
        }
        let start = out.rfind('\n').map_or(0, |n| n + 1);
        let mut line = String::from(&out[start..]);
        if spaced {
            line.push(' ');
        }
        line.push_str(piece);
        self.text_width(&line, font)
    }

    /// The longest prefix of `word` ending at a cluster boundary that is no wider than `width`,
    /// or its first cluster when none is.
    fn fitting_prefix(&mut self, word: &str, font: &Font, width: f32) -> usize {
        let mut fit = 0;
        for end in cluster_ends(word) {
            if fit > 0 && self.text_width(&word[..end], font) > width {
                break;
            }
            fit = end;
        }
        fit
    }

    /// `rect` filled with `color`.
    pub fn fill(&mut self, rect: Rect, color: Color) -> AureaResult<()> {
        if color.a == 0 {
            return Ok(());
        }
        self.ctx.draw_rect(rect, &fill(color))
    }

    /// A shadow of `rect` with corners of `radius`, blurred by `blur` pixels as in CSS.
    pub fn shadow(&mut self, rect: Rect, radius: f32, blur: f32, color: Color) -> AureaResult<()> {
        if color.a == 0 {
            return Ok(());
        }
        self.ctx
            .draw_shadow(rect, radius, blur.max(0.0) / 2.0, color)
    }

    /// The shadow of any `path`, moved by `offset` and blurred by `blur` pixels as in CSS. The path
    /// itself is not drawn.
    pub fn shadow_path(
        &mut self,
        path: &Path,
        offset: Point,
        blur: f32,
        color: Color,
    ) -> AureaResult<()> {
        if color.a == 0 {
            return Ok(());
        }
        self.ctx
            .draw_shadow_path(path, offset, blur.max(0.0) / 2.0, color)
    }

    /// `rect` filled with corners of `radius`.
    pub fn round(&mut self, rect: Rect, radius: f32, color: Color) -> AureaResult<()> {
        if color.a == 0 {
            return Ok(());
        }
        self.ctx.draw_round_rect(rect, radius, &fill(color))
    }

    /// A line `width` wide just inside `rect`'s edge.
    pub fn border(&mut self, rect: Rect, radius: f32, width: f32, color: Color) -> AureaResult<()> {
        if color.a == 0 || width <= 0.0 {
            return Ok(());
        }
        let half = width / 2.0;
        self.ctx.draw_round_rect(
            rect.inset(half),
            (radius - half).max(0.0),
            &stroke(color, width),
        )
    }

    /// A filled circle at `center`.
    pub fn circle(&mut self, center: Point, radius: f32, color: Color) -> AureaResult<()> {
        if color.a == 0 {
            return Ok(());
        }
        self.ctx.draw_circle(center, radius, &fill(color))
    }

    /// A straight line from `a` to `b`, `width` wide.
    pub fn line(&mut self, a: Point, b: Point, width: f32, color: Color) -> AureaResult<()> {
        if color.a == 0 || width <= 0.0 {
            return Ok(());
        }
        self.ctx
            .draw_line(a.x, a.y, b.x, b.y, &stroke(color, width))
    }

    /// A polyline through `points`, `width` wide, drawn from a path the state keeps so it allocates
    /// nothing once warm.
    pub fn polyline(&mut self, points: &[Point], width: f32, color: Color) -> AureaResult<()> {
        self.stroke_through(points.iter().copied(), width, color)
    }

    /// Like [`Self::polyline`], over points that are not in a slice: a stepped trace's corners,
    /// made as they are drawn.
    pub fn stroke_through(
        &mut self,
        points: impl IntoIterator<Item = Point>,
        width: f32,
        color: Color,
    ) -> AureaResult<()> {
        if color.a == 0 {
            return Ok(());
        }
        self.trace_path(points, false);
        self.ctx.draw_path(&self.state.path, &stroke(color, width))
    }

    /// The shape through `points`, closed and filled.
    pub fn fill_through(
        &mut self,
        points: impl IntoIterator<Item = Point>,
        color: Color,
    ) -> AureaResult<()> {
        if color.a == 0 {
            return Ok(());
        }
        self.trace_path(points, true);
        self.ctx.draw_path(&self.state.path, &fill(color))
    }

    fn trace_path(&mut self, points: impl IntoIterator<Item = Point>, closed: bool) {
        use crate::render::PathCommand;
        let path = &mut self.state.path;
        path.commands.clear();
        for (i, p) in points.into_iter().enumerate() {
            path.commands.push(if i == 0 {
                PathCommand::MoveTo(p)
            } else {
                PathCommand::LineTo(p)
            });
        }
        if closed && !path.commands.is_empty() {
            path.commands.push(PathCommand::Close);
        }
    }
}

fn flag(on: bool) -> f32 {
    f32::from(u8::from(on))
}

pub(crate) fn fill(color: Color) -> Paint {
    Paint::new().color(color).style(PaintStyle::Fill)
}

fn stroke(color: Color, width: f32) -> Paint {
    Paint::new()
        .color(color)
        .style(PaintStyle::Stroke)
        .stroke_width(width)
}

/// The lines of `text`: `\n` and `\r\n` end one, a tab becomes a space and other control
/// characters are dropped. Every multi-line path splits through here.
pub(crate) fn hard_lines(text: &str) -> impl Iterator<Item = Cow<'_, str>> {
    text.split('\n').map(|line| {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.chars().any(char::is_control) {
            Cow::Owned(
                line.chars()
                    .filter_map(|c| match c {
                        '\t' => Some(' '),
                        c if c.is_control() => None,
                        c => Some(c),
                    })
                    .collect(),
            )
        } else {
            Cow::Borrowed(line)
        }
    })
}

/// The height a line of `font` takes when lines are stacked.
pub(crate) fn line_pitch(font: &Font) -> f32 {
    font.size * 1.45
}

/// How many lines of `font` stacked fit in the height of `rect`.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn fitting_lines(rect: Rect, font: &Font) -> usize {
    (rect.height / line_pitch(font)).floor().max(0.0) as usize
}

/// The byte offsets where the grapheme clusters of `word` end, the last one `word.len()`; `0` for
/// an empty word.
fn cluster_ends(word: &str) -> impl Iterator<Item = usize> + '_ {
    grapheme::ends(word).chain(word.is_empty().then_some(0))
}

/// The rect of line `i` of `lines` stacked in `rect`, the block centred top to bottom.
#[allow(clippy::cast_precision_loss)]
fn line_rect(rect: Rect, font: &Font, lines: usize, i: usize) -> Rect {
    let pitch = line_pitch(font);
    let top = rect.y + (rect.height - pitch * lines as f32) / 2.0;
    Rect::new(rect.x, top + pitch * i as f32, rect.width, pitch)
}

pub(crate) fn baseline_in(rect: Rect, m: &TextMetrics, font: &Font) -> f32 {
    let (ascent, descent) = if m.ascent > 0.0 {
        (m.ascent, m.descent)
    } else {
        (font.size * 0.8, font.size * 0.2)
    };
    rect.y + (rect.height - (ascent + descent)) / 2.0 + ascent
}

/// `plain` with the width `text` takes laid out with `spacing` after each glyph, as drawn.
fn spaced(plain: TextMetrics, text: &str, font: &Font, spacing: f32) -> TextMetrics {
    if spacing == 0.0 {
        return plain;
    }
    let options = LayoutOptions::default().letter_spacing(spacing);
    match layout_text(text, font, options) {
        Ok(layout) => plain.width(layout.width).advance(layout.width),
        Err(_) => plain,
    }
}

fn estimate(text: &str, font: &Font) -> TextMetrics {
    #[allow(clippy::cast_precision_loss)]
    let chars = text.chars().count() as f32;
    let width = chars * font.size * 0.55;
    TextMetrics::new(width, font.size, font.size * 0.8, font.size * 0.2)
}

// `fits` is a floored count of steps inside a control's range.
#[allow(clippy::cast_possible_truncation)]
fn fits_steps(fits: f32) -> i32 {
    fits as i32
}

/// For the old tuple forms of the scroll calls.
fn pair(at: Point) -> (f32, f32) {
    (at.x, at.y)
}

/// The part of `have` that `used` is, when they go the same way.
fn share(used: f32, have: f32) -> f32 {
    if have != 0.0 && used.is_finite() && used.signum() == have.signum() {
        (used / have).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WindowEvent;
    use crate::render::{CpuRasterizer, Renderer};
    use crate::ui::rig::Rig;
    use crate::ui::state::BLINK_FOR;
    use crate::window::PenSample;
    use std::time::Duration;

    #[test]
    fn line_breaks_split_and_control_characters_go() {
        let lines: Vec<String> = hard_lines("a\r\nb\tc\u{7}\n\nd\re")
            .map(Cow::into_owned)
            .collect();
        assert_eq!(lines, ["a", "b c", "", "de"]);
        assert_eq!(hard_lines("").count(), 1);
    }

    #[test]
    fn a_line_break_measures_as_the_widest_line() {
        let mut rig = Rig::<u8>::new(200, 100).still();
        rig.frame(|ui| {
            let font = ui.fonts().text.clone();
            let text = "line one\nline two";
            let widest = ui
                .text_width("line one", &font)
                .max(ui.text_width("line two", &font));
            assert_eq!(ui.text_width(text, &font), widest);
            assert_eq!(ui.measure(text, &font).width, widest);
            assert_eq!(ui.lines_width(text, &font), widest);
        });
    }

    #[test]
    fn a_tab_or_lone_return_measures_as_it_is_drawn() {
        let mut rig = Rig::<u8>::new(200, 100).still();
        rig.frame(|ui| {
            let font = ui.fonts().text.clone();
            // drawn as a space and as nothing
            assert_eq!(ui.text_width("a\tb", &font), ui.text_width("a b", &font));
            assert_eq!(ui.text_width("a\rb", &font), ui.text_width("ab", &font));
        });
    }

    #[test]
    fn text_clipped_keeps_its_lines_in_the_rect_and_says_so() {
        let mut rig = Rig::<u8>::new(200, 100).still();
        let rect = Rect::new(20.0, 30.0, 110.0, 20.0);
        let cut = rig.frame(|ui| {
            let font = ui.fonts().text.clone();
            let color = ui.theme.palette.text;
            ui.text_clipped(
                "line one\nline two\nline three",
                rect,
                &font,
                color,
                Align::Start,
            )
            .expect("draws")
        });
        assert!(cut, "two of the three lines are left out");
        let blank = rig.pixel(199, 99);
        let drawn = |x: u32, y: u32| rig.pixel(x, y) != blank;
        assert!(
            (20..130).any(|x| (30..50).any(|y| drawn(x, y))),
            "the first line is drawn"
        );
        // a little past the rect's edges is glyph overhang
        assert!((0..200).all(|x| (0..28).chain(52..100).all(|y| !drawn(x, y))));
    }

    #[test]
    fn a_wrapped_word_breaks_after_the_last_cluster_that_fits() {
        let mut rig = Rig::<u8>::new(200, 100).still();
        rig.frame(|ui| {
            let font = ui.fonts().small.clone();
            let word = "Containers";
            let width = ui.text_width("Cont", &font) + 0.5;
            let mut out = String::new();
            ui.wrap_into(word, &font, width, &mut out);
            let lines: Vec<&str> = out.split('\n').collect();
            assert!(lines.len() >= 2, "{out:?}");
            assert_eq!(lines.concat(), word);
            for line in lines {
                assert!(ui.text_width(line, &font) <= width, "{line:?}");
            }
        });
    }

    #[test]
    fn a_wrapped_word_breaks_after_a_hyphen_or_slash() {
        let mut rig = Rig::<u8>::new(200, 100).still();
        rig.frame(|ui| {
            let font = ui.fonts().small.clone();
            let mut out = String::new();
            let width = ui.text_width("Built-", &font) + 0.5;
            ui.wrap_into("Built-in", &font, width, &mut out);
            assert_eq!(out, "Built-\nin");
            assert_eq!(ui.wrapped_lines("Built-in", &font, width), 2);
            let width = ui.text_width("docs/reports/", &font) + 0.5;
            ui.wrap_into("docs/reports/summary.txt", &font, width, &mut out);
            assert_eq!(out, "docs/reports/\nsummary.txt");
            ui.wrap_into("a b-c", &font, 1000.0, &mut out);
            assert_eq!(out, "a b-c", "no break where it fits");
        });
    }

    #[test]
    fn clusters_do_not_split_at_a_mark_or_a_joiner() {
        assert_eq!(cluster_ends("e\u{301}x").collect::<Vec<_>>(), [3, 4]);
        assert_eq!(cluster_ends("👨\u{200D}👩").collect::<Vec<_>>(), [11]);
        assert_eq!(cluster_ends("한글").collect::<Vec<_>>(), [3, 6]);
        assert_eq!(cluster_ends("").collect::<Vec<_>>(), [0]);
    }

    #[test]
    fn a_press_becomes_a_drag_past_the_distance_and_stays_one() {
        let rect = Rect::new(0.0, 0.0, 200.0, 100.0);
        let mut rig = Rig::<u8>::new(200, 100).still();
        let frame = |rig: &mut Rig<u8>| {
            rig.frame(|ui| {
                let input = ui.interact(1, 0, rect, Sense::Click, true);
                ui.dragged_past(1, 0, input, 8.0)
            })
        };
        frame(&mut rig);
        rig.button(50, 50, true);
        assert!(!frame(&mut rig));
        rig.drag_to(55, 50);
        assert!(!frame(&mut rig), "inside the distance");
        rig.drag_to(70, 50);
        assert!(frame(&mut rig));
        rig.drag_to(50, 50);
        assert!(frame(&mut rig), "still a drag, back where it landed");
        rig.button(50, 50, false);
        assert!(!frame(&mut rig));
        rig.button(50, 50, true);
        assert!(!frame(&mut rig), "the next press starts over");
    }

    #[test]
    fn a_press_is_a_drag_only_past_the_threshold() {
        let rect = Rect::new(0.0, 0.0, 200.0, 100.0);
        let mut rig = Rig::<u8>::new(200, 100).still();
        let frame = |rig: &mut Rig<u8>| {
            rig.frame(|ui| {
                let input = ui.interact(1, 0, rect, Sense::Click, true);
                ui.press_drag(1, 0, input, None)
            })
        };
        frame(&mut rig);
        rig.button(50, 50, true);
        assert_eq!(frame(&mut rig), None);
        rig.drag_to(53, 50);
        assert_eq!(frame(&mut rig), None, "inside the slop");
        rig.drag_to(60, 52);
        assert_eq!(
            frame(&mut rig),
            Some(PressDrag::Drag(Point::new(10.0, 2.0)))
        );
        rig.button(60, 52, false);
        assert_eq!(frame(&mut rig), None, "a drag is no tap");
        rig.button(50, 50, true);
        frame(&mut rig);
        rig.button(52, 50, false);
        assert_eq!(frame(&mut rig), Some(PressDrag::Tap));
    }

    #[test]
    fn reach_grows_with_the_pointer() {
        let rect = Rect::new(50.0, 50.0, 10.0, 10.0);
        let mut rig = Rig::<u8>::new(200, 100).still();
        let reach = |rig: &mut Rig<u8>| rig.frame(|ui| ui.reach(rect));
        assert_eq!(reach(&mut rig), rect, "a mouse on the desktop");
        rig.state.touch_scrolling = true;
        assert_eq!(reach(&mut rig), rect.inset(-FINGER_REACH));
        rig.state.touch_scrolling = false;
        let pen = WindowEvent::Pen(PenSample::default());
        rig.send(pen);
        assert_eq!(reach(&mut rig), rect.inset(-PEN_REACH));
    }

    #[test]
    fn restarting_the_blink_shows_the_caret() {
        let mut raster = CpuRasterizer::with_size((40, 40));
        let mut state = UiState::<u8>::new();
        let theme = Theme::dark();
        let mut ctx = raster.begin_frame().expect("frame");
        let mut ui = state.frame(&mut *ctx, &theme);
        ui.state.blink_from = Instant::now() - Duration::from_millis(800);
        assert!(!ui.is_caret_on());
        let flip = ui.caret_flips_at().expect("still blinking");
        let wait = flip - Instant::now();
        assert!(
            wait <= Duration::from_millis(200),
            "back on at the next second: {wait:?}"
        );
        ui.restart_blink();
        assert!(ui.is_caret_on());
        ui.state.blink_from = Instant::now() - BLINK_FOR;
        assert_eq!(ui.caret_flips_at(), None, "it stays on");
    }

    #[test]
    fn escape_reaches_the_app_unless_a_text_field_takes_it() {
        use crate::ui::TextField;
        use crate::ui::widget::button::Button;
        use crate::window::KeyCode;

        let mut rig = Rig::<u8>::new(300, 100).still();
        let mut text = String::new();
        let screen = |rig: &mut Rig<u8>, text: &mut String| {
            rig.frame(|ui| {
                Button::new("Close")
                    .show(ui, 1, Rect::new(10.0, 10.0, 100.0, 30.0))
                    .expect("button");
                TextField::new(text)
                    .show(ui, 2, Rect::new(120.0, 10.0, 160.0, 30.0))
                    .expect("field");
                ui.is_escape_pressed()
            })
        };
        assert!(!screen(&mut rig, &mut text));
        rig.key(KeyCode::Escape);
        assert!(screen(&mut rig, &mut text), "nothing focused");
        rig.key(KeyCode::Tab);
        screen(&mut rig, &mut text);
        assert_eq!(rig.state.focus, Some(Key::new(1, 0)));
        rig.key(KeyCode::Escape);
        assert!(screen(&mut rig, &mut text), "a button lets it through");
        assert!(!screen(&mut rig, &mut text), "one frame only");

        rig.click(180, 25);
        screen(&mut rig, &mut text);
        assert_eq!(rig.state.focus, Some(Key::new(2, 0)));
        rig.key(KeyCode::Escape);
        assert!(!screen(&mut rig, &mut text), "a text field takes it");
    }
}
