//! A message drawn on the canvas, over everything, until a button answers it.

use std::fmt;
use std::sync::LazyLock;
use std::thread;

use crate::dialog::MessageKind;
use crate::render::{Color, Rect, VectorImage};
use crate::ui::Palette;
use crate::ui::accessibility::Role;
use crate::ui::component::card;
use crate::ui::frame::{Eased, Response, Ui};
use crate::ui::paint::{Component, IconMark, Label, Overflow};
use crate::ui::state::{Channel, Key, Sense, WidgetId};
use crate::ui::widget::button::{Button, ButtonParts, Tone};
use crate::ui::widget::look::Look;
use crate::ui::widget::scroll::{Begun, ScrollArea};
use crate::{AureaError, AureaResult};

const BACKDROP: u16 = 0xEF00;
const CARD: u16 = 0xEF01;
const TITLE: u16 = 0xEF02;
const MESSAGE: u16 = 0xEF03;
const BODY_SCROLL: u16 = 0xEF05;
/// The offset of a body that scrolls, kept between frames under the scroll's own id.
const SCROLL: Channel = Channel::Custom(0xEF04);
const WIDTH: f32 = 380.0;
/// The clear space kept above and below the card.
const MARGIN: f32 = 16.0;
const GRID: f32 = 24.0;

const INFO: &str = "M12 3a9 9 0 1 1 0 18a9 9 0 1 1 0-18Z M12 10.5 V17.5 M12 6.5 V7.5";
const WARNING: &str = "M12 3 L22 20 H2Z M12 9.5 V14 M12 16.5 V17.5";
const ERROR: &str = "M12 3a9 9 0 1 1 0 18a9 9 0 1 1 0-18Z M8.5 8.5 L15.5 15.5 M15.5 8.5 L8.5 15.5";
const QUESTION: &str = "M12 3a9 9 0 1 1 0 18a9 9 0 1 1 0-18Z M9.5 9.5 a2.5 2.5 0 1 1 3.5 2.3 \
                        c-0.7 0.3 -1 1 -1 1.7 V14.5 M12 17.5 V18";

/// What a [`Dialog`] is about: its icon, the tone of it, and how it is announced. `Plain` has no
/// icon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum DialogKind {
    /// No icon, announced as a dialog.
    #[default]
    Plain,
    /// Information, in the accent colour.
    Info,
    /// Needs a look, in the warning colour, announced as an alert.
    Warning,
    /// Something went wrong, in the danger colour, announced as an alert.
    Error,
    /// A choice to make, in the accent colour.
    Question,
}

impl From<MessageKind> for DialogKind {
    fn from(kind: MessageKind) -> Self {
        match kind {
            MessageKind::Info => Self::Info,
            MessageKind::Warning => Self::Warning,
            MessageKind::Error => Self::Error,
        }
    }
}

impl DialogKind {
    fn image(self) -> Option<&'static VectorImage> {
        static IMAGES: LazyLock<[VectorImage; 4]> = LazyLock::new(|| {
            let grid = Rect::new(0.0, 0.0, GRID, GRID);
            [INFO, WARNING, ERROR, QUESTION].map(|d| {
                VectorImage::stroked_path_data(d, grid, 2.0)
                    .unwrap_or_else(|_| VectorImage::empty(grid))
            })
        });
        let i = match self {
            Self::Plain => return None,
            Self::Info => 0,
            Self::Warning => 1,
            Self::Error => 2,
            Self::Question => 3,
        };
        Some(&IMAGES[i])
    }

    fn tone(self, palette: &Palette) -> Color {
        match self {
            Self::Plain => palette.text,
            Self::Info | Self::Question => palette.accent,
            Self::Warning => palette.warning,
            Self::Error => palette.danger,
        }
    }

    fn role(self) -> Role {
        match self {
            Self::Warning | Self::Error => Role::AlertDialog,
            _ => Role::Dialog,
        }
    }
}

/// What a [`Dialog`] said this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[must_use = "a dialog stays up until the app acts on its answer"]
pub enum DialogAnswer {
    /// Still up.
    Open,
    /// Button `index` of the list.
    Button(usize),
    /// Escape, or a click outside the card when [`Dialog::dismiss_on_click_outside`] is set.
    Dismissed,
}

/// A modal message on the canvas. Draw it last, each frame it is up: it takes all input.
///
/// ```rust,no_run
/// # use aurea::ui::{Dialog, DialogAnswer, Ui};
/// # fn f(ui: &mut Ui<'_, u8>, asking: &mut bool) -> aurea::AureaResult<()> {
/// if *asking {
///     let answer = Dialog::new("Save changes?")
///         .message("Your edits go away otherwise.")
///         .buttons(&["Discard", "Save"])
///         .ask(ui, &[9, 10])?;
///     if answer != DialogAnswer::Open {
///         *asking = false;
///     }
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug)]
#[must_use = "a widget does nothing until it is shown"]
pub struct Dialog<'t> {
    title: &'t str,
    message: &'t str,
    buttons: &'t [&'t str],
    kind: DialogKind,
    icon: Option<&'t VectorImage>,
    main: Tone,
    dismiss_outside: bool,
}

impl<'t> Dialog<'t> {
    /// A dialog titled `title` with an OK button.
    pub const fn new(title: &'t str) -> Self {
        Self {
            title,
            message: "",
            buttons: &["OK"],
            kind: DialogKind::Plain,
            icon: None,
            main: Tone::Primary,
            dismiss_outside: false,
        }
    }

    /// The body text. A message too long for the screen scrolls in the card.
    pub const fn message(mut self, message: &'t str) -> Self {
        self.message = message;
        self
    }

    /// The buttons, left to right. The last has the keyboard first.
    pub const fn buttons(mut self, buttons: &'t [&'t str]) -> Self {
        self.buttons = buttons;
        self
    }

    /// What the dialog is about: its built-in icon, its tone and how it is announced. `Plain` by
    /// default.
    pub const fn kind(mut self, kind: DialogKind) -> Self {
        self.kind = kind;
        self
    }

    /// Draws `icon` in place of the kind's built-in one. Its colour is the kind's tone.
    pub const fn icon(mut self, icon: &'t VectorImage) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The tone of the last button, [`Tone::Primary`] by default. [`Tone::Danger`] suits one that
    /// deletes something.
    pub const fn main_tone(mut self, tone: Tone) -> Self {
        self.main = tone;
        self
    }

    /// Whether a click outside the card dismisses the dialog, as Escape does. Off by default.
    pub const fn dismiss_on_click_outside(mut self, on: bool) -> Self {
        self.dismiss_outside = on;
        self
    }

    /// Shows it centred on the canvas. `ids` names the buttons, left to right, and the first also
    /// names the dialog. A button with no id is left out.
    ///
    /// # Errors
    ///
    /// Also [`AureaError::ElementOperationFailed`](crate::AureaError) with no ids at all.
    pub fn ask<Id: WidgetId>(self, ui: &mut Ui<'_, Id>, ids: &[Id]) -> AureaResult<DialogAnswer> {
        let dialog = self.named(ids)?;
        let id_of = |i: usize| ids[i.min(ids.len() - 1)];
        dialog.say(ui, id_of)
    }

    /// How wide its body gets on this canvas, to work out the height [`Self::begin`] takes. Set
    /// the [buttons](Self::buttons) before, as a long row of them widens the card.
    pub fn body_width<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> f32 {
        Foot::new(ui, self).inner_width(ui)
    }

    /// Begins it with a body `body_height` tall where the message goes. A body too tall for the
    /// screen scrolls in the card, and one of `f32::INFINITY` takes the room there is. Draw it
    /// through [`DialogBody::ui`]; [`DialogBody::end`] draws the buttons and answers. `ids` is as
    /// for [`Self::ask`].
    ///
    /// The keyboard stays among the body and the buttons, so a field in the body keeps it. Enter
    /// in a field takes the last button, and Escape dismisses.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{Dialog, DialogAnswer, TextField, Ui};
    /// # fn f(ui: &mut Ui<'_>, name: &mut String) -> aurea::AureaResult<DialogAnswer> {
    /// let mut body = Dialog::new("Name?")
    ///     .buttons(&["Cancel", "Save"])
    ///     .begin(ui, &[1, 2], 40.0)?;
    /// let at = body.content();
    /// TextField::new(name).show(body.ui(), 3, at)?;
    /// body.end()
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Also [`AureaError::ElementOperationFailed`](crate::AureaError) with no ids at all.
    pub fn begin<'u, 'a, 'i, Id: WidgetId>(
        self,
        ui: &'u mut Ui<'a, Id>,
        ids: &'i [Id],
        body_height: f32,
    ) -> AureaResult<DialogBody<'u, 'a, 't, 'i, Id>> {
        let dialog = self.named(ids)?;
        let foot = Foot::new(ui, &dialog);
        let opened = dialog.open(ui, ids[0], &foot, body_height)?;
        Ok(DialogBody {
            ui,
            dialog,
            ids,
            foot,
            opened: Some(opened),
        })
    }

    /// The dialog with only the buttons `ids` has names for.
    fn named<Id>(mut self, ids: &[Id]) -> AureaResult<Self> {
        if ids.is_empty() {
            log::warn!("dialog {:?} has no ids", self.title);
            return Err(AureaError::ElementOperationFailed);
        }
        if ids.len() < self.buttons.len() {
            log::debug!("dialog {:?} has more buttons than ids", self.title);
            self.buttons = &self.buttons[..ids.len()];
        }
        Ok(self)
    }

    /// [`Self::ask`] with the buttons named by a closure.
    pub fn show<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id_of: impl Fn(usize) -> Id,
    ) -> AureaResult<DialogAnswer> {
        self.say(ui, id_of)
    }

    /// The message dialog.
    fn say<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id_of: impl Fn(usize) -> Id,
    ) -> AureaResult<DialogAnswer> {
        let message = self.message;
        let text = Label::new(message, ui.theme.palette.dim)
            .overflow(Overflow::Wrap(ui.theme.text_size * 1.4));
        let foot = Foot::new(ui, &self);
        let width = foot.inner_width(ui);
        let full = if message.is_empty() {
            0.0
        } else {
            text.height(ui, width)
        };
        let id = id_of(0);
        self.around(ui, &id_of, foot, full, |ui, rect| {
            if message.is_empty() {
                return Ok(());
            }
            ui.accessible_text(id, MESSAGE, rect, message);
            let mut clip = ui.begin_clip(rect)?;
            text.paint(clip.ui(), rect)?;
            clip.end()
        })
    }

    /// [`Self::begin`] around `body`, with the buttons named by a closure.
    pub fn show_with<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id_of: impl Fn(usize) -> Id,
        body_height: f32,
        body: impl FnOnce(&mut Ui<'_, Id>, Rect) -> AureaResult<()>,
    ) -> AureaResult<DialogAnswer> {
        let foot = Foot::new(ui, &self);
        self.around(ui, &id_of, foot, body_height, body)
    }

    /// The icon this dialog draws: the one given, else the kind's built-in one.
    fn mark(&self, palette: &Palette) -> Option<IconMark<'t>> {
        let image = self.icon.or(self.kind.image())?;
        Some(IconMark::new(image, self.kind.tone(palette)))
    }

    /// The card with `body` in it. The buttons come and the keyboard stays even when `body`
    /// fails, as when a [`DialogBody`] is dropped.
    fn around<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id_of: &impl Fn(usize) -> Id,
        foot: Foot,
        body_height: f32,
        body: impl FnOnce(&mut Ui<'_, Id>, Rect) -> AureaResult<()>,
    ) -> AureaResult<DialogAnswer> {
        let opened = self.open(ui, id_of(0), &foot, body_height)?;
        let drawn = body(ui, opened.body());
        let answer = self.close(ui, id_of, &foot, opened);
        drawn?;
        answer
    }

    /// Everything before the body.
    fn open<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        foot: &Foot,
        body_height: f32,
    ) -> AureaResult<Opened<Id>> {
        let first = ui.state.order.len();
        ui.state.text_submitted = false;
        ui.state.text_cancelled = false;
        let mark = self.mark(&ui.theme.palette);
        let at = layout(ui, foot, body_height, mark.is_some());
        let outside = ui
            .interact(id, BACKDROP, at.canvas, Sense::Hover, true)
            .clicked;
        take_wheel_off_card(ui, at.card);
        ui.fill(at.canvas, ui.theme.palette.shadow)?;
        ui.accessible_modal();

        ui.interact(id, CARD, at.card, Sense::Hover, true);
        ui.accessible_dialog(id, CARD, self.kind.role(), self.title, self.message);
        card(ui.theme).paint(ui, at.card)?;
        if let Some(mark) = mark {
            Component::paint(&mark, ui, at.icon)?;
        }
        ui.accessible_text(id, TITLE, at.title, self.title);
        Label::new(self.title, ui.theme.palette.text)
            .strong()
            .paint(ui, at.title)?;
        let scroll = BodyScroll::begin(ui, id, at.body, body_height)?;
        Ok(Opened {
            at,
            scroll,
            first,
            outside,
        })
    }

    /// The buttons and the answer, after the body.
    fn close<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id_of: &impl Fn(usize) -> Id,
        foot: &Foot,
        opened: Opened<Id>,
    ) -> AureaResult<DialogAnswer> {
        let Opened {
            at,
            scroll,
            first,
            outside,
        } = opened;
        let scrolled = scroll.map_or(Ok(()), |scroll| scroll.end(ui, id_of(0)));
        let mut answer = DialogAnswer::Open;
        let last = self.buttons.len().saturating_sub(1);
        let cells = foot.cells(ui, at.foot);
        for (i, (button, cell)) in self.faces().zip(cells).enumerate().rev() {
            if button.show(ui, id_of(i), cell)?.clicked {
                answer = DialogAnswer::Button(i);
            }
        }
        let on_top = ui.state.modal_on_top();
        if on_top && ui.state.text_submitted && !self.buttons.is_empty() {
            answer = DialogAnswer::Button(last);
        }
        let cancelled = on_top && (ui.state.escaped || ui.state.text_cancelled);
        if cancelled || (self.dismiss_outside && outside) {
            answer = DialogAnswer::Dismissed;
        }
        // the keyboard stays here, not with what is under the dialog.
        let keyboard = (!self.buttons.is_empty()).then(|| Key::new(id_of(last), 0));
        ui.state.trap(first, keyboard);
        if answer != DialogAnswer::Open {
            ui.mark_changed();
        }
        scrolled.map(|()| answer)
    }

    /// The buttons, left to right. The last is the main one.
    fn faces(&self) -> impl DoubleEndedIterator<Item = Button<'t>> + ExactSizeIterator + use<'t> {
        let (labels, main) = (self.buttons, self.main);
        labels.iter().enumerate().map(move |(i, label)| {
            let is_main = i + 1 == labels.len();
            Button::new(label).tone(if is_main { main } else { Tone::Normal })
        })
    }
}

/// What [`Dialog::open`] leaves for [`Dialog::close`].
struct Opened<Id> {
    at: Layout,
    /// When the body is taller than its strip.
    scroll: Option<BodyScroll<Id>>,
    /// Where the dialog's keys begin in the keyboard order.
    first: usize,
    outside: bool,
}

impl<Id: WidgetId> Opened<Id> {
    fn body(&self) -> Rect {
        let scroll = self.scroll.as_ref();
        scroll.map_or(self.at.body, |scroll| scroll.area.content())
    }
}

/// The scroll area of a body taller than its strip.
struct BodyScroll<Id> {
    area: Begun<Id>,
    offset: f32,
}

impl<Id: WidgetId> BodyScroll<Id> {
    fn begin(ui: &mut Ui<'_, Id>, id: Id, strip: Rect, height: f32) -> AureaResult<Option<Self>> {
        // laying the card out can round the strip down
        if !height.is_finite() || height <= strip.height + 0.5 {
            return Ok(None);
        }
        let mut offset = ui.animated(id, MESSAGE, SCROLL).unwrap_or(0.0);
        let area = ScrollArea::new(&mut offset, height).part(BODY_SCROLL);
        let (area, ..) = area.begin_apart(ui, id, strip)?;
        Ok(Some(Self { area, offset }))
    }

    fn end(mut self, ui: &mut Ui<'_, Id>, id: Id) -> AureaResult<()> {
        self.area.end(ui, &mut self.offset, None)?;
        ui.set_animated(id, MESSAGE, SCROLL, self.offset);
        Ok(())
    }
}

/// A [`Dialog`] with a body being drawn, from [`Dialog::begin`]. Draw the body through
/// [`Self::ui`]. [`Self::end`] draws the buttons and answers. Dropping it draws the buttons too and
/// loses the answer.
#[must_use = "the dialog ends as soon as this is dropped"]
pub struct DialogBody<'u, 'a, 't, 'i, Id: WidgetId = u32> {
    ui: &'u mut Ui<'a, Id>,
    dialog: Dialog<'t>,
    ids: &'i [Id],
    foot: Foot,
    /// `None` once ended.
    opened: Option<Opened<Id>>,
}

impl<'a, Id: WidgetId> DialogBody<'_, 'a, '_, '_, Id> {
    /// The [`Ui`].
    pub fn ui(&mut self) -> &mut Ui<'a, Id> {
        self.ui
    }

    /// Where the body goes. One that scrolls has its whole height here, moved by the scrolling.
    pub fn content(&self) -> Rect {
        self.opened
            .as_ref()
            .map_or_else(Rect::default, Opened::body)
    }

    /// Draws the buttons and answers.
    pub fn end(mut self) -> AureaResult<DialogAnswer> {
        self.finish()
    }

    fn finish(&mut self) -> AureaResult<DialogAnswer> {
        let Some(opened) = self.opened.take() else {
            return Ok(DialogAnswer::Open);
        };
        let ids = self.ids;
        let id_of = |i: usize| ids[i.min(ids.len() - 1)];
        self.dialog.close(self.ui, &id_of, &self.foot, opened)
    }
}

impl<Id: WidgetId> fmt::Debug for DialogBody<'_, '_, '_, '_, Id> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DialogBody").finish_non_exhaustive()
    }
}

impl<Id: WidgetId> Drop for DialogBody<'_, '_, '_, '_, Id> {
    fn drop(&mut self) {
        if !thread::panicking()
            && let Err(e) = self.finish()
        {
            log::warn!("dialog: {e}");
        }
    }
}

/// Takes the wheel, so nothing under the dialog scrolls, but not over the card, where its message
/// may scroll.
fn take_wheel_off_card<Id: WidgetId>(ui: &mut Ui<'_, Id>, card: Rect) {
    if !ui.pointer().is_some_and(|at| card.contains(at)) {
        let _ = ui.take_scroll_delta();
    }
}

/// The space around and inside the card, from the theme.
fn inset<Id: WidgetId>(ui: &Ui<'_, Id>) -> f32 {
    ui.theme.padding * 1.6
}

fn title_height<Id: WidgetId>(ui: &Ui<'_, Id>) -> f32 {
    ui.theme.text_size * 1.5
}

/// The gap above the buttons, which is there only with a body.
fn gap<Id: WidgetId>(ui: &Ui<'_, Id>, body: f32) -> f32 {
    if body > 0.0 { ui.theme.padding } else { 0.0 }
}

/// How the buttons sit at the foot of the card: in one row from the right, the card widened up to
/// the canvas to fit it, else one to a line.
struct Foot {
    /// Each button's width, left to right.
    widths: Vec<f32>,
    card: f32,
    stacked: bool,
}

impl Foot {
    fn new<Id: WidgetId>(ui: &mut Ui<'_, Id>, dialog: &Dialog<'_>) -> Self {
        let widths: Vec<f32> = dialog.faces().map(|button| button.width(ui)).collect();
        let gaps = widths.len().saturating_sub(1) as f32 * Self::gap(ui);
        let row = widths.iter().sum::<f32>() + gaps;
        let most = (ui.ctx.width() as f32 - MARGIN * 2.0).max(0.0);
        let need = row + inset(ui) * 2.0;
        let card = need.max(WIDTH).min(most);
        let stacked = need > most;
        Self {
            widths,
            card,
            stacked,
        }
    }

    fn gap<Id: WidgetId>(ui: &Ui<'_, Id>) -> f32 {
        ui.theme.padding / 2.0
    }

    /// The width of the body: the card's, less its inset.
    fn inner_width<Id: WidgetId>(&self, ui: &Ui<'_, Id>) -> f32 {
        (self.card - inset(ui) * 2.0).max(0.0)
    }

    fn height<Id: WidgetId>(&self, ui: &Ui<'_, Id>) -> f32 {
        let lines = if self.stacked { self.widths.len() } else { 1 };
        let lines = lines.max(1) as f32;
        lines * ui.theme.control_height + (lines - 1.0) * Self::gap(ui)
    }

    /// Where each button goes in `foot`, left to right, or top to bottom when stacked.
    fn cells<Id: WidgetId>(&self, ui: &Ui<'_, Id>, foot: Rect) -> Vec<Rect> {
        let (row, gap) = (ui.theme.control_height, Self::gap(ui));
        if self.stacked {
            let top = foot.bottom() - self.height(ui);
            return (0..self.widths.len())
                .map(|i| Rect::new(foot.x, top + i as f32 * (row + gap), foot.width, row))
                .collect();
        }
        let mut right = foot.right();
        let mut cells: Vec<Rect> = self
            .widths
            .iter()
            .rev()
            .map(|&wide| {
                let cell = Rect::new(right - wide, foot.bottom() - row, wide, row);
                right = cell.x - gap;
                cell
            })
            .collect();
        cells.reverse();
        cells
    }
}

/// The tallest a body strip can be with the card's other rows and the margins kept.
fn room<Id: WidgetId>(ui: &Ui<'_, Id>, foot: &Foot, body: f32) -> f32 {
    let chrome =
        inset(ui) * 2.0 + title_height(ui) + ui.theme.padding + gap(ui, body) + foot.height(ui);
    (ui.ctx.height() as f32 - MARGIN * 2.0 - chrome).max(0.0)
}

/// The rects a dialog lays out on the canvas. `icon` is empty without one.
struct Layout {
    canvas: Rect,
    card: Rect,
    icon: Rect,
    title: Rect,
    body: Rect,
    foot: Rect,
}

/// Where the dialog's card, icon, title, body strip and button row go, for a body `body_height`
/// tall, cut short to fit.
fn layout<Id: WidgetId>(ui: &Ui<'_, Id>, foot: &Foot, body_height: f32, icon: bool) -> Layout {
    let (width, height) = (ui.ctx.width() as f32, ui.ctx.height() as f32);
    let canvas = Rect::new(0.0, 0.0, width, height);
    let body_height = body_height.min(room(ui, foot, body_height));
    let gap = gap(ui, body_height);
    let line = title_height(ui);
    let tall = inset(ui) * 2.0 + line + ui.theme.padding + body_height + gap + foot.height(ui);
    let card = canvas.centered(foot.card, tall);
    let (head, rest) = card.inset(inset(ui)).split_top(line, ui.theme.padding);
    let (body, foot) = rest.split_top(body_height, gap);
    let (icon_at, title) = if icon {
        let side = line + ui.theme.padding;
        (
            Rect::new(head.x, head.y, line, line),
            Rect::new(
                head.x + side,
                head.y,
                (head.width - side).max(0.0),
                head.height,
            ),
        )
    } else {
        (Rect::default(), head)
    };
    Layout {
        canvas,
        card,
        icon: icon_at,
        title,
        body,
        foot,
    }
}

/// What a [`Dialog`] draws, from [`Dialog::look`]: the backdrop, the card with its icon, title and
/// buttons, and the strip `body` is for, which the app draws its body in.
/// [`Look::paint_default`] draws the first four.
#[derive(Clone, Debug)]
pub struct DialogParts<'t, Id: WidgetId> {
    /// The title, strong, at the top of the card.
    pub title: &'t str,
    /// Where the title goes, beside the icon when there is one.
    pub title_at: Rect,
    /// The icon beside the title, in the kind's tone, when the dialog has one.
    pub icon: Option<IconMark<'t>>,
    /// Where the icon goes.
    pub icon_at: Rect,
    /// The whole canvas, which the shade covers.
    pub backdrop: Rect,
    /// The strip under the title for the app's body, the height it was given, or less when the
    /// card would not fit the screen. A taller body needs a [`ScrollArea`] of the app's own.
    pub body: Rect,
    /// The buttons, left to right, each as its own look. The last is the main one.
    pub buttons: Vec<Look<ButtonParts<'t>>>,
    /// The keyboard's fallback when nothing of the dialog has it: the last button, or what
    /// [`Look::keyboard_to`] names.
    keyboard: Option<Key<Id>>,
    /// Where this dialog's keys begin in the keyboard order, so [`Look::answer`] takes them out.
    first: usize,
    /// A click outside the card this frame, when the dialog dismisses on one.
    outside: bool,
}

impl<'t> Dialog<'t> {
    /// [`Self::look`] with the buttons named by a slice, as for [`Self::ask`].
    ///
    /// # Errors
    ///
    /// [`AureaError::ElementOperationFailed`](crate::AureaError) with no ids.
    pub fn look_ids<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        ids: &[Id],
        body_height: f32,
    ) -> AureaResult<Look<DialogParts<'t, Id>>> {
        let dialog = self.named(ids)?;
        Ok(dialog.look(ui, |i| ids[i.min(ids.len() - 1)], body_height))
    }

    /// Takes the input as [`Dialog::begin`] does and works out what it would draw, without
    /// drawing. `body_height` is the strip under the title that `parts.body` is: draw the body
    /// in it after this call, then [`Look::answer`] last, once the body has taken its input.
    ///
    /// The buttons take their input before the body, so the Tab order comes to them first, where
    /// `show_with` puts the body first.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{Dialog, DialogAnswer, TextField, Ui};
    /// # fn f(ui: &mut Ui<'_>, name: &mut String) -> aurea::AureaResult<DialogAnswer> {
    /// let dialog = Dialog::new("Name?")
    ///     .buttons(&["Cancel", "Save"])
    ///     .look_ids(ui, &[1, 2], 40.0)?;
    /// dialog.paint_default(ui)?;
    /// TextField::new(name).show(ui, 9, dialog.parts.body)?;
    /// Ok(dialog.answer(ui))
    /// # }
    /// ```
    pub fn look<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id_of: impl Fn(usize) -> Id,
        body_height: f32,
    ) -> Look<DialogParts<'t, Id>> {
        let id = id_of(0);
        let first = ui.state.order.len();
        ui.state.text_submitted = false;
        ui.state.text_cancelled = false;
        let mark = self.mark(&ui.theme.palette);
        let foot = Foot::new(ui, &self);
        let at = layout(ui, &foot, body_height, mark.is_some());
        let outside = ui
            .interact(id, BACKDROP, at.canvas, Sense::Hover, true)
            .clicked;
        ui.accessible_modal();
        let input = ui.interact(id, CARD, at.card, Sense::Hover, true);
        ui.accessible_dialog(id, CARD, self.kind.role(), self.title, self.message);
        ui.accessible_text(id, TITLE, at.title, self.title);

        let last = self.buttons.len().saturating_sub(1);
        let cells = foot.cells(ui, at.foot);
        let mut buttons = Vec::with_capacity(self.buttons.len());
        for (i, (button, cell)) in self.faces().zip(cells).enumerate().rev() {
            buttons.push(button.look(ui, id_of(i), cell));
        }
        buttons.reverse();

        Look {
            rect: at.card,
            state: Eased {
                enabled: 1.0,
                ..Eased::default()
            },
            held_at: None,
            response: Response::new(at.card, input),
            parts: DialogParts {
                title: self.title,
                title_at: at.title,
                icon: mark,
                icon_at: at.icon,
                backdrop: at.canvas,
                body: at.body,
                buttons,
                keyboard: (!self.buttons.is_empty()).then(|| Key::new(id_of(last), 0)),
                first,
                outside: self.dismiss_outside && outside,
            },
        }
    }
}

impl<Id: WidgetId> Look<DialogParts<'_, Id>> {
    /// The backdrop, the card, the title and the buttons, in the order [`Dialog::show_with`]
    /// draws them around its body.
    pub fn paint_default(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        self.paint_backdrop(ui)?;
        self.paint_card(ui)?;
        self.paint_title(ui)?;
        self.paint_buttons(ui)
    }

    /// The shade over the canvas.
    pub fn paint_backdrop(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        ui.fill(self.parts.backdrop, ui.theme.palette.shadow)
    }

    /// The card.
    pub fn paint_card(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        card(ui.theme).paint(ui, self.rect)
    }

    /// The icon, if any, and the title, strong, at the top of the card.
    pub fn paint_title(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        if let Some(icon) = self.parts.icon {
            Component::paint(&icon, ui, self.parts.icon_at)?;
        }
        Label::new(self.parts.title, ui.theme.palette.text)
            .strong()
            .paint(ui, self.parts.title_at)
    }

    /// The buttons, the last first, as [`Dialog::show_with`] draws them.
    pub fn paint_buttons(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        for button in self.parts.buttons.iter().rev() {
            button.paint_default(ui)?;
        }
        Ok(())
    }

    /// The widget that gets the keyboard when nothing of the dialog has it, in place of the last
    /// button. Pass one of the body's own widgets, drawn before [`Self::answer`].
    pub fn keyboard_to(mut self, id: Id, part: u16) -> Self {
        self.parts.keyboard = Some(Key::new(id, part));
        self
    }

    /// The answer, once the body has taken its input: the button clicked, Enter in a field, or
    /// Escape. An app that draws a card of its own sets [`Look::rect`] to it first: the wheel
    /// outside it goes to nothing under the dialog, and a click outside it is a click outside.
    /// It takes the keyboard back into the dialog when nothing of it has it, and clears this
    /// dialog's keys from the order.
    pub fn answer(&self, ui: &mut Ui<'_, Id>) -> DialogAnswer {
        let parts = &self.parts;
        let mut answer = DialogAnswer::Open;
        for (i, button) in parts.buttons.iter().enumerate().rev() {
            if button.response.clicked {
                answer = DialogAnswer::Button(i);
            }
        }
        let last = parts.buttons.len().saturating_sub(1);
        let on_top = ui.state.modal_on_top();
        if on_top && ui.state.text_submitted && !parts.buttons.is_empty() {
            answer = DialogAnswer::Button(last);
        }
        // over the card, set to the app's own if it draws one, the body had the wheel first, and
        // a click there is no click outside
        let over_card = ui.pointer().is_some_and(|at| self.rect.contains(at));
        if !over_card {
            let _ = ui.take_scroll_delta();
        }
        let cancelled = on_top && (ui.state.escaped || ui.state.text_cancelled);
        if cancelled || (parts.outside && !over_card) {
            answer = DialogAnswer::Dismissed;
        }
        // the keyboard stays here, not with what is under the dialog.
        ui.state.trap(parts.first, parts.keyboard);
        if answer != DialogAnswer::Open {
            ui.mark_changed();
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "ui-text-edit")]
    use crate::ui::TextArea;
    use crate::ui::TextField;
    use crate::ui::rig::Rig;

    use crate::ui::widget::button::Button;
    use crate::window::{KeyCode, WindowEvent};
    use std::cell::Cell;

    fn show(rig: &mut Rig) -> (DialogAnswer, bool) {
        rig.frame(|ui| {
            let under = Button::new("Under")
                .show(ui, 50, Rect::new(0.0, 0.0, 400.0, 300.0))
                .expect("draw")
                .clicked;
            let answer = Dialog::new("Sure?")
                .message("Really.")
                .buttons(&["No", "Yes"])
                .show(ui, |i| u8::try_from(i).unwrap_or(0))
                .expect("draw");
            (answer, under)
        })
    }

    #[test]
    fn a_click_answers_and_nothing_under_it_gets_one() {
        let mut rig = Rig::new((400, 300));
        let _ = show(&mut rig);
        rig.click(10, 10);
        assert_eq!(show(&mut rig), (DialogAnswer::Open, false));
        let _ = show(&mut rig);
        // the main button sits at the card's lower right.
        let at = Rect::new(0.0, 0.0, 400.0, 300.0).centered(380.0, 10.0);
        let mut seen = DialogAnswer::Open;
        for y in (150..240).step_by(6) {
            rig.click(at.right() - 30.0, y as f32);
            seen = show(&mut rig).0;
            if seen != DialogAnswer::Open {
                break;
            }
        }
        assert_eq!(seen, DialogAnswer::Button(1));
    }

    #[test]
    fn only_the_dialog_on_top_has_the_keyboard() {
        let mut rig = Rig::new((400, 300)).still();
        let show = |rig: &mut Rig| {
            rig.frame(|ui| {
                let ask = |ui: &mut Ui<'_, u8>, ids: [u8; 2]| {
                    Dialog::new("Sure?")
                        .buttons(&["No", "Yes"])
                        .ask(ui, &ids)
                        .expect("draw")
                };
                (ask(ui, [1, 2]), ask(ui, [3, 4]))
            })
        };
        let _ = show(&mut rig);
        let _ = show(&mut rig);
        assert_eq!(rig.state.focus, Some(Key::new(4, 0)));
        assert!(!rig.state.wants_frame(), "they do not take turns at it");
        rig.key(KeyCode::Tab);
        let _ = show(&mut rig);
        assert_eq!(rig.state.focus, Some(Key::new(3, 0)));
        rig.escape();
        let open = DialogAnswer::Open;
        assert_eq!(show(&mut rig), (open, DialogAnswer::Dismissed));
    }

    #[test]
    fn a_key_answers_one_dialog_when_their_number_changes() {
        use DialogAnswer::{Button as Picked, Dismissed, Open};
        let show = |rig: &mut Rig, top: bool| {
            rig.frame(|ui| {
                let ask = |ui: &mut Ui<'_, u8>, ids: [u8; 2]| {
                    Dialog::new("Sure?")
                        .buttons(&["No", "Yes"])
                        .ask(ui, &ids)
                        .expect("draw")
                };
                (ask(ui, [1, 2]), top.then(|| ask(ui, [3, 4])))
            })
        };
        let mut rig = Rig::new((400, 300)).still();
        rig.escape();
        assert_eq!(show(&mut rig, true), (Open, Some(Open)), "seen by nobody");

        let mut rig = Rig::new((400, 300)).still();
        let _ = show(&mut rig, false);
        rig.escape();
        assert_eq!(show(&mut rig, true), (Dismissed, Some(Open)));

        for (key, answer) in [(KeyCode::Escape, Dismissed), (KeyCode::Enter, Picked(1))] {
            let mut rig = Rig::new((400, 300)).still();
            let _ = show(&mut rig, true);
            let _ = show(&mut rig, true);
            rig.key(key);
            assert_eq!(show(&mut rig, false), (Open, None));
            assert!(rig.state.wants_frame());
            assert_eq!(show(&mut rig, false), (answer, None));
            assert_eq!(show(&mut rig, false), (Open, None), "once");
        }
    }

    #[test]
    fn escape_dismisses_and_enter_takes_the_main_button() {
        let mut rig = Rig::new((400, 300));
        let _ = show(&mut rig);
        let _ = show(&mut rig);
        rig.key(KeyCode::Escape);
        assert_eq!(show(&mut rig).0, DialogAnswer::Dismissed);
        rig.key(KeyCode::Enter);
        assert_eq!(show(&mut rig).0, DialogAnswer::Button(1));
    }

    fn ask(rig: &mut Rig, text: &mut String, strip: &Cell<Rect>) -> DialogAnswer {
        rig.frame(|ui| {
            Dialog::new("Name?")
                .buttons(&["Cancel", "Save"])
                .show_with(
                    ui,
                    |i| u8::try_from(i).unwrap_or(0),
                    40.0,
                    |ui, rect| {
                        strip.set(rect);
                        TextField::new(text).show(ui, 9, rect).map(drop)
                    },
                )
                .expect("dialog")
        })
    }

    #[test]
    fn a_field_in_the_body_keeps_the_focus_it_is_given() {
        let mut rig = Rig::new((400, 300));
        let mut text = String::new();
        let strip = Cell::new(Rect::default());
        let _ = ask(&mut rig, &mut text, &strip);
        assert_eq!(
            rig.state.focus,
            Some(Key::new(1, 0)),
            "buttons take it first"
        );
        let at = strip.get();
        rig.click(at.x + 20.0, at.y + at.height / 2.0);
        assert_eq!(ask(&mut rig, &mut text, &strip), DialogAnswer::Open);
        assert_eq!(rig.state.focus, Some(Key::new(9, 0)));
        assert_eq!(ask(&mut rig, &mut text, &strip), DialogAnswer::Open);
        assert_eq!(rig.state.focus, Some(Key::new(9, 0)));
    }

    fn over_a_field(
        rig: &mut Rig,
        under: &mut String,
        text: &mut String,
        strip: &Cell<Rect>,
    ) -> DialogAnswer {
        rig.frame(|ui| {
            TextField::new(under)
                .show(ui, 8, Rect::new(10.0, 10.0, 120.0, 30.0))
                .expect("under");
            Dialog::new("Name?")
                .buttons(&["Cancel", "Save"])
                .show_with(
                    ui,
                    |i| u8::try_from(i).unwrap_or(0),
                    40.0,
                    |ui, rect| {
                        strip.set(rect);
                        TextField::new(text).show(ui, 9, rect).map(drop)
                    },
                )
                .expect("dialog")
        })
    }

    fn typing(text: &str) -> WindowEvent {
        WindowEvent::TextInput { text: text.into() }
    }

    #[test]
    fn a_field_under_the_dialog_loses_the_keyboard() {
        let mut rig = Rig::new((400, 300));
        let (mut under, mut text) = (String::new(), String::new());
        let strip = Cell::new(Rect::default());
        rig.frame(|ui| {
            TextField::new(&mut under)
                .show(ui, 8, Rect::new(10.0, 10.0, 120.0, 30.0))
                .expect("under");
        });
        rig.click(20.0, 20.0);
        rig.frame(|ui| {
            TextField::new(&mut under)
                .show(ui, 8, Rect::new(10.0, 10.0, 120.0, 30.0))
                .expect("under");
        });
        assert_eq!(rig.state.focus, Some(Key::new(8, 0)));
        let _ = over_a_field(&mut rig, &mut under, &mut text, &strip);
        assert_eq!(rig.state.focus, Some(Key::new(1, 0)));
        rig.send(typing("x"));
        let _ = over_a_field(&mut rig, &mut under, &mut text, &strip);
        assert_eq!(under, "");
    }

    #[test]
    fn tab_stays_inside_the_dialog() {
        let mut rig = Rig::new((400, 300));
        let (mut under, mut text) = (String::new(), String::new());
        let strip = Cell::new(Rect::default());
        let _ = over_a_field(&mut rig, &mut under, &mut text, &strip);
        for _ in 0..7 {
            rig.key(KeyCode::Tab);
            let _ = over_a_field(&mut rig, &mut under, &mut text, &strip);
            let focus = rig.state.focus.expect("focus");
            assert_ne!(focus, Key::new(8, 0), "tab reached the field under");
        }
    }

    #[test]
    fn escape_in_a_body_field_dismisses_in_one_press() {
        let mut rig = Rig::new((400, 300));
        let mut text = String::new();
        let strip = Cell::new(Rect::default());
        let _ = ask(&mut rig, &mut text, &strip);
        let at = strip.get();
        rig.click(at.x + 20.0, at.y + at.height / 2.0);
        let _ = ask(&mut rig, &mut text, &strip);
        rig.key(KeyCode::Escape);
        assert_eq!(ask(&mut rig, &mut text, &strip), DialogAnswer::Dismissed);
    }

    #[test]
    fn enter_in_a_body_field_takes_the_main_button_with_the_text() {
        let mut rig = Rig::new((400, 300));
        let mut text = String::new();
        let strip = Cell::new(Rect::default());
        let _ = ask(&mut rig, &mut text, &strip);
        let at = strip.get();
        rig.click(at.x + 20.0, at.y + at.height / 2.0);
        let _ = ask(&mut rig, &mut text, &strip);
        rig.send(typing("a"));
        rig.key(KeyCode::Enter);
        assert_eq!(ask(&mut rig, &mut text, &strip), DialogAnswer::Button(1));
        assert_eq!(text, "a");
    }

    #[test]
    #[cfg(feature = "ui-text-edit")]
    fn enter_in_a_text_area_body_stays_a_new_line() {
        let mut rig = Rig::new((400, 300));
        let mut text = String::new();
        let strip = Cell::new(Rect::default());
        let draw = |rig: &mut Rig, text: &mut String| {
            rig.frame(|ui| {
                Dialog::new("Note")
                    .buttons(&["Cancel", "Save"])
                    .show_with(
                        ui,
                        |i| u8::try_from(i).unwrap_or(0),
                        60.0,
                        |ui, rect| {
                            strip.set(rect);
                            TextArea::new(text).show(ui, 9, rect).map(drop)
                        },
                    )
                    .expect("dialog")
            })
        };
        let _ = draw(&mut rig, &mut text);
        let at = strip.get();
        rig.click(at.x + 20.0, at.y + at.height / 2.0);
        let _ = draw(&mut rig, &mut text);
        rig.key(KeyCode::Enter);
        assert_eq!(draw(&mut rig, &mut text), DialogAnswer::Open);
        assert_eq!(text, "\n");
    }

    #[test]
    fn an_own_editor_answers_enter_and_escape_as_a_field_does() {
        for (key, want) in [
            (KeyCode::Enter, DialogAnswer::Button(1)),
            (KeyCode::Escape, DialogAnswer::Dismissed),
        ] {
            let mut rig = Rig::new((400, 300));
            let draw = |rig: &mut Rig| {
                rig.frame(|ui| {
                    let dialog = Dialog::new("Name")
                        .buttons(&["Cancel", "Save"])
                        .look(ui, |i| u8::try_from(i).unwrap_or(0), 30.0)
                        .keyboard_to(9, 0);
                    ui.interact(9, 0, dialog.parts.body, Sense::Typing, true);
                    let keys: Vec<_> = ui.keys().collect();
                    for (key, _) in keys {
                        match key {
                            KeyCode::Enter => ui.submit_text(),
                            KeyCode::Escape => ui.cancel_text(),
                            _ => {}
                        }
                    }
                    dialog.answer(ui)
                })
            };
            let _ = draw(&mut rig);
            let _ = draw(&mut rig);
            rig.key(key);
            assert_eq!(draw(&mut rig), want, "{key:?}");
        }
    }

    #[test]
    fn a_tall_body_is_cut_to_fit_and_the_buttons_stay_on_the_canvas() {
        let mut rig = Rig::new((400, 300));
        let parts = rig.frame(|ui| {
            let dialog = Dialog::new("Long")
                .kind(DialogKind::Warning)
                .buttons(&["No", "Yes"])
                .look(ui, |i| u8::try_from(i).unwrap_or(0), 1000.0);
            (dialog.rect, dialog.parts.body, dialog.parts.buttons[1].rect)
        });
        let (card, body, yes) = parts;
        assert!(body.height < 1000.0, "the body is cut short");
        assert!(card.y >= MARGIN - 0.5 && card.bottom() <= 300.0 - MARGIN + 0.5);
        assert!(yes.bottom() <= card.bottom() && yes.y > body.bottom());
    }

    #[test]
    fn a_long_message_scrolls_and_the_buttons_still_answer() {
        let mut rig = Rig::new((400, 300));
        let long = "a long line of text that wraps and wraps again. ".repeat(40);
        let show_long = |rig: &mut Rig| {
            rig.frame(|ui| {
                Dialog::new("Terms")
                    .message(&long)
                    .buttons(&["No", "Yes"])
                    .show(ui, |i| u8::try_from(i).unwrap_or(0))
                    .expect("draw")
            })
        };
        assert_eq!(show_long(&mut rig), DialogAnswer::Open);
        let yes = rig.frame(|ui| {
            Dialog::new("Terms")
                .buttons(&["No", "Yes"])
                .look(ui, |i| u8::try_from(i).unwrap_or(0), 1000.0)
                .parts
                .buttons[1]
                .rect
        });
        rig.click(yes.center().x, yes.center().y);
        assert_eq!(show_long(&mut rig), DialogAnswer::Button(1));
    }

    #[test]
    fn the_wheel_over_a_long_message_scrolls_it() {
        let mut rig = Rig::new((400, 300)).still();
        let long = "a long line of text that wraps and wraps again. ".repeat(40);
        let show_long = |rig: &mut Rig| {
            rig.frame(|ui| {
                let answer = Dialog::new("Terms")
                    .message(&long)
                    .buttons(&["No", "Yes"])
                    .ask(ui, &[0, 1])
                    .expect("draw");
                (answer, ui.animated(0, MESSAGE, SCROLL).unwrap_or(0.0))
            })
        };
        assert_eq!(show_long(&mut rig), (DialogAnswer::Open, 0.0));
        rig.wheel(200.0, 150.0, 0.0, -3.0);
        let (answer, offset) = show_long(&mut rig);
        assert_eq!(answer, DialogAnswer::Open);
        assert!(offset > 0.0, "the wheel over the message moves it");
    }

    #[test]
    fn a_body_taller_than_its_strip_scrolls() {
        let mut rig = Rig::new((400, 300)).still();
        let show_tall = |rig: &mut Rig| {
            rig.frame(|ui| {
                let dialog = Dialog::new("Settings").buttons(&["Cancel", "Save"]);
                let body = dialog.begin(ui, &[0, 1], 600.0).expect("draw");
                let at = body.content();
                (at, body.end().expect("draw"))
            })
        };
        let (at, _) = show_tall(&mut rig);
        assert_eq!(at.height, 600.0);
        rig.wheel(200.0, 150.0, 0.0, -1.0);
        let _ = show_tall(&mut rig);
        assert!(show_tall(&mut rig).0.y < at.y);
        rig.key(KeyCode::Escape);
        assert_eq!(show_tall(&mut rig).1, DialogAnswer::Dismissed);
    }

    #[test]
    fn the_body_width_is_told_before_it_begins() {
        let mut rig = Rig::new((900, 300));
        let labels = [
            "Cancel",
            "Save a copy elsewhere",
            "Save and close all",
            "Save and go on",
        ];
        rig.frame(|ui| {
            let dialog = Dialog::new("Name?").buttons(&labels);
            let width = dialog.body_width(ui);
            let body = dialog.begin(ui, &[0, 1, 2, 3], 40.0).expect("draw");
            assert_eq!(body.content().width, width);
            assert!(width > WIDTH, "the buttons widen it");
        });
    }

    fn show_outside(rig: &mut Rig, dismiss: bool) -> DialogAnswer {
        rig.frame(|ui| {
            Dialog::new("Sure?")
                .message("Really.")
                .buttons(&["No", "Yes"])
                .dismiss_on_click_outside(dismiss)
                .show(ui, |i| u8::try_from(i).unwrap_or(0))
                .expect("draw")
        })
    }

    #[test]
    fn a_click_outside_dismisses_only_when_asked() {
        let mut rig = Rig::new((400, 300));
        let _ = show_outside(&mut rig, false);
        rig.click(10, 10);
        assert_eq!(show_outside(&mut rig, false), DialogAnswer::Open);

        let mut rig = Rig::new((400, 300));
        let _ = show_outside(&mut rig, true);
        rig.click(200, 150);
        assert_eq!(
            show_outside(&mut rig, true),
            DialogAnswer::Open,
            "a click on the card stays"
        );
        rig.click(10, 10);
        assert_eq!(show_outside(&mut rig, true), DialogAnswer::Dismissed);
    }

    #[test]
    fn a_click_outside_dismisses_a_look_when_asked() {
        let mut rig = Rig::new((400, 300));
        let draw = |rig: &mut Rig| {
            rig.frame(|ui| {
                Dialog::new("Sure?")
                    .buttons(&["No", "Yes"])
                    .dismiss_on_click_outside(true)
                    .look(ui, |i| u8::try_from(i).unwrap_or(0), 0.0)
                    .answer(ui)
            })
        };
        let _ = draw(&mut rig);
        rig.click(10, 10);
        assert_eq!(draw(&mut rig), DialogAnswer::Dismissed);
    }

    /// A dialog whose body is one button, id 9. With `keyboard`, the body button takes
    /// `keyboard_to`.
    fn list_dialog(rig: &mut Rig, keyboard: bool) -> DialogAnswer {
        rig.frame(|ui| {
            let dialog = Dialog::new("Open recent")
                .buttons(&["Cancel", "Open"])
                .look(ui, |i| u8::try_from(i).unwrap_or(0), 60.0);
            Button::new("File 1")
                .show(ui, 9, dialog.parts.body)
                .expect("body");
            let dialog = if keyboard {
                dialog.keyboard_to(9, 0)
            } else {
                dialog
            };
            dialog.answer(ui)
        })
    }

    #[test]
    fn keyboard_to_gives_the_keyboard_to_a_body_widget() {
        let mut rig = Rig::new((400, 300));
        let _ = list_dialog(&mut rig, false);
        assert_eq!(rig.state.focus, Some(Key::new(1, 0)), "the last button");

        let mut rig = Rig::new((400, 300));
        let _ = list_dialog(&mut rig, true);
        assert_eq!(rig.state.focus, Some(Key::new(9, 0)), "the body's widget");
    }

    #[test]
    fn escape_returns_the_keyboard_to_the_body_widget() {
        let mut rig = Rig::new((400, 300));
        let _ = list_dialog(&mut rig, true);
        rig.key(KeyCode::Escape);
        assert_eq!(list_dialog(&mut rig, true), DialogAnswer::Dismissed);
        assert_eq!(rig.state.focus, Some(Key::new(9, 0)));
    }

    #[test]
    fn escape_dismisses_a_dialog_with_no_buttons_and_nothing_focused() {
        let mut rig = Rig::new((400, 300));
        let note = |rig: &mut Rig| {
            rig.frame(|ui| {
                Dialog::new("Note")
                    .buttons(&[])
                    .show(ui, |i| u8::try_from(i).unwrap_or(0))
                    .expect("draw")
            })
        };
        assert_eq!(note(&mut rig), DialogAnswer::Open);
        assert_eq!(rig.state.focus, None);
        rig.key(KeyCode::Escape);
        assert_eq!(note(&mut rig), DialogAnswer::Dismissed);
    }
}
