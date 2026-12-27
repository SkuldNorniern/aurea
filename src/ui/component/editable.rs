//! One line of editable text: the inside of a text field, without its box.

use aurea_foundation::opaque_debug;
use std::mem;

use crate::AureaResult;
use crate::clock;
use crate::input::keymap::Chord;
use crate::render::{Color, Font, Paint, PaintStyle, Point, Rect, shape_text};
use crate::ui::accessibility::edit_value;
use crate::ui::clipboard;
use crate::ui::frame::{Align, Ui, baseline_in, fill};
use crate::ui::state::{Interaction, Key, Typed, WidgetId, caret_on};
use crate::ui::text_edit::{Direction, Rules, Step, TextEdit};
use crate::ui::theme::Palette;
use crate::ui::widget::beside::Nav;
use crate::ui::widget::popup::MenuItem;
use crate::window::{KeyCode, Modifiers};

const MASK: char = '\u{2022}';

/// What editing did this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextOutcome {
    /// Text changed this frame.
    pub changed: bool,
    /// Enter was pressed.
    pub submitted: bool,
    /// Escape was pressed; the keyboard has been let go.
    pub cancelled: bool,
    /// Editing began this frame.
    pub editing_started: bool,
    /// Focus left this frame.
    pub focus_lost: bool,
    /// Text was committed this frame.
    pub committed: bool,
    /// Characters the length limit turned away this frame.
    pub refused: usize,
}

#[derive(Debug, Default)]
pub(crate) struct EditingSession {
    focused: bool,
    dirty: bool,
}

impl TextOutcome {
    pub(crate) fn lifecycle<Id: WidgetId>(
        &mut self,
        ui: &mut Ui<'_, Id>,
        key: Key<Id>,
        input: Interaction,
        text: &mut String,
        rules: Rules<'_>,
        commit_on_blur: bool,
    ) {
        ui.state.text_submitted |= self.submitted;
        ui.state.text_cancelled |= self.cancelled;
        let targeted = input.enabled && ui.state.typed_targets.contains(&Some(key));
        let focused = input.focused && ui.state.focus == Some(key);
        let session = ui.state.editing.entry(key).or_default();
        self.editing_started = !session.focused && (focused || targeted);
        self.focus_lost = (session.focused || self.editing_started) && !focused;
        let mut finished = None;
        if self.focus_lost {
            // as a click does: typed in, and the input method told to drop its copy
            let edit = if ui.state.edit_for == Some(key) {
                Some(&mut ui.state.edit)
            } else {
                ui.state.edits.get_mut(&key)
            };
            if let Some(edit) = edit
                && !edit.preedit().is_empty()
            {
                finished = Some(edit.preedit().to_owned());
                self.changed |= edit.commit_composition(text, rules);
            }
        }
        session.dirty |= self.changed;
        self.committed = !self.cancelled
            && input.enabled
            && (self.submitted || (commit_on_blur && self.focus_lost && session.dirty));
        if self.submitted || self.cancelled || self.focus_lost {
            session.dirty = false;
        }
        session.focused = focused;
        if let Some(composed) = finished {
            ui.mark_changed();
            ui.state.finish_composition(&composed);
        }
    }
}

/// Editable text over a rect: typing, the caret and selection, clipboard, undo and input methods,
/// scrolled to keep the caret in sight.
///
/// ```rust,no_run
/// # use aurea::ui::{EditableText, Sense, Ui};
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let mut name = String::from("Eira");
/// let rect = aurea::Rect::new(20.0, 20.0, 200.0, 30.0);
/// let input = ui.interact(1, 0, rect, Sense::Text, true);
/// let outcome = EditableText::new(&mut name)
///     .placeholder("Name")
///     .show(ui, (1, 0), rect, input)?;
/// if outcome.submitted {
///     println!("name: {name}");
/// }
/// # Ok(())
/// # }
/// ```
#[must_use = "a widget does nothing until it is shown"]
pub struct EditableText<'v> {
    text: &'v mut String,
    placeholder: &'v str,
    password: bool,
    latin_input: bool,
    rules: Rules<'v>,
    commit_on_blur: bool,
    pass_vertical_keys: bool,
    select_all_on_focus: bool,
    caret: bool,
    context_menu: bool,
    menu_rows: &'v [EditRow],
    text_color: Option<Color>,
    font: Option<&'v Font>,
    nav: Option<&'v mut Nav>,
}

impl<'v> EditableText<'v> {
    /// Editing `text` with no placeholder or rules.
    pub fn new(text: &'v mut String) -> Self {
        Self {
            text,
            placeholder: "",
            password: false,
            latin_input: true,
            rules: Rules::default(),
            commit_on_blur: false,
            pass_vertical_keys: false,
            select_all_on_focus: false,
            caret: true,
            context_menu: false,
            menu_rows: &EditRow::ALL,
            text_color: None,
            font: None,
            nav: None,
        }
    }

    /// Draws and measures the text in `font` instead of the theme's.
    pub fn font(mut self, font: &'v Font) -> Self {
        self.font = Some(font);
        self
    }

    /// Shown, faint, while the text is empty.
    pub fn placeholder(mut self, placeholder: &'v str) -> Self {
        self.placeholder = placeholder;
        self
    }

    /// A dot for each character, and nothing copied out.
    pub fn password(mut self, password: bool) -> Self {
        self.password = password;
        self
    }

    /// Whether a password takes only Latin input sources; see
    /// [`TextField::latin_input`](crate::ui::TextField::latin_input).
    pub fn latin_input(mut self, latin: bool) -> Self {
        self.latin_input = latin;
        self
    }

    /// What may be typed or pasted in.
    pub fn rules(mut self, rules: Rules<'v>) -> Self {
        self.rules = rules;
        self
    }

    /// Commit dirty text when focus leaves, unless editing was cancelled.
    pub fn commit_on_blur(mut self, commit: bool) -> Self {
        self.commit_on_blur = commit;
        self
    }

    /// Leaves Up, Down, PageUp and PageDown unused, so the app can read them.
    pub fn pass_vertical_keys(mut self, pass: bool) -> Self {
        self.pass_vertical_keys = pass;
        self
    }

    /// Selects everything when focus starts editing.
    pub fn select_all_on_focus(mut self, select: bool) -> Self {
        self.select_all_on_focus = select;
        self
    }

    /// Whether the caret shows. Selectable text that reads as a label may leave it out.
    pub fn caret(mut self, shown: bool) -> Self {
        self.caret = shown;
        self
    }

    /// Opens Undo, Cut, Copy, Paste, Delete and Select All on a secondary press.
    pub fn context_menu(mut self, menu: bool) -> Self {
        self.context_menu = menu;
        self
    }

    /// Shows only `rows` in the context menu, in that order. Turns the menu on.
    pub fn context_menu_rows(mut self, rows: &'v [EditRow]) -> Self {
        self.context_menu = true;
        self.menu_rows = rows;
        self
    }

    /// Sets the rows without turning the menu on.
    pub(crate) fn menu_rows(mut self, rows: &'v [EditRow]) -> Self {
        self.menu_rows = rows;
        self
    }

    /// Draws the text in `color`, not the theme's.
    pub fn text_color(mut self, color: Color) -> Self {
        self.text_color = Some(color);
        self
    }

    /// Lets a suggestion list take Up, Down, Enter and Escape before the text does.
    pub(crate) fn nav(mut self, nav: Option<&'v mut Nav>) -> Self {
        self.nav = nav;
        self
    }

    /// Draws the text in `rect` and applies this frame's typing.
    pub fn show<Id: WidgetId>(
        mut self,
        ui: &mut Ui<'_, Id>,
        (id, part): (Id, u16),
        rect: Rect,
        input: Interaction,
    ) -> AureaResult<TextOutcome> {
        let key = Key::new(id, part);
        let mut outcome = TextOutcome::default();
        if self.context_menu
            && input.enabled
            && let Some((at, pointer)) = menu_request(ui, key, rect)
        {
            self.take_over(ui, key);
            if pointer {
                let origin = rect.x - ui.state.edit.scroll;
                let fonts = ui.fonts();
                let font = self.font.unwrap_or(&fonts.text);
                let index = self.index_at(ui, font, at.x - origin);
                caret_for_menu(&mut ui.state.edit, self.text, index);
            }
            let flags = EditFlags::of(&ui.state.edit, self.text, self.rules);
            open_edit_menu(
                ui,
                key,
                at,
                flags,
                self.rules,
                self.password,
                self.menu_rows,
            );
        }
        if input.enabled && (input.focused || ui.state.typed_targets.contains(&Some(key))) {
            let gained = input.focused && !ui.state.editing.get(&key).is_some_and(|s| s.focused);
            let to_end = ui.state.caret_end == Some(key);
            self.take_over(ui, key);
            if gained && self.select_all_on_focus && !to_end {
                ui.state.edit.select_all(self.text);
            }
            let mut typed = self.type_in(ui, key);
            if self.context_menu
                && let Some(picked) = edit_menu_pick(ui, id)
            {
                let clip = &mut SystemClipboard {
                    enabled: !self.password,
                };
                typed.merge(apply(
                    &mut ui.state.edit,
                    self.text,
                    &picked,
                    self.rules,
                    clip,
                ));
            }
            outcome = TextOutcome {
                changed: typed.changed,
                submitted: typed.submitted,
                cancelled: typed.cancelled,
                refused: ui.state.edit.take_refused(),
                ..TextOutcome::default()
            };
            if typed.cancelled && input.focused {
                ui.clear_focus();
            }
            if (input.focused && self.point(ui, key, rect, input.held)) || typed.moved {
                ui.state.blink_from = clock::now();
            }
            if typed.changed {
                ui.mark_changed();
            }
        }
        outcome.lifecycle(
            ui,
            key,
            input,
            &mut *self.text,
            self.rules,
            self.commit_on_blur,
        );
        self.draw(ui, rect, input.focused && !outcome.cancelled, input.enabled)?;
        Ok(outcome)
    }

    /// [`Self::start_editing`] on one line, which showed its start until now.
    fn take_over<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, key: Key<Id>) {
        self.start_editing(ui, key, true);
        if !ui.state.editing.get(&key).is_some_and(|s| s.focused) {
            ui.state.edit.scroll = 0.0;
        }
    }

    /// With `selects`, the keyboard getting here selects all. Else the caret stays where it was.
    pub(crate) fn start_editing<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        key: Key<Id>,
        selects: bool,
    ) {
        let state = &mut *ui.state;
        if state.edit_for != Some(key) {
            if let Some(previous) = state.edit_for.take() {
                state.edits.insert(previous, mem::take(&mut state.edit));
            }
            let cached = state.edits.remove(&key);
            let fresh = cached.is_none();
            state.edit = cached.unwrap_or_default();
            if selects && state.focus_visible && state.focus == Some(key) {
                state.edit.select_all(self.text);
            } else if fresh {
                state.edit.set_caret(self.text, self.text.len(), false);
            }
            state.edit_for = Some(key);
            state.blink_from = clock::now();
        }
        if state.caret_end == Some(key) {
            state.caret_end = None;
            state.edit.set_caret(self.text, self.text.len(), false);
        }
        state.edit.clamp(self.text);
    }

    fn type_in<Id: WidgetId>(&mut self, ui: &mut Ui<'_, Id>, key: Key<Id>) -> Typing {
        let accessible = ui.accessibility_actions(key.id, key.part);
        let state = &mut *ui.state;
        let mut typing = Typing::default();
        typing.merge(edit_value(
            &mut state.edit,
            self.text,
            self.rules,
            accessible,
        ));
        let mut clipboard = SystemClipboard {
            enabled: !self.password,
        };
        for (typed, target) in state.typed.iter().zip(&state.typed_targets) {
            if *target != Some(key) {
                continue;
            }
            if let Some(nav) = &mut self.nav
                && let Typed::Key(code, mods) = typed
                && nav.key(*code, *mods)
            {
                continue;
            }
            if self.pass_vertical_keys
                && let Typed::Key(
                    KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown,
                    _,
                ) = typed
            {
                continue;
            }
            typing.merge(apply(
                &mut state.edit,
                self.text,
                typed,
                self.rules,
                &mut clipboard,
            ));
        }
        typing
    }

    fn point<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        key: Key<Id>,
        rect: Rect,
        held: bool,
    ) -> bool {
        let fonts = ui.fonts();
        let font = self.font.unwrap_or(&fonts.text);
        let origin = rect.x - ui.state.edit.scroll;
        if let Some(press) = ui.state.press.filter(|press| press.key == key) {
            let at = self.index_at(ui, font, press.at.x - origin);
            ui.state
                .edit
                .press(self.text, at, press.clicks, press.modifiers.shift);
        }
        let mut moved = ui.state.press.is_some_and(|press| press.key == key);
        if held && let Some(pointer) = ui.dragged_to() {
            let at = self.index_at(ui, font, pointer.x - origin);
            moved |= ui.state.edit.drag(self.text, at);
        }
        moved
    }

    fn index_at<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, font: &Font, x: f32) -> usize {
        let mut shown = mem::take(&mut ui.state.scratch);
        self.shown_into(&mut shown);
        let at = shape_text(&shown, font).map_or(0, |shaped| shaped.hit(x));
        let count = shown[..at].chars().count();
        ui.state.scratch = shown;
        self.text
            .char_indices()
            .nth(count)
            .map_or(self.text.len(), |(i, _)| i)
    }

    fn shown_into(&self, out: &mut String) {
        out.clear();
        if self.password {
            out.extend(self.text.chars().map(|_| MASK));
        } else {
            out.push_str(self.text);
        }
    }

    fn shown_offset(&self, at: usize) -> usize {
        if self.password {
            self.text[..at].chars().count() * MASK.len_utf8()
        } else {
            at
        }
    }

    fn draw<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        rect: Rect,
        editing: bool,
        enabled: bool,
    ) -> AureaResult<()> {
        let fonts = ui.fonts();
        let font = self.font.unwrap_or(&fonts.text);
        let fade = if enabled {
            1.0
        } else {
            ui.theme.disabled_alpha
        };
        let mut shown = mem::take(&mut ui.state.probe);
        self.shown_into(&mut shown);
        let caret = if editing && !ui.state.edit.preedit().is_empty() {
            self.shown_offset(ui.state.edit.selection().start)
        } else if editing {
            self.shown_offset(ui.state.edit.caret())
        } else {
            0
        };
        // a password keeps the input method out, empty or not
        ui.state.ime_secure |= editing && self.password;
        ui.state.ime_latin |= editing && self.latin_input;
        ui.state.ime_read_only |= editing && self.rules.read_only;
        if editing && !self.password && !self.rules.read_only {
            ui.state.ime_text.set(self.text, ui.state.edit.selection());
        }
        let preedit = if editing {
            ui.state.edit.preedit().to_string()
        } else {
            String::new()
        };
        let empty = shown.is_empty() && preedit.is_empty();
        let result = if empty {
            let faint = ui.theme.palette.faint.fade(fade);
            ui.text_clipped(self.placeholder, rect, font, faint, Align::Start)
                .and_then(|_| {
                    if editing {
                        caret_at(ui, rect, font, rect.x, self.caret)
                    } else {
                        Ok(())
                    }
                })
        } else {
            self.draw_text(ui, rect, font, (&shown, caret, &preedit), (editing, fade))
        };
        ui.state.probe = shown;
        result
    }

    fn draw_text<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        rect: Rect,
        font: &Font,
        (shown, caret, preedit): (&str, usize, &str),
        (editing, fade): (bool, f32),
    ) -> AureaResult<()> {
        let mut p = ui.theme.palette;
        if let Some(color) = self.text_color {
            p.text = color;
        }
        let in_preedit = ui.state.edit.preedit_caret().unwrap_or(preedit.len());
        let after_start = if preedit.is_empty() {
            caret
        } else {
            self.shown_offset(ui.state.edit.selection().end)
        };
        let mut line = mem::take(&mut ui.state.scratch);
        line.clear();
        line.push_str(&shown[..caret]);
        line.push_str(preedit);
        line.push_str(&shown[after_start..]);
        let result = self.draw_line(
            ui,
            rect,
            font,
            (&line, caret, preedit.len(), in_preedit),
            (editing, fade, p),
        );
        ui.state.scratch = line;
        result
    }

    fn draw_line<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        rect: Rect,
        font: &Font,
        (line, caret, preedit, in_preedit): (&str, usize, usize, usize),
        (editing, fade, p): (bool, f32, Palette),
    ) -> AureaResult<()> {
        let shaped = shape_text(line, font)?;
        let caret_x = shaped.caret_x(caret + in_preedit);
        let total = shaped.width;
        // the edit is another field's when this one has no keyboard: it shows its start
        let mut scroll = 0.0;
        if editing {
            scroll = keep_in_sight(ui.state.edit.scroll, caret_x, total, rect.width);
            if scroll != ui.state.edit.scroll && ui.state.active.is_some() {
                // the text moved under a held pointer: the selection follows next frame
                ui.mark_changed();
            }
            ui.state.edit.scroll = scroll;
        }
        let x0 = rect.x - scroll;

        ui.ctx.save()?;
        ui.ctx.clip_rect(Rect::new(
            rect.x - 1.0,
            rect.y,
            rect.width + 2.0,
            rect.height,
        ))?;
        if editing && ui.state.edit.has_selection() && preedit == 0 {
            let sel = ui.state.edit.selection();
            let (a, b) = (self.shown_offset(sel.start), self.shown_offset(sel.end));
            let h = font.size * 1.35;
            for (l, r) in shaped.selection_spans(a..b) {
                let band = Rect::new(x0 + l, rect.y + (rect.height - h) / 2.0, r - l, h);
                ui.round(band, 3.0, p.selection)?;
            }
        }
        let color = p.text.fade(fade);
        let m = ui.measure(line, font);
        let baseline = baseline_in(rect, &m, font);
        let paint = fill(color);
        ui.ctx
            .draw_text_with_font(line, Point::new(x0, baseline), font, &paint)?;
        let underline = Paint::new().color(color).style(PaintStyle::Fill);
        for (l, r) in shaped.selection_spans(caret..caret + preedit) {
            let under = Rect::new(x0 + l, baseline + 2.0, r - l, 1.0);
            ui.ctx.draw_rect(under, &underline)?;
        }
        if editing {
            caret_at(ui, rect, font, x0 + caret_x, self.caret)?;
        }
        ui.ctx.restore()
    }
}

fn caret_at<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    rect: Rect,
    font: &Font,
    x: f32,
    shown: bool,
) -> AureaResult<()> {
    let h = font.size * 1.3;
    let bar = Rect::new(x.round() - 0.5, rect.y + (rect.height - h) / 2.0, 1.5, h);
    ui.state.ime_area = Some(bar);
    let on = shown && caret_on(ui.theme.caret_blink, clock::since(ui.state.blink_from));
    if !on || (ui.state.edit.has_selection() && ui.state.edit.preedit().is_empty()) {
        return Ok(());
    }
    ui.fill(bar, ui.theme.palette.accent)
}

fn keep_in_sight(scroll: f32, caret: f32, total: f32, width: f32) -> f32 {
    let margin = 2.0;
    let mut scroll = scroll;
    if caret - scroll > width - margin {
        scroll = caret - width + margin;
    }
    if caret - scroll < 0.0 {
        scroll = caret;
    }
    scroll.min((total - width + margin).max(0.0)).max(0.0)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Typing {
    pub(crate) changed: bool,
    pub(crate) moved: bool,
    pub(crate) submitted: bool,
    pub(crate) cancelled: bool,
    pub(crate) refused: usize,
}

impl Typing {
    pub(crate) fn merge(&mut self, other: Self) {
        self.refused += other.refused;
        self.changed |= other.changed;
        self.moved |= other.moved;
        self.submitted |= other.submitted;
        self.cancelled |= other.cancelled;
    }

    fn changed(changed: bool) -> Self {
        Self {
            changed,
            moved: true,
            ..Self::default()
        }
    }

    fn moved() -> Self {
        Self {
            moved: true,
            ..Self::default()
        }
    }
}

pub(crate) trait Clipboard {
    /// Whether text may leave: not from a password.
    fn can_copy(&self) -> bool;
    fn get(&mut self) -> Option<String>;
    fn set(&mut self, text: &str);
}

pub(crate) struct SystemClipboard {
    pub(crate) enabled: bool,
}

// Without `clipboard` nothing is copied, and reads come back empty.
impl Clipboard for SystemClipboard {
    fn can_copy(&self) -> bool {
        clipboard::built() && self.enabled
    }

    fn get(&mut self) -> Option<String> {
        clipboard::text()
    }

    fn set(&mut self, text: &str) {
        clipboard::set_text(text);
    }
}

/// The words on the rows of the edit menu of a text field, for the whole UI; set with
/// [`Ui::set_edit_menu_labels`]. English by default.
///
/// ```
/// use aurea::ui::EditMenuLabels;
///
/// let labels = EditMenuLabels::new().cut("잘라내기").copy("복사");
/// assert_eq!(labels.cut, "잘라내기");
/// assert_eq!(labels.paste, "Paste");
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct EditMenuLabels {
    /// Undo.
    pub undo: String,
    /// Redo.
    pub redo: String,
    /// Cut.
    pub cut: String,
    /// Copy.
    pub copy: String,
    /// Paste.
    pub paste: String,
    /// Delete.
    pub delete: String,
    /// Select all.
    pub select_all: String,
}

impl Default for EditMenuLabels {
    fn default() -> Self {
        Self {
            undo: "Undo".into(),
            redo: "Redo".into(),
            cut: "Cut".into(),
            copy: "Copy".into(),
            paste: "Paste".into(),
            delete: "Delete".into(),
            select_all: "Select All".into(),
        }
    }
}

impl EditMenuLabels {
    /// The English labels.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the Undo label.
    #[must_use]
    pub fn undo(mut self, label: impl Into<String>) -> Self {
        self.undo = label.into();
        self
    }

    /// Sets the Redo label.
    #[must_use]
    pub fn redo(mut self, label: impl Into<String>) -> Self {
        self.redo = label.into();
        self
    }

    /// Sets the Cut label.
    #[must_use]
    pub fn cut(mut self, label: impl Into<String>) -> Self {
        self.cut = label.into();
        self
    }

    /// Sets the Copy label.
    #[must_use]
    pub fn copy(mut self, label: impl Into<String>) -> Self {
        self.copy = label.into();
        self
    }

    /// Sets the Paste label.
    #[must_use]
    pub fn paste(mut self, label: impl Into<String>) -> Self {
        self.paste = label.into();
        self
    }

    /// Sets the Delete label.
    #[must_use]
    pub fn delete(mut self, label: impl Into<String>) -> Self {
        self.delete = label.into();
        self
    }

    /// Sets the Select All label.
    #[must_use]
    pub fn select_all(mut self, label: impl Into<String>) -> Self {
        self.select_all = label.into();
        self
    }

    fn row(&self, tag: usize) -> &str {
        match tag {
            0 => &self.undo,
            1 => &self.redo,
            2 => &self.cut,
            3 => &self.copy,
            4 => &self.paste,
            5 => &self.delete,
            _ => &self.select_all,
        }
    }
}

impl<Id: WidgetId> Ui<'_, Id> {
    /// The words on the edit menu of every text field from now on.
    pub fn set_edit_menu_labels(&mut self, labels: EditMenuLabels) {
        self.state.edit_labels = labels;
    }
}

/// The edit menu's rows, each as the chord that does the same by key.
const MENU: [Chord; 7] = [
    Chord::UNDO,
    Chord::REDO,
    Chord::command(KeyCode::X),
    Chord::command(KeyCode::C),
    Chord::command(KeyCode::V),
    Chord::DELETE,
    Chord::SELECT_ALL,
];

/// A row of a field's edit menu, for [`EditableText::context_menu_rows`] and the text widgets'
/// `context_menu_rows`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum EditRow {
    /// Undo.
    Undo,
    /// Redo.
    Redo,
    /// Cut.
    Cut,
    /// Copy.
    Copy,
    /// Paste. Grey with no text on the clipboard, or no room for any.
    Paste,
    /// Removes the selection.
    Delete,
    /// Select all. Grey when all is selected, or there is no text.
    SelectAll,
}

impl EditRow {
    /// Every row, in the order of the full menu.
    pub const ALL: [Self; 7] = [
        Self::Undo,
        Self::Redo,
        Self::Cut,
        Self::Copy,
        Self::Paste,
        Self::Delete,
        Self::SelectAll,
    ];

    /// The row's place in the full menu, which its pick is told by.
    fn tag(self) -> usize {
        self as usize
    }

    /// Rows of one group are not told apart by a line: undo and redo, the clipboard and delete, select all.
    fn group(self) -> u8 {
        match self {
            Self::Undo | Self::Redo => 0,
            Self::Cut | Self::Copy | Self::Paste | Self::Delete => 1,
            Self::SelectAll => 2,
        }
    }
}

/// What the edit menu needs to know of the field's editing.
#[derive(Clone, Copy)]
pub(crate) struct EditFlags {
    selection: bool,
    /// Whether some text is not selected.
    rest: bool,
    undo: bool,
    redo: bool,
    room: bool,
}

impl EditFlags {
    pub(crate) fn of(edit: &TextEdit, text: &str, rules: Rules<'_>) -> Self {
        Self {
            selection: edit.has_selection(),
            rest: edit.selection() != (0..text.len()),
            undo: edit.can_undo(),
            redo: edit.can_redo(),
            room: edit.has_room(text, rules),
        }
    }
}

/// Where field `key`'s edit menu was asked for: a secondary press, whose point is returned with
/// `true`, or Shift+F10 in the focused field, which opens at the foot of `rect`.
pub(crate) fn menu_request<Id: WidgetId>(
    ui: &Ui<'_, Id>,
    key: Key<Id>,
    rect: Rect,
) -> Option<(Point, bool)> {
    if let Some(at) = ui.secondary_at(key.id, key.part) {
        return Some((at, true));
    }
    let asked = ui
        .state
        .typed
        .iter()
        .zip(&ui.state.typed_targets)
        .any(|(typed, target)| {
            *target == Some(key)
                && matches!(typed, Typed::Key(KeyCode::F10, mods) if mods.shift && !mods.command() && !mods.alt)
        });
    asked.then(|| (Point::new(rect.x, rect.bottom()), false))
}

/// Moves the caret to `at` for a secondary press, unless it is inside the selection.
pub(crate) fn caret_for_menu(edit: &mut TextEdit, text: &str, at: usize) {
    let selection = edit.selection();
    if !edit.has_selection() || at < selection.start || at > selection.end {
        edit.set_caret(text, at, false);
    }
}

/// Opens field `key`'s edit menu at `at`, with the keyboard in the field. `secret` hides what a
/// password field holds.
pub(crate) fn open_edit_menu<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    key: Key<Id>,
    at: Point,
    flags: EditFlags,
    rules: Rules<'_>,
    secret: bool,
    shown_rows: &[EditRow],
) {
    ui.state.give_focus(Some(key));
    let copies = clipboard::built() && !secret;
    let writes = !rules.read_only;
    let EditFlags {
        selection,
        rest,
        undo,
        redo,
        room,
    } = flags;
    let shown = [
        writes && undo,
        writes && redo,
        writes && selection && copies,
        selection && copies,
        writes && room && clipboard::has_text(),
        writes && selection,
        rest,
    ];
    let keys = MENU.map(Chord::label);
    let labels = mem::take(&mut ui.state.edit_labels);
    let mut rows = Vec::with_capacity(MENU.len() + 2);
    let mut last = None;
    for row in shown_rows {
        let tag = row.tag();
        // a separator between groups
        if last.is_some_and(|group| group != row.group()) {
            rows.push(MenuItem::separator());
        }
        last = Some(row.group());
        rows.push(
            MenuItem::new(labels.row(tag))
                .shortcut(&keys[tag])
                .enabled(shown[tag])
                .tag(tag as u64),
        );
    }
    ui.open_menu(key.id, at, rows);
    ui.state.edit_labels = labels;
}

/// The key the edit menu of field `id` picked, as its shortcut.
pub(crate) fn edit_menu_pick<Id: WidgetId>(ui: &mut Ui<'_, Id>, id: Id) -> Option<Typed> {
    let tag = ui.menu_picked_tag(id)?;
    let chord = MENU.get(usize::try_from(tag).ok()?)?;
    Some(Typed::Key(chord.key, chord.modifiers))
}

pub(crate) fn apply(
    edit: &mut TextEdit,
    text: &mut String,
    typed: &Typed,
    rules: Rules<'_>,
    clip: &mut dyn Clipboard,
) -> Typing {
    match typed {
        // an input method deletes what it selected with empty text
        Typed::Text(s) if s.is_empty() => {
            let deletes = edit.has_selection() && !rules.read_only;
            Typing::changed(deletes && edit.delete(text, Step::Char, Direction::Back))
        }
        Typed::Text(s) => Typing::changed(edit.insert(text, s, rules)),
        Typed::Select(from, to) => {
            edit.select_near(text, *from, *to);
            Typing::moved()
        }
        Typed::Preedit(..) if rules.read_only => Typing::default(),
        Typed::Preedit(s, caret) => {
            edit.set_preedit(text, s, *caret);
            Typing::changed(false)
        }
        Typed::Key(key, mods) => apply_key(edit, text, (*key, *mods), rules, clip),
    }
}

fn step_for(mods: Modifiers) -> Step {
    let apple = cfg!(any(target_os = "macos", target_os = "ios"));
    if apple && mods.meta {
        Step::Line
    } else if (apple && mods.alt) || (!apple && mods.ctrl) {
        Step::Word
    } else {
        Step::Char
    }
}

fn apply_key(
    edit: &mut TextEdit,
    text: &mut String,
    (key, mods): (KeyCode, Modifiers),
    rules: Rules<'_>,
    clip: &mut dyn Clipboard,
) -> Typing {
    let step = step_for(mods);
    let extend = mods.shift;
    match key {
        KeyCode::Left => move_by(edit, text, step, Direction::Back, extend),
        KeyCode::Right => move_by(edit, text, step, Direction::Forward, extend),
        KeyCode::Home | KeyCode::Up => move_by(edit, text, Step::Line, Direction::Back, extend),
        KeyCode::End | KeyCode::Down => move_by(edit, text, Step::Line, Direction::Forward, extend),
        KeyCode::Backspace | KeyCode::Delete if rules.read_only => Typing::default(),
        KeyCode::Backspace => Typing::changed(edit.delete(text, step, Direction::Back)),
        KeyCode::Delete => Typing::changed(edit.delete(text, step, Direction::Forward)),
        KeyCode::Enter => Typing {
            submitted: true,
            ..Typing::default()
        },
        KeyCode::Escape => {
            edit.set_preedit(text, "", None);
            Typing {
                cancelled: true,
                ..Typing::default()
            }
        }
        _ if mods.command() => shortcut(edit, text, (key, mods), rules, clip),
        _ => Typing::default(),
    }
}

fn move_by(
    edit: &mut TextEdit,
    text: &str,
    step: Step,
    direction: Direction,
    extend: bool,
) -> Typing {
    edit.move_caret(text, step, direction, extend);
    Typing::moved()
}

fn shortcut(
    edit: &mut TextEdit,
    text: &mut String,
    (key, mods): (KeyCode, Modifiers),
    rules: Rules<'_>,
    clip: &mut dyn Clipboard,
) -> Typing {
    match key {
        KeyCode::A => {
            edit.select_all(text);
            Typing::moved()
        }
        KeyCode::C => {
            if edit.has_selection() && clip.can_copy() {
                clip.set(edit.selected(text));
            }
            Typing::default()
        }
        _ if rules.read_only => Typing::default(),
        KeyCode::X if clip.can_copy() => match edit.cut(text) {
            Some(taken) => {
                clip.set(&taken);
                Typing::changed(true)
            }
            None => Typing::default(),
        },
        KeyCode::V => match clip.get() {
            Some(pasted) => Typing::changed(edit.insert(text, &pasted, rules)),
            None => Typing::default(),
        },
        KeyCode::Z if mods.shift => Typing::changed(edit.redo(text)),
        KeyCode::Z => Typing::changed(edit.undo(text)),
        KeyCode::Y => Typing::changed(edit.redo(text)),
        _ => Typing::default(),
    }
}

opaque_debug! {
    [] EditableText<'_>, "EditableText" { password }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Memory(Option<String>);

    impl Clipboard for Memory {
        fn can_copy(&self) -> bool {
            true
        }

        fn get(&mut self) -> Option<String> {
            self.0.clone()
        }

        fn set(&mut self, text: &str) {
            self.0 = Some(text.to_string());
        }
    }

    fn command() -> Modifiers {
        let apple = cfg!(any(target_os = "macos", target_os = "ios"));
        Modifiers {
            ctrl: !apple,
            meta: apple,
            ..Modifiers::default()
        }
    }

    fn run(text: &mut String, edit: &mut TextEdit, clip: &mut Memory, input: &[Typed]) -> Typing {
        let mut typing = Typing::default();
        for typed in input {
            typing.merge(apply(edit, text, typed, Rules::default(), clip));
        }
        typing
    }

    #[test]
    fn select_all_copy_and_paste_round_trip() {
        let (mut text, mut edit, mut clip) =
            ("hello".to_string(), TextEdit::new(), Memory::default());
        let c = command();
        let keys = [
            Typed::Key(KeyCode::A, c),
            Typed::Key(KeyCode::C, c),
            Typed::Key(KeyCode::End, Modifiers::default()),
            Typed::Key(KeyCode::V, c),
        ];
        run(&mut text, &mut edit, &mut clip, &keys);
        assert_eq!(text, "hellohello");
    }

    #[test]
    fn cut_then_undo_brings_it_back() {
        let (mut text, mut edit, mut clip) =
            ("abc".to_string(), TextEdit::new(), Memory::default());
        let c = command();
        let keys = [Typed::Key(KeyCode::A, c), Typed::Key(KeyCode::X, c)];
        run(&mut text, &mut edit, &mut clip, &keys);
        assert_eq!((text.as_str(), clip.0.as_deref()), ("", Some("abc")));
        run(
            &mut text,
            &mut edit,
            &mut clip,
            &[Typed::Key(KeyCode::Z, c)],
        );
        assert_eq!(text, "abc");
    }

    #[test]
    fn read_only_text_copies_but_never_changes() {
        let (mut text, mut edit, mut clip) =
            ("log".to_string(), TextEdit::new(), Memory(Some("x".into())));
        let rules = Rules {
            read_only: true,
            ..Rules::default()
        };
        let c = command();
        let none = Modifiers::default();
        let input = [
            Typed::Text("y".into()),
            Typed::Key(KeyCode::Backspace, none),
            Typed::Key(KeyCode::A, c),
            Typed::Key(KeyCode::C, c),
            Typed::Key(KeyCode::Delete, none),
            Typed::Key(KeyCode::X, c),
            Typed::Key(KeyCode::V, c),
            Typed::Key(KeyCode::Z, c),
        ];
        let changed = input
            .iter()
            .any(|typed| apply(&mut edit, &mut text, typed, rules, &mut clip).changed);
        assert!(!changed);
        assert_eq!((text.as_str(), clip.0.as_deref()), ("log", Some("log")));
    }

    #[test]
    fn a_password_lets_nothing_out() {
        let (mut text, mut edit) = ("secret".to_string(), TextEdit::new());
        let mut clip = SystemClipboard { enabled: false };
        edit.select_all(&text);
        let out = apply_key(
            &mut edit,
            &mut text,
            (KeyCode::X, command()),
            Rules::default(),
            &mut clip,
        );
        assert!(!out.changed);
        assert_eq!(text, "secret");
    }
}
