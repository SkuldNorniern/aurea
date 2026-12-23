//! A one-line text field: a [`Surface`], a [`FocusRing`] and [`EditableText`].

use super::Widget;
use super::look::Look;
use crate::AureaResult;
use crate::render::{Color, Font, Icon, Rect};
use crate::ui::accessibility::{Action, Role};
use crate::ui::component::{EditRow, EditableText, FocusRing, StateColors};
use crate::ui::frame::{Response, Ui};
use crate::ui::paint::{Component, IconMark, Surface};
use crate::ui::state::{Channel, Interaction, Key, Sense, WidgetId};
use crate::ui::text_edit::Rules;
use crate::ui::theme::Theme;
use crate::ui::widget::beside::MAX_ROWS;
use crate::ui::widget::popup::PopupStyle;

/// How a text field looks.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct FieldStyle {
    /// Fill colours by state.
    pub face: StateColors,
    /// Border colour.
    pub border: Color,
    /// The border while typing.
    pub active_border: Color,
    /// Corner radius.
    pub radius: f32,
    /// Space between the box and the text.
    pub padding: f32,
}

crate::ui::builders::builders!(FieldStyle {
    face: StateColors,
    border: Color,
    active_border: Color,
    radius: f32,
    padding: f32,
});

impl FieldStyle {
    /// A field style from the theme.
    pub fn new(theme: &Theme) -> Self {
        let p = theme.palette;
        Self {
            face: StateColors::new(p.raised, p.raised.mix(p.hover, 0.6), p.raised),
            border: p.border,
            active_border: p.accent,
            radius: theme.radius,
            padding: theme.padding,
        }
    }
}

/// What a [`TextField`] draws, from [`TextField::look`]: the chrome and the clear button, which the
/// app draws, then the text, which [`Look::paint_text`] edits and draws after them.
pub struct TextFieldParts<'v> {
    /// Whether it has focus, after this frame's input.
    pub focused: bool,
    /// How far focus has lit the border, 0 unfocused to 1 focused.
    pub lit: f32,
    /// The placeholder, shown while the field is empty.
    pub placeholder: &'v str,
    /// Whether the field is empty, so the placeholder shows; after this frame's clear.
    pub empty: bool,
    /// Whether it shows a dot for each character.
    pub password: bool,
    /// Where the text goes: inside the padding and left of the clear button.
    pub text: Rect,
    /// The clear button's rect, while it is shown.
    pub clear: Option<Rect>,
    /// How far the clear button's round hover is lit, while the pointer is on it or it is held.
    pub clear_hover: Option<f32>,
    /// Whether this frame's click on the clear button emptied the field.
    pub cleared: bool,
    /// The style it draws with, the theme's unless one was given.
    pub style: FieldStyle,
    /// What [`Look::paint_text`] types into and what it takes.
    edit: Editing<'v>,
}

/// The text a field edits, and how: kept from [`TextField::look`] for [`Look::paint_text`].
struct Editing<'v> {
    text: &'v mut String,
    rules: Rules<'v>,
    commit_on_blur: bool,
    pass_vertical_keys: bool,
    select_all_on_focus: bool,
    context_menu: bool,
    menu_rows: &'v [EditRow],
    text_color: Option<Color>,
    font: Option<&'v Font>,
    input: Interaction,
    suggestions: Vec<&'v str>,
    suggestion_style: Option<PopupStyle>,
}

/// A field to type one line into.
///
/// ```rust,no_run
/// # use aurea::ui::{TextField, Ui};
/// # fn f(ui: &mut Ui<'_, u8>, name: &mut String) -> aurea::AureaResult<()> {
/// let at = aurea::Rect::new(0.0, 0.0, 220.0, 30.0);
/// let field = TextField::new(name).placeholder("Name").max_chars(40);
/// if field.show(ui, 1, at)?.submitted {
///     // Enter
/// }
/// # Ok(())
/// # }
/// ```
#[must_use = "a widget does nothing until it is shown"]
pub struct TextField<'v> {
    text: &'v mut String,
    placeholder: &'v str,
    password: bool,
    rules: Rules<'v>,
    style: Option<FieldStyle>,
    enabled: bool,
    commit_on_blur: bool,
    pass_vertical_keys: bool,
    select_all_on_focus: bool,
    clearable: bool,
    clear_label: &'v str,
    keeps_tab: bool,
    context_menu: bool,
    menu_rows: &'v [EditRow],
    text_color: Option<Color>,
    font: Option<&'v Font>,
    suggestions: Vec<&'v str>,
    suggestion_style: Option<PopupStyle>,
}

impl<'v> TextField<'v> {
    /// A field editing `text`.
    pub fn new(text: &'v mut String) -> Self {
        Self {
            text,
            placeholder: "",
            password: false,
            rules: Rules::default(),
            style: None,
            enabled: true,
            commit_on_blur: false,
            pass_vertical_keys: false,
            select_all_on_focus: false,
            clearable: false,
            clear_label: "Clear",
            keeps_tab: false,
            context_menu: false,
            menu_rows: &EditRow::ALL,
            text_color: None,
            font: None,
            suggestions: Vec::new(),
            suggestion_style: None,
        }
    }

    /// Draws and measures the text, placeholder, caret and selection in `font`, not the theme's.
    pub fn font(mut self, font: &'v Font) -> Self {
        self.font = Some(font);
        self
    }

    /// Lists `items` under the field while it has the keyboard, flipped over it when there is no
    /// room below. The field keeps the keyboard and the text: Up and Down move a highlight, Enter
    /// picks it and Escape closes the list, then Escape works as usual. A click picks too. A pick
    /// is [`Response::suggestion_picked`], the index in `items`, and the app decides what it does,
    /// such as replacing the text. Typing opens a closed list again. No items, no list. Allocates a
    /// `Vec` each frame it has items.
    pub fn suggestions<S: AsRef<str>>(mut self, items: &'v [S]) -> Self {
        self.suggestions = items
            .iter()
            .take(MAX_ROWS)
            .map(|item| item.as_ref())
            .collect();
        self
    }

    /// The highlight colour of the suggestion list; the theme's selection by default.
    pub fn suggestion_style(mut self, style: PopupStyle) -> Self {
        self.suggestion_style = Some(style);
        self
    }

    /// Opens Undo, Cut, Copy, Paste and Select All on a secondary press.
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

    /// Draws the text in `color`, not the theme's. The placeholder keeps its own.
    pub fn text_color(mut self, color: Color) -> Self {
        self.text_color = Some(color);
        self
    }

    /// Hands Tab and Shift+Tab to the field, read through `Ui::keys`, instead of moving focus.
    pub fn keeps_tab(mut self, keeps: bool) -> Self {
        self.keeps_tab = keeps;
        self
    }

    /// Shown, faint, while the field is empty.
    pub fn placeholder(mut self, placeholder: &'v str) -> Self {
        self.placeholder = placeholder;
        self
    }

    /// Shows a dot for each character. Text does not leave by copy or cut, and the input method is
    /// kept out.
    pub fn password(mut self, password: bool) -> Self {
        self.password = password;
        self
    }

    /// Most characters the field takes; a longer paste is cut to fit. What was turned away is
    /// [`Response::refused`].
    pub fn max_chars(mut self, max: usize) -> Self {
        self.rules.max_chars = Some(max);
        self
    }

    /// Only characters `accept` returns true for go in, as for a number field.
    pub fn accept(mut self, accept: &'v dyn Fn(char) -> bool) -> Self {
        self.rules.accept = Some(accept);
        self
    }

    /// Lets the text be selected and copied, but not edited.
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.rules.read_only = read_only;
        self
    }

    /// Sets the look.
    pub fn style(mut self, style: FieldStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// Emit `committed` when dirty text loses focus.
    pub fn commit_on_blur(mut self, commit: bool) -> Self {
        self.commit_on_blur = commit;
        self
    }

    /// Sets whether it takes input.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Leaves Up, Down, PageUp and PageDown to the app, read through `Ui::keys`.
    pub fn pass_vertical_keys(mut self, pass: bool) -> Self {
        self.pass_vertical_keys = pass;
        self
    }

    /// Selects all text when the field gains focus.
    pub fn select_all_on_focus(mut self, select: bool) -> Self {
        self.select_all_on_focus = select;
        self
    }

    /// Shows a × at the right end while there is text; clicking it empties the field and keeps
    /// it focused, as in a find or filter box.
    pub fn clearable(mut self, clearable: bool) -> Self {
        self.clearable = clearable;
        self
    }

    /// What a screen reader calls the clear button; "Clear" by default.
    pub fn clear_label(mut self, label: &'v str) -> Self {
        self.clear_label = label;
        self
    }

    /// Draws it in `rect` and reports the input.
    pub fn show<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<Response> {
        Widget::show(self, ui, id, rect)
    }
}

/// The part of the clear button.
const CLEAR_PART: u16 = 1;

impl<'v> TextField<'v> {
    /// Takes the input for the field and its clear button, and works out what it would draw,
    /// without drawing: the app draws the chrome and clear button, then [`Look::paint_text`]
    /// draws and edits the text, as [`TextField::show`] does. The response's editing fields are
    /// set by `paint_text`.
    pub fn look<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> Look<TextFieldParts<'v>> {
        let input = ui.interact(id, 0, rect, Sense::Text, self.enabled);
        ui.state.keep_tab(Key::new(id, 0), self.keeps_tab);
        let state = ui.eased(id, 0, input);
        let style = self.style.unwrap_or_else(|| FieldStyle::new(ui.theme));
        let rate = ui.theme.motion.focus;
        let lit = ui.animate(
            id,
            0,
            Channel::Value,
            f32::from(u8::from(input.focused)),
            rate,
        );
        let mut inner = rect.inset_xy(style.padding, 0.0);
        let mut clear = None;
        let mut clear_hover = None;
        let mut cleared = false;
        if self.clearable && !self.text.is_empty() && self.enabled && !self.rules.read_only {
            let side = (rect.height - 8.0).clamp(0.0, (rect.width / 2.0).max(0.0));
            let (button, rest) = inner.split_right(side, 4.0);
            let button = Rect::new(button.x, rect.y + (rect.height - side) / 2.0, side, side);
            inner = rest;
            let hit = ui.interact(id, CLEAR_PART, button, Sense::Click, true);
            ui.accessible_label(id, CLEAR_PART, self.clear_label);
            if hit.clicked {
                self.text.clear();
                ui.state.focus(id, 0);
                cleared = true;
            }
            let eased = ui.eased(id, CLEAR_PART, hit);
            if hit.hovered || hit.held {
                clear_hover = Some(eased.hover);
            }
            clear = Some(button);
        }
        let mut response = Response::new(rect, input);
        response.changed = cleared;
        Look {
            rect,
            state,
            held_at: ui.held_at(id, 0),
            response,
            parts: TextFieldParts {
                focused: input.focused,
                lit,
                placeholder: self.placeholder,
                empty: self.text.is_empty(),
                password: self.password,
                text: inner,
                clear,
                clear_hover,
                cleared,
                style,
                edit: Editing {
                    text: self.text,
                    rules: self.rules,
                    commit_on_blur: self.commit_on_blur,
                    pass_vertical_keys: self.pass_vertical_keys,
                    select_all_on_focus: self.select_all_on_focus,
                    context_menu: self.context_menu,
                    menu_rows: self.menu_rows,
                    text_color: self.text_color,
                    font: self.font,
                    input,
                    suggestions: self.suggestions,
                    suggestion_style: self.suggestion_style,
                },
            },
        }
    }
}

impl Look<TextFieldParts<'_>> {
    /// The field's own look: its chrome, then the clear button. The text is drawn by
    /// [`Look::paint_text`], after it.
    pub fn paint_default<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        self.paint_chrome(ui)?;
        self.paint_clear(ui)
    }

    /// Types into the field and draws its text, caret, selection and preedit, after the chrome as
    /// [`TextField::show`] does: call it once a frame, after the chrome is drawn. It sets the
    /// response's editing fields.
    pub fn paint_text<Id: WidgetId>(&mut self, ui: &mut Ui<'_, Id>, id: Id) -> AureaResult<()> {
        let parts = &mut self.parts;
        let edit = &mut parts.edit;
        let live = !edit.suggestions.is_empty()
            && edit.input.focused
            && edit.input.enabled
            && !edit.rules.read_only;
        let mut nav = if live {
            Some(ui.state.beside.nav(id, edit.suggestions.len()))
        } else {
            ui.state.beside.release(id);
            None
        };
        let mut field = EditableText::new(&mut *edit.text);
        if let Some(font) = edit.font {
            field = field.font(font);
        }
        if let Some(color) = edit.text_color {
            field = field.text_color(color);
        }
        let outcome = field
            .placeholder(parts.placeholder)
            .password(parts.password)
            .rules(edit.rules)
            .commit_on_blur(edit.commit_on_blur)
            .pass_vertical_keys(edit.pass_vertical_keys)
            .select_all_on_focus(edit.select_all_on_focus)
            .context_menu(edit.context_menu)
            .menu_rows(edit.menu_rows)
            .nav(nav.as_mut())
            .show(ui, (id, 0), parts.text, edit.input)?;
        let mut picked = None;
        let mut listed = false;
        if let Some(nav) = &mut nav {
            if outcome.changed {
                nav.closed = false;
                nav.highlight = None;
            }
            picked = nav.picked.take();
            listed = !nav.closed;
            ui.state.beside.keep(*nav);
            if listed {
                ui.state
                    .beside
                    .show_list(id, self.rect, &edit.suggestions, edit.suggestion_style);
            }
        }
        {
            ui.accessible_description(
                id,
                0,
                if parts.password {
                    Role::PasswordInput
                } else if !edit.suggestions.is_empty() {
                    Role::ComboBox
                } else {
                    Role::TextInput
                },
                parts.placeholder,
                (!parts.password).then_some(edit.text.as_str()),
            );
            ui.with_accessible(id, 0, |node| {
                if !edit.rules.read_only {
                    node.add_action(Action::SetValue);
                }
                if parts.password {
                    node.clear_value();
                }
                if live {
                    node.set_expanded(listed);
                }
            });
        }
        let response = &mut self.response;
        response.changed = outcome.changed || parts.cleared;
        response.submitted = outcome.submitted;
        response.cancelled = outcome.cancelled;
        response.editing_started = outcome.editing_started;
        response.focus_lost = outcome.focus_lost;
        response.committed = outcome.committed;
        response.refused = outcome.refused;
        response.suggestion_picked = picked;
        response.focused = edit.input.focused && !outcome.cancelled;
        Ok(())
    }

    /// The focus ring, the face and its border.
    pub fn paint_chrome<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        let (state, style) = (self.state, &self.parts.style);
        FocusRing::new(ui.theme, style.radius, state.focus).paint(ui, self.rect)?;
        let border = style
            .border
            .mix(style.active_border, self.parts.lit)
            .fade(state.enabled);
        let width = ui.theme.border_width.max(self.parts.lit * 1.5);
        Surface::new(style.face.at(state))
            .radius(style.radius)
            .border(width, border)
            .paint(ui, self.rect)
    }

    /// The clear button's × in its round hover, if it is shown.
    pub fn paint_clear<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        let Some(button) = self.parts.clear else {
            return Ok(());
        };
        if let Some(hover) = self.parts.clear_hover {
            ui.round(
                button,
                button.width / 2.0,
                ui.theme.palette.hover.fade(hover),
            )?;
        }
        IconMark::new(Icon::Close, ui.theme.palette.dim).paint(ui, button.inset(button.width * 0.3))
    }
}

impl<Id: WidgetId> Widget<Id> for TextField<'_> {
    fn show(self, ui: &mut Ui<'_, Id>, id: Id, rect: Rect) -> AureaResult<Response> {
        let mut look = self.look(ui, id, rect);
        look.paint_default(ui)?;
        look.paint_text(ui, id)?;
        Ok(look.response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::rig::Rig;
    use crate::ui::state::Key;
    use crate::ui::widget::popup::Metrics;
    use crate::window::{KeyCode, Modifiers, WindowEvent};

    fn field(
        ui: &mut Ui<'_, u8>,
        text: &mut String,
        pass: bool,
        select: bool,
        seen: &mut Vec<KeyCode>,
    ) -> Response {
        seen.extend(ui.keys().map(|(key, _)| key));
        TextField::new(text)
            .pass_vertical_keys(pass)
            .select_all_on_focus(select)
            .show(ui, 1, Rect::new(0.0, 0.0, 160.0, 40.0))
            .expect("field")
    }

    #[test]
    fn look_paints_the_chrome_and_still_clears() {
        let mut rig = Rig::new(240, 160);
        let mut text = "abc".to_string();
        let rect = Rect::new(0.0, 0.0, 160.0, 40.0);
        let show = |rig: &mut Rig, text: &mut String| {
            rig.frame(|ui| {
                let mut field = TextField::new(text).clearable(true).look(ui, 1, rect);
                ui.fill(field.rect, Color::rgb(0, 200, 0)).expect("chrome");
                field.paint_clear(ui).expect("clear");
                field.paint_text(ui, 1).expect("text");
                field.response
            })
        };
        show(&mut rig, &mut text);
        assert_eq!(
            rig.pixel(120, 20),
            [0, 200, 0, 255],
            "the app's look, not the default"
        );
        let x = f64::from(rect.right() - FieldStyle::new(&rig.theme).padding - 16.0);
        rig.at(x, 20.0);
        show(&mut rig, &mut text);
        rig.button(x, 20.0, true);
        show(&mut rig, &mut text);
        rig.button(x, 20.0, false);
        let response = show(&mut rig, &mut text);
        assert!(text.is_empty() && response.changed);
        assert_eq!(rig.state.focus, Some(Key::new(1, 0)));
    }

    #[test]
    fn pass_vertical_keys_leaves_them_to_the_app() {
        let mut rig = Rig::new(240, 160);
        let mut text = "abc".to_string();
        let mut seen = Vec::new();
        rig.state.focus(1, 0);
        rig.frame(|ui| field(ui, &mut text, true, false, &mut seen));
        rig.key(KeyCode::Home);
        rig.frame(|ui| field(ui, &mut text, true, false, &mut seen));
        rig.key(KeyCode::Right);
        rig.frame(|ui| field(ui, &mut text, true, false, &mut seen));
        assert_eq!(rig.state.edit.caret(), 1);
        for key in [
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::PageUp,
            KeyCode::PageDown,
        ] {
            seen.clear();
            rig.key(key);
            rig.frame(|ui| field(ui, &mut text, true, false, &mut seen));
            assert_eq!(seen, [key]);
            assert_eq!(rig.state.edit.caret(), 1, "{key:?} moved the caret");
        }
    }

    #[test]
    fn down_moves_the_caret_without_pass_vertical_keys() {
        let mut rig = Rig::new(240, 160);
        let mut text = "abc".to_string();
        let mut seen = Vec::new();
        rig.state.focus(1, 0);
        rig.frame(|ui| field(ui, &mut text, false, false, &mut seen));
        rig.key(KeyCode::Home);
        rig.frame(|ui| field(ui, &mut text, false, false, &mut seen));
        rig.key(KeyCode::Down);
        rig.frame(|ui| field(ui, &mut text, false, false, &mut seen));
        assert_eq!(rig.state.edit.caret(), 3);
    }

    #[test]
    fn keeps_tab_leaves_tab_to_the_field() {
        let mut rig = Rig::new(240, 160);
        let mut text = String::new();
        let mut seen = Vec::new();
        let show = |ui: &mut Ui<'_, u8>, text: &mut String, seen: &mut Vec<KeyCode>| {
            seen.extend(ui.keys().map(|(key, _)| key));
            TextField::new(text)
                .keeps_tab(true)
                .show(ui, 1, Rect::new(0.0, 0.0, 160.0, 40.0))
                .expect("field");
        };
        rig.state.focus(1, 0);
        rig.frame(|ui| show(ui, &mut text, &mut seen));
        rig.key(KeyCode::Tab);
        rig.frame(|ui| show(ui, &mut text, &mut seen));
        assert_eq!(seen, [KeyCode::Tab]);
        assert_eq!(rig.state.focus, Some(Key::new(1, 0)));
    }

    #[test]
    fn the_context_menu_acts_on_the_field() {
        use crate::window::{Modifiers, MouseButton, PointerKind};
        let mut rig = Rig::new(240, 160);
        let mut text = "hello".to_string();
        let draw = |rig: &mut Rig, text: &mut String| {
            rig.frame(|ui| {
                TextField::new(text)
                    .context_menu(true)
                    .show(ui, 1, Rect::new(10.0, 10.0, 200.0, 30.0))
                    .expect("field");
            });
        };
        draw(&mut rig, &mut text);
        rig.state.focus_at_end(1, 0);
        draw(&mut rig, &mut text);
        assert!(!rig.state.text_edit(1, 0).expect("edit").has_selection());
        rig.send(WindowEvent::MouseButton {
            button: MouseButton::Right,
            pressed: true,
            modifiers: Modifiers::default(),
            x: 50.0,
            y: 25.0,
            click_count: 1,
            time: Default::default(),
            pointer: PointerKind::Mouse,
        });
        draw(&mut rig, &mut text);
        assert!(rig.state.is_popup_open());
        // Select All, the last row
        for key in [KeyCode::End, KeyCode::Enter] {
            rig.key(key);
            draw(&mut rig, &mut text);
        }
        draw(&mut rig, &mut text);
        let edit = rig.state.text_edit(1, 0).expect("edit");
        assert_eq!(edit.selected(&text), "hello");
    }

    fn right_click(rig: &mut Rig, x: f64) {
        use crate::window::{Modifiers, MouseButton, PointerKind};
        rig.send(WindowEvent::MouseButton {
            button: MouseButton::Right,
            pressed: true,
            modifiers: Modifiers::default(),
            x,
            y: 25.0,
            click_count: 1,
            time: Default::default(),
            pointer: PointerKind::Mouse,
        });
    }

    fn menu_field(rig: &mut Rig, text: &mut String) {
        rig.frame(|ui| {
            TextField::new(text)
                .context_menu(true)
                .show(ui, 1, Rect::new(10.0, 10.0, 200.0, 30.0))
                .expect("field");
        });
    }

    #[test]
    fn the_edit_menu_has_redo_labels_and_shortcuts() {
        use crate::ui::EditMenuLabels;
        let mut rig = Rig::new(240, 160);
        let mut text = "hello".to_string();
        menu_field(&mut rig, &mut text);
        rig.frame(|ui| ui.set_edit_menu_labels(EditMenuLabels::new().redo("다시 실행")));
        menu_field(&mut rig, &mut text);
        right_click(&mut rig, 50.0);
        menu_field(&mut rig, &mut text);
        let popup = &rig.state.popup;
        let rows = &popup.rows[..popup.len];
        let labels: Vec<_> = rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Undo",
                "다시 실행",
                "",
                "Cut",
                "Copy",
                "Paste",
                "",
                "Select All"
            ]
        );
        let apple = cfg!(any(target_os = "macos", target_os = "ios"));
        assert_eq!(rows[7].shortcut, if apple { "\u{2318}A" } else { "Ctrl+A" });
        assert!(
            rows[1].shortcut.contains('Z')
                && rows[1]
                    .shortcut
                    .contains(if apple { '\u{21e7}' } else { 'S' })
        );
    }

    #[test]
    fn shift_f10_opens_the_menu_of_the_focused_field() {
        use crate::window::Modifiers;
        let mut rig = Rig::new(240, 160);
        let mut text = "hello".to_string();
        menu_field(&mut rig, &mut text);
        rig.state.focus(1, 0);
        menu_field(&mut rig, &mut text);
        rig.send(WindowEvent::KeyInput {
            key: KeyCode::F10,
            pressed: true,
            modifiers: Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        });
        menu_field(&mut rig, &mut text);
        assert!(rig.state.is_popup_open());
    }

    #[test]
    fn a_right_click_moves_the_caret_unless_it_is_in_the_selection() {
        let mut rig = Rig::new(400, 160);
        let mut text = "one two three four".to_string();
        menu_field(&mut rig, &mut text);
        rig.state.focus_at_end(1, 0);
        menu_field(&mut rig, &mut text);
        right_click(&mut rig, 20.0);
        menu_field(&mut rig, &mut text);
        let at = rig.state.text_edit(1, 0).expect("edit").caret();
        assert!(at < 4, "caret at {at}");
        rig.key(KeyCode::Escape);
        menu_field(&mut rig, &mut text);
        rig.state.text_edit(1, 0).expect("edit").select_all(&text);
        right_click(&mut rig, 20.0);
        menu_field(&mut rig, &mut text);
        assert_eq!(
            rig.state.text_edit(1, 0).expect("edit").selected(&text),
            text,
            "inside the selection keeps it"
        );
    }

    #[test]
    fn a_field_font_sets_the_caret_height_and_width() {
        use crate::render::Font;
        let mut rig = Rig::new(240, 160);
        let mut text = "hello".to_string();
        let big = Font::new("Sans", 30.0);
        let mut caret = |rig: &mut Rig, font: Option<&Font>| {
            rig.state.focus_at_end(1, 0);
            for _ in 0..2 {
                rig.frame(|ui| {
                    let mut field = TextField::new(&mut text);
                    if let Some(font) = font {
                        field = field.font(font);
                    }
                    field
                        .show(ui, 1, Rect::new(10.0, 10.0, 200.0, 60.0))
                        .expect("field");
                });
            }
            rig.state.ime_area.expect("caret").height
        };
        let plain = caret(&mut rig, None);
        let sized = caret(&mut rig, Some(&big));
        assert_eq!(sized, 30.0 * 1.3);
        assert!(sized > plain);
    }

    #[test]
    fn focus_at_end_puts_the_caret_last_and_selects_nothing() {
        let mut rig = Rig::new(240, 160);
        let mut text = "abc".to_string();
        let mut seen = Vec::new();
        rig.frame(|ui| field(ui, &mut text, false, false, &mut seen));
        rig.key(KeyCode::F1);
        rig.state.focus(1, 0);
        rig.frame(|ui| field(ui, &mut text, false, false, &mut seen));
        assert_eq!(rig.state.edit.selected(&text), "abc", "plain focus selects");
        rig.state.focus_at_end(1, 0);
        rig.frame(|ui| field(ui, &mut text, false, false, &mut seen));
        assert_eq!(rig.state.edit.caret(), 3);
        assert!(!rig.state.edit.has_selection());
        rig.type_text("d");
        rig.frame(|ui| field(ui, &mut text, false, false, &mut seen));
        assert_eq!(text, "abcd");
    }

    #[test]
    fn select_all_on_focus_selects_everything_when_editing_starts() {
        let mut rig = Rig::new(240, 160);
        let mut text = "hello".to_string();
        let mut seen = Vec::new();
        rig.frame(|ui| field(ui, &mut text, false, true, &mut seen));
        rig.state.give_focus(Some(Key::new(1, 0)));
        let response = rig.frame(|ui| field(ui, &mut text, false, true, &mut seen));
        assert!(response.editing_started);
        assert_eq!(rig.state.edit.selected(&text), "hello");
        rig.key(KeyCode::Left);
        rig.frame(|ui| field(ui, &mut text, false, true, &mut seen));
        assert!(
            !rig.state.edit.has_selection(),
            "selection survived later keys"
        );
    }

    #[test]
    fn tab_types_the_composition_into_the_field_it_leaves() {
        let mut rig = Rig::new(240, 160);
        let (mut a, mut b) = (String::new(), String::new());
        let show = |rig: &mut Rig, a: &mut String, b: &mut String| {
            rig.frame(|ui| {
                let fa = TextField::new(a)
                    .show(ui, 1, Rect::new(0.0, 0.0, 160.0, 40.0))
                    .expect("field");
                let fb = TextField::new(b)
                    .show(ui, 2, Rect::new(0.0, 60.0, 160.0, 40.0))
                    .expect("field");
                (fa.focused, fb.focused)
            })
        };
        show(&mut rig, &mut a, &mut b);
        rig.click(40, 20);
        assert_eq!(show(&mut rig, &mut a, &mut b), (true, false));
        rig.send(WindowEvent::ImePreedit {
            text: "라".into(),
            cursor: Some(3),
        });
        show(&mut rig, &mut a, &mut b);
        assert_eq!(a, "", "still composing");
        rig.key(KeyCode::Tab);
        assert_eq!(show(&mut rig, &mut a, &mut b), (false, true));
        assert_eq!(a, "라", "the composition went into the field it left");
        assert!(
            rig.state.ime_finish,
            "and the input method is told to drop its copy"
        );
        rig.type_text("x");
        show(&mut rig, &mut a, &mut b);
        assert_eq!((a.as_str(), b.as_str()), ("라", "x"));
    }

    const MATCHES: [&str; 3] = ["alpha", "beta", "gamma"];
    const BOX: Rect = Rect::new(20.0, 20.0, 200.0, 30.0);

    fn suggesting(rig: &mut Rig, text: &mut String, items: &[&str]) -> Response {
        rig.frame(|ui| {
            TextField::new(text)
                .suggestions(items)
                .show(ui, 1, BOX)
                .expect("field")
        })
    }

    fn suggesting_rig(text: &mut String, items: &[&str]) -> Rig {
        let mut rig = Rig::new(320, 240).still();
        rig.state.focus(1, 0);
        suggesting(&mut rig, text, items);
        suggesting(&mut rig, text, items);
        rig
    }

    #[test]
    fn typing_keeps_the_keyboard_while_the_list_is_open() {
        let mut text = String::new();
        let mut rig = suggesting_rig(&mut text, &MATCHES);
        assert!(rig.state.beside.listed(), "the focused field lists");
        rig.type_text("a");
        let shown = suggesting(&mut rig, &mut text, &MATCHES);
        assert_eq!(text, "a");
        assert!(shown.focused && shown.changed);
        assert!(rig.state.beside.listed());
    }

    #[test]
    fn down_and_enter_pick_a_suggestion_and_leave_the_text() {
        let mut text = String::from("x");
        let mut rig = suggesting_rig(&mut text, &MATCHES);
        rig.key(KeyCode::Down);
        rig.key(KeyCode::Down);
        suggesting(&mut rig, &mut text, &MATCHES);
        rig.key(KeyCode::Enter);
        let shown = suggesting(&mut rig, &mut text, &MATCHES);
        assert_eq!(shown.suggestion_picked, Some(1));
        assert!(!shown.submitted && shown.focused);
        assert_eq!(text, "x", "the app decides what a pick does");
        assert!(!rig.state.beside.listed(), "a pick closes the list");
        assert_eq!(
            suggesting(&mut rig, &mut text, &MATCHES).suggestion_picked,
            None,
            "once"
        );
    }

    #[test]
    fn text_over_max_chars_is_counted_as_refused() {
        let mut text = String::new();
        let mut rig = Rig::new(320, 240).still();
        rig.state.focus(1, 0);
        let show = |rig: &mut Rig, text: &mut String| {
            rig.frame(|ui| {
                TextField::new(text)
                    .max_chars(3)
                    .show(ui, 1, BOX)
                    .expect("field")
            })
        };
        show(&mut rig, &mut text);
        rig.type_text("abcde");
        let shown = show(&mut rig, &mut text);
        assert_eq!((text.as_str(), shown.refused), ("abc", 2));
        rig.type_text("f");
        assert_eq!(show(&mut rig, &mut text).refused, 1);
        assert_eq!(show(&mut rig, &mut text).refused, 0, "once");
    }

    #[test]
    fn a_text_colour_is_the_ink_of_one_field() {
        let mut text = String::from("MMMM");
        let mut rig = Rig::new(320, 240).still();
        rig.frame(|ui| {
            TextField::new(&mut text)
                .text_color(Color::rgb(250, 0, 0))
                .show(ui, 1, BOX)
                .expect("field")
        });
        let (words, ..) = rig.pixels().expect("drawn");
        assert!(
            words
                .iter()
                .any(|w| (w >> 16) & 0xFF > 230 && (w >> 8) & 0xFF < 40)
        );
    }

    #[test]
    fn the_context_menu_shows_the_rows_it_was_given() {
        let mut text = String::from("abc");
        let mut rig = Rig::new(320, 240).still();
        let rows = [EditRow::SelectAll, EditRow::Copy];
        rig.state.focus(1, 0);
        rig.frame(|ui| {
            TextField::new(&mut text)
                .context_menu_rows(&rows)
                .show(ui, 1, BOX)
                .expect("field")
        });
        rig.key_with(
            KeyCode::F10,
            Modifiers {
                shift: true,
                ..Default::default()
            },
        );
        rig.frame(|ui| {
            TextField::new(&mut text)
                .context_menu_rows(&rows)
                .show(ui, 1, BOX)
                .expect("field")
        });
        let open = &rig.state.popup;
        let labels: Vec<_> = open.rows[..open.len]
            .iter()
            .map(|row| row.label.as_str())
            .filter(|label| !label.is_empty())
            .collect();
        assert_eq!(labels, ["Select All", "Copy"]);
    }

    #[test]
    fn a_resting_pointer_over_the_list_does_not_highlight() {
        let mut text = String::from("al");
        let mut rig = Rig::new(320, 240).still();
        let m = Metrics::of(rig.theme.control_height);
        rig.at(BOX.x + 20.0, BOX.bottom() + 4.0 + m.pad + m.row * 1.5);
        rig.state.focus(1, 0);
        for _ in 0..3 {
            suggesting(&mut rig, &mut text, &MATCHES);
        }
        rig.key(KeyCode::Enter);
        let shown = suggesting(&mut rig, &mut text, &MATCHES);
        assert!(shown.submitted && shown.suggestion_picked.is_none());
        rig.at(BOX.x + 21.0, BOX.bottom() + 4.0 + m.pad + m.row * 1.5);
        for _ in 0..2 {
            suggesting(&mut rig, &mut text, &MATCHES);
        }
        rig.key(KeyCode::Enter);
        let shown = suggesting(&mut rig, &mut text, &MATCHES);
        assert_eq!(shown.suggestion_picked, Some(1), "a move highlights");
    }

    #[test]
    fn suggestions_show_inside_a_popup_card_and_ask_for_no_frame() {
        let mut text = String::new();
        let mut rig = Rig::new(320, 240).still();
        let area = Rect::new(10.0, 10.0, 260.0, 60.0);
        let mut draw = |rig: &mut Rig, open: bool| {
            rig.frame(|ui| {
                if open {
                    ui.open_popup_card(9, area);
                }
                ui.popup_card(9, |ui, rect| {
                    TextField::new(&mut text)
                        .suggestions(&MATCHES)
                        .show(ui, 1, Rect::new(rect.x, rect.y, rect.width, 30.0))
                        .map(|_| ())
                })
                .expect("card");
            });
        };
        draw(&mut rig, true);
        for _ in 0..3 {
            draw(&mut rig, false);
        }
        assert!(rig.state.beside.listed());
        for _ in 0..3 {
            draw(&mut rig, false);
            assert!(!rig.state.wants_frame());
        }
    }

    #[test]
    fn up_starts_from_the_last_and_enter_without_a_highlight_submits() {
        let mut text = String::new();
        let mut rig = suggesting_rig(&mut text, &MATCHES);
        rig.key(KeyCode::Enter);
        let shown = suggesting(&mut rig, &mut text, &MATCHES);
        assert!(shown.submitted && shown.suggestion_picked.is_none());
        rig.key(KeyCode::Up);
        rig.key(KeyCode::Enter);
        let shown = suggesting(&mut rig, &mut text, &MATCHES);
        assert_eq!(shown.suggestion_picked, Some(2));
    }

    #[test]
    fn escape_closes_the_list_then_works_as_usual() {
        let mut text = String::from("x");
        let mut rig = suggesting_rig(&mut text, &MATCHES);
        rig.key(KeyCode::Escape);
        let shown = suggesting(&mut rig, &mut text, &MATCHES);
        assert!(!shown.cancelled && shown.focused);
        assert!(!rig.state.beside.listed());
        rig.key(KeyCode::Escape);
        let shown = suggesting(&mut rig, &mut text, &MATCHES);
        assert!(shown.cancelled && !shown.focused, "the second one cancels");
    }

    #[test]
    fn typing_opens_a_closed_list_again() {
        let mut text = String::new();
        let mut rig = suggesting_rig(&mut text, &MATCHES);
        rig.key(KeyCode::Escape);
        suggesting(&mut rig, &mut text, &MATCHES);
        assert!(!rig.state.beside.listed());
        rig.type_text("b");
        suggesting(&mut rig, &mut text, &MATCHES);
        assert!(rig.state.beside.listed());
    }

    #[test]
    fn a_click_picks_and_the_field_keeps_the_keyboard() {
        let mut text = String::new();
        let mut rig = suggesting_rig(&mut text, &MATCHES);
        let m = Metrics::of(rig.theme.control_height);
        let y = BOX.bottom() + 4.0 + m.pad + m.row * 1.5;
        rig.click(BOX.x + 20.0, y);
        suggesting(&mut rig, &mut text, &MATCHES);
        let shown = suggesting(&mut rig, &mut text, &MATCHES);
        assert_eq!(shown.suggestion_picked, Some(1));
        assert!(shown.focused);
    }

    #[test]
    fn no_items_show_no_list() {
        let mut text = String::new();
        let mut rig = suggesting_rig(&mut text, &[]);
        assert!(!rig.state.beside.listed());
        rig.key(KeyCode::Down);
        let shown = suggesting(&mut rig, &mut text, &[]);
        assert!(shown.focused && shown.suggestion_picked.is_none());
    }

    #[test]
    fn the_list_flips_over_a_field_at_the_bottom() {
        let mut text = String::new();
        let mut rig = Rig::new(320, 200).still();
        let low = Rect::new(20.0, 150.0, 200.0, 30.0);
        rig.state.focus(1, 0);
        for _ in 0..2 {
            rig.frame(|ui| {
                TextField::new(&mut text)
                    .suggestions(&MATCHES)
                    .show(ui, 1, low)
                    .expect("field");
            });
        }
        let m = Metrics::of(rig.theme.control_height);
        let y = low.y - 4.0 - m.pad - m.row * 0.5;
        rig.click(low.x + 20.0, y);
        let mut shown = Response::default();
        for _ in 0..2 {
            shown = rig.frame(|ui| {
                TextField::new(&mut text)
                    .suggestions(&MATCHES)
                    .show(ui, 1, low)
                    .expect("field")
            });
        }
        assert_eq!(shown.suggestion_picked, Some(2));
    }

    #[cfg(feature = "accessibility")]
    #[test]
    fn the_field_is_a_combo_box_over_a_list_of_rows() {
        let mut text = String::new();
        let mut rig = Rig::new(320, 240).still();
        rig.state.set_accessibility_snapshots(true);
        rig.state.focus(1, 0);
        for _ in 0..2 {
            suggesting(&mut rig, &mut text, &MATCHES);
        }
        rig.key(KeyCode::Down);
        suggesting(&mut rig, &mut text, &MATCHES);
        suggesting(&mut rig, &mut text, &MATCHES);
        let tree = rig.state.accessibility_snapshot();
        assert!(tree.nodes().any(|n| n.role() == Role::ComboBox));
        assert!(
            tree.find(Role::MenuItem, "alpha")
                .is_some_and(|n| n.is_selected())
        );
        assert!(
            tree.find(Role::MenuItem, "beta")
                .is_some_and(|n| !n.is_selected())
        );
    }
}
