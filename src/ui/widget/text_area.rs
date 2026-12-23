//! A plain multiline editor over a caller-owned string.

use std::mem;
use std::ops::Range;
use std::sync::Arc;

use super::Widget;
use super::look::Look;
use super::text_field::FieldStyle;
use crate::AureaResult;
use crate::clock;
use crate::render::{Color, Font, LayoutLine, LayoutOptions, Point, Rect, TextLayout, layout_text};
use crate::ui::accessibility::edit_value;
use crate::ui::accessibility::{Action, Role};
use crate::ui::component::editable::{
    EditFlags, SystemClipboard, Typing, apply, caret_for_menu, edit_menu_pick, menu_request,
    open_edit_menu,
};
use crate::ui::component::{EditRow, EditableText, FocusRing, TextOutcome};
use crate::ui::frame::{Response, Ui, fill};
use crate::ui::paint::{Component, Surface};
use crate::ui::state::{Interaction, Key, Sense, Typed, WidgetId, caret_on};
use crate::ui::text_edit::{Rules, TextEdit};
use crate::window::{KeyCode, Modifiers};

#[derive(Clone, Debug)]
struct LayoutCache {
    font: Font,
    options: LayoutOptions,
    layout: TextLayout,
}

#[derive(Clone, Debug)]
struct CompositionCache {
    source: Arc<str>,
    selected: Range<usize>,
    preedit: String,
    layout: TextLayout,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct EditorView {
    scroll_y: f32,
    desired_x: Option<f32>,
    cache: Option<LayoutCache>,
    visual_line: Option<usize>,
    focused: bool,
    composition: Option<CompositionCache>,
    composing: bool,
}

impl EditorView {
    fn prepare(&mut self, text: &str, font: &Font, options: LayoutOptions) -> AureaResult<bool> {
        self.composing = false;
        if !self.cache.as_ref().is_some_and(|cache| {
            cache.font == *font && cache.options == options && cache.layout.text.as_ref() == text
        }) {
            self.cache = Some(LayoutCache {
                font: font.clone(),
                options,
                layout: layout_text(text, font, options)?,
            });
            self.visual_line = None;
            return Ok(true);
        }
        Ok(false)
    }

    fn layout(&self) -> &TextLayout {
        if self.composing {
            return &self
                .composition
                .as_ref()
                .expect("prepared composition")
                .layout;
        }
        &self.cache.as_ref().expect("prepared editor layout").layout
    }

    fn caret(&self, index: usize) -> Rect {
        if let Some(line) = self.visual_line.and_then(|i| self.layout().lines.get(i))
            && (line.range.start..=line.range.end).contains(&index)
        {
            return Rect::new(
                line.x + line.shaped.caret_x(index - line.range.start),
                line.top,
                0.0,
                line.height,
            );
        }
        self.layout().caret(index)
    }

    fn hit(&mut self, point: Point) -> usize {
        let layout = self.layout();
        let at = layout.hit(point);
        self.visual_line = Some(
            layout
                .lines
                .partition_point(|line| point.y >= line.top + line.height)
                .min(layout.lines.len().saturating_sub(1)),
        );
        at
    }
}

/// What a [`TextArea`] draws, from [`TextArea::look`]: the chrome, which the app may draw itself,
/// then the text, which [`Look::paint_text`] edits and draws after it.
pub struct TextAreaParts<'a> {
    /// Whether it has focus, after this frame's input.
    pub focused: bool,
    /// Where the text goes: inside the padding.
    pub text: Rect,
    /// The border colour: the active one while it has focus. [`Look::paint_default`] fades it
    /// when the field is disabled.
    pub border: Color,
    /// The style it draws with, the theme's unless one was given.
    pub style: FieldStyle,
    /// The text being edited and how, which [`Look::paint_text`] types into.
    edit: Editing<'a>,
}

/// What a [`TextArea`] edits and how, kept from [`TextArea::look`] for [`Look::paint_text`].
struct Editing<'a> {
    text: &'a mut String,
    placeholder: &'a str,
    rules: Rules<'a>,
    wrap: bool,
    line_height: f32,
    line_px: Option<f32>,
    commit_on_blur: bool,
    context_menu: bool,
    menu_rows: &'a [EditRow],
    text_color: Option<Color>,
    font: Option<&'a Font>,
    input: Interaction,
}

/// A multiline text field with wrapping, selection, undo, clipboard and IME.
///
/// ```rust,no_run
/// # use aurea::ui::{TextArea, Ui};
/// # fn notes(ui: &mut Ui<'_, u8>, text: &mut String) -> aurea::AureaResult<()> {
/// TextArea::new(text).placeholder("Notes").show(
///     ui, 1, aurea::Rect::new(20.0, 20.0, 300.0, 160.0),
/// )?;
/// # Ok(()) }
/// ```
#[must_use = "a widget does nothing until it is shown"]
pub struct TextArea<'a> {
    text: &'a mut String,
    placeholder: &'a str,
    rules: Rules<'a>,
    style: Option<FieldStyle>,
    enabled: bool,
    commit_on_blur: bool,
    wrap: bool,
    line_height: f32,
    line_px: Option<f32>,
    keeps_tab: bool,
    context_menu: bool,
    menu_rows: &'a [EditRow],
    text_color: Option<Color>,
    font: Option<&'a Font>,
}

impl<'a> TextArea<'a> {
    /// Creates a field editing `text`.
    pub fn new(text: &'a mut String) -> Self {
        Self {
            text,
            placeholder: "",
            rules: Rules {
                multiline: true,
                ..Rules::default()
            },
            style: None,
            enabled: true,
            commit_on_blur: false,
            wrap: true,
            line_height: 1.2,
            line_px: None,
            keeps_tab: false,
            context_menu: false,
            menu_rows: &EditRow::ALL,
            text_color: None,
            font: None,
        }
    }

    /// Draws and measures the text, placeholder, caret and selection in `font`, not the theme's.
    pub fn font(mut self, font: &'a Font) -> Self {
        self.font = Some(font);
        self
    }

    /// Opens Undo, Cut, Copy, Paste and Select All on a secondary press.
    pub fn context_menu(mut self, menu: bool) -> Self {
        self.context_menu = menu;
        self
    }

    /// Hands Tab and Shift+Tab to the field, read through `Ui::keys`, instead of moving focus.
    pub fn keeps_tab(mut self, keeps: bool) -> Self {
        self.keeps_tab = keeps;
        self
    }

    /// Sets the hint shown while the text is empty.
    pub fn placeholder(mut self, placeholder: &'a str) -> Self {
        self.placeholder = placeholder;
        self
    }
    /// Limits the length to `max` characters.
    pub fn max_chars(mut self, max: usize) -> Self {
        self.rules.max_chars = Some(max);
        self
    }
    /// Accepts only characters `accept` returns true for.
    pub fn accept(mut self, accept: &'a dyn Fn(char) -> bool) -> Self {
        self.rules.accept = Some(accept);
        self
    }
    /// Lets the text be selected and copied, but not edited.
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.rules.read_only = read_only;
        self
    }
    /// Sets the style.
    pub fn style(mut self, style: FieldStyle) -> Self {
        self.style = Some(style);
        self
    }
    /// Emit `committed` when dirty text loses focus.
    pub fn commit_on_blur(mut self, commit: bool) -> Self {
        self.commit_on_blur = commit;
        self
    }

    /// Sets whether the field takes input.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    /// Whether long lines wrap. When off, they scroll sideways.
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }
    /// Positive, finite line spacing relative to the font's ascent and descent.
    pub fn line_height(mut self, height: f32) -> Self {
        self.line_height = height;
        self
    }

    /// Lines `px` apart, in pixels, instead of a multiple of the font's height. Positive and
    /// finite; [`Self::line_height`] is ignored.
    pub fn line_height_px(mut self, px: f32) -> Self {
        self.line_px = Some(px);
        self
    }

    /// Draws the text in `color`, not the theme's.
    pub fn text_color(mut self, color: Color) -> Self {
        self.text_color = Some(color);
        self
    }

    /// Shows only `rows` in the context menu, in that order. Turns the menu on.
    pub fn context_menu_rows(mut self, rows: &'a [EditRow]) -> Self {
        self.context_menu = true;
        self.menu_rows = rows;
        self
    }

    /// Takes the input for the field and works out its chrome, without drawing: the app draws the
    /// chrome, or [`Look::paint_default`] does, then [`Look::paint_text`] edits and draws the text,
    /// as [`TextArea::show`] does.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{TextArea, Ui};
    /// # fn f(ui: &mut Ui<'_, u8>, notes: &mut String) -> aurea::AureaResult<()> {
    /// let at = aurea::Rect::new(20.0, 20.0, 300.0, 160.0);
    /// let mut field = TextArea::new(notes).placeholder("Notes").look(ui, 1, at);
    /// // the app draws the chrome here
    /// field.paint_text(ui, 1)?;
    /// # Ok(()) }
    /// ```
    pub fn look<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> Look<TextAreaParts<'a>> {
        let input = ui.interact(id, 0, rect, Sense::Text, self.enabled);
        ui.state.keep_tab(Key::new(id, 0), self.keeps_tab);
        let state = ui.eased(id, 0, input);
        let style = self.style.unwrap_or_else(|| FieldStyle::new(ui.theme));
        let border = if input.focused {
            style.active_border
        } else {
            style.border
        };
        let mut text = rect.inset(style.padding);
        text.width = text.width.max(0.0);
        text.height = text.height.max(0.0);
        Look {
            rect,
            state,
            held_at: ui.held_at(id, 0),
            response: Response::new(rect, input),
            parts: TextAreaParts {
                focused: input.focused,
                text,
                border,
                style,
                edit: Editing {
                    text: self.text,
                    placeholder: self.placeholder,
                    rules: self.rules,
                    wrap: self.wrap,
                    line_height: self.line_height,
                    line_px: self.line_px,
                    commit_on_blur: self.commit_on_blur,
                    context_menu: self.context_menu,
                    menu_rows: self.menu_rows,
                    text_color: self.text_color,
                    font: self.font,
                    input,
                },
            },
        }
    }

    /// Shows the field as `id` at `rect`.
    pub fn show<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<Response> {
        Widget::show(self, ui, id, rect)
    }
}

impl Editing<'_> {
    fn edit<Id: WidgetId>(
        &mut self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
        input: Interaction,
    ) -> AureaResult<Typing> {
        let key = Key::new(id, 0);
        let editing =
            input.enabled && (input.focused || ui.state.typed_targets.contains(&Some(key)));
        if editing {
            EditableText::new(self.text).start_editing(ui, key);
        }
        let mut edit = if ui.state.edit_for == Some(key) {
            mem::take(&mut ui.state.edit)
        } else {
            ui.state.edits.remove(&key).unwrap_or_default()
        };
        edit.clamp(self.text);
        let mut view = edit.multiline.take().unwrap_or_default();
        let fonts = ui.fonts();
        let font = self.font.unwrap_or(&fonts.text);
        let options = LayoutOptions::default()
            .max_width(self.wrap.then_some(rect.width.max(0.0)))
            .line_height(self.line_factor(ui, font));
        let result = self.update(
            ui,
            key,
            rect,
            input,
            (&mut edit, &mut view),
            (font, options),
        );
        edit.multiline = Some(view);
        let refused = edit.take_refused();
        if ui.state.edit_for == Some(key) {
            ui.state.edit = edit;
        } else {
            ui.state.edits.insert(key, edit);
        }
        result.map(|typing| Typing { refused, ..typing })
    }

    /// The line spacing as a multiple of the font's height, from pixels if the app gave them.
    fn line_factor<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, font: &Font) -> f32 {
        match self.line_px {
            Some(px) if px.is_finite() && px > 0.0 => px / ui.measure("M", font).height.max(1.0),
            _ => self.line_height,
        }
    }

    fn menu<Id: WidgetId>(
        &mut self,
        ui: &mut Ui<'_, Id>,
        key: Key<Id>,
        rect: Rect,
        (edit, view): (&mut TextEdit, &mut EditorView),
    ) {
        let Some((at, pointer)) = menu_request(ui, key, rect) else {
            return;
        };
        if pointer {
            let index = view.hit(Point::new(
                at.x - rect.x + edit.scroll,
                at.y - rect.y + view.scroll_y,
            ));
            caret_for_menu(edit, self.text, index);
        }
        open_edit_menu(
            ui,
            key,
            at,
            EditFlags::of(edit),
            self.rules,
            false,
            self.menu_rows,
        );
    }

    fn update<Id: WidgetId>(
        &mut self,
        ui: &mut Ui<'_, Id>,
        key: Key<Id>,
        rect: Rect,
        input: Interaction,
        (edit, view): (&mut TextEdit, &mut EditorView),
        (font, options): (&Font, LayoutOptions),
    ) -> AureaResult<Typing> {
        let mut outcome = Typing::default();
        if input.enabled {
            outcome.merge(edit_value(
                edit,
                self.text,
                self.rules,
                ui.accessibility_actions(key.id, key.part),
            ));
        }
        for (typed, target) in ui
            .state
            .typed
            .iter()
            .zip(&ui.state.typed_targets)
            .filter(|_| input.enabled)
        {
            if *target == Some(key) {
                outcome.merge(edit_input(
                    edit,
                    view,
                    self.text,
                    typed,
                    (font, options),
                    self.rules,
                    rect.height,
                )?);
            }
        }
        if self.context_menu
            && input.enabled
            && let Some(picked) = edit_menu_pick(ui, key.id)
        {
            outcome.merge(edit_input(
                edit,
                view,
                self.text,
                &picked,
                (font, options),
                self.rules,
                rect.height,
            )?);
        }
        let reflow = view.prepare(self.text, font, options)?;
        if self.context_menu && input.enabled {
            self.menu(ui, key, rect, (edit, view));
        }
        let moved = point(ui, key, rect, input, edit, view, self.text);
        if moved || outcome.moved {
            ui.state.blink_from = clock::now();
        }
        if outcome.cancelled && input.focused {
            ui.clear_focus();
        }
        if outcome.changed {
            ui.mark_changed();
        }
        let reveal = moved || outcome.moved || (input.focused && (!view.focused || reflow));
        view.focused = input.focused;
        let (caret, composition) =
            self.prepare_display(edit, view, font, options, input.focused)?;
        scroll(ui, rect, edit, view, caret, (reveal, input.hovered));
        ui.clipped(rect, |ui| {
            draw(
                ui,
                rect,
                (edit, view),
                (font, caret, composition),
                (input, self.text_color),
            )
        })?;
        self.offer_text(ui, input, edit);
        if self.text.is_empty() && edit.preedit().is_empty() {
            let faint = ui.theme.palette.faint;
            // spaced like typed text: a multiple of ascent plus descent, not of the size
            let line = ui.measure("M", font).height * self.line_factor(ui, font);
            ui.clipped(rect, |ui| {
                ui.text_wrapped(self.placeholder, rect, font, faint, line)
                    .map(|_| ())
            })?;
        }
        Ok(outcome)
    }

    /// Gives the input method the text it may convert.
    fn offer_text<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, input: Interaction, edit: &TextEdit) {
        if input.focused && !self.rules.read_only {
            ui.state.ime_text.set(self.text, edit.selection());
        }
    }

    fn prepare_display(
        &self,
        edit: &TextEdit,
        view: &mut EditorView,
        font: &Font,
        options: LayoutOptions,
        focused: bool,
    ) -> AureaResult<(usize, Range<usize>)> {
        if !focused || edit.preedit().is_empty() {
            view.composition = None;
            view.composing = false;
            return Ok((edit.caret(), 0..0));
        }
        let selection = edit.selection();
        let source = &view.cache.as_ref().expect("document layout").layout.text;
        if !view.composition.as_ref().is_some_and(|cache| {
            Arc::ptr_eq(&cache.source, source)
                && cache.selected == selection
                && cache.preedit == edit.preedit()
        }) {
            let mut composed = String::with_capacity(self.text.len() + edit.preedit().len());
            composed.push_str(&self.text[..selection.start]);
            composed.push_str(edit.preedit());
            composed.push_str(&self.text[selection.end..]);
            view.composition = Some(CompositionCache {
                source: source.clone(),
                selected: selection.clone(),
                preedit: edit.preedit().to_string(),
                layout: layout_text(&composed, font, options)?,
            });
            view.visual_line = None;
        }
        view.composing = true;
        let caret = selection.start + edit.preedit_caret().unwrap_or(edit.preedit().len());
        Ok((
            caret,
            selection.start..selection.start + edit.preedit().len(),
        ))
    }
}

impl Look<TextAreaParts<'_>> {
    /// The focus ring, the face and the border: the chrome. The text is drawn by
    /// [`Look::paint_text`], after it.
    pub fn paint_default<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        let (state, style) = (self.state, &self.parts.style);
        FocusRing::new(ui.theme, style.radius, state.focus).paint(ui, self.rect)?;
        Surface::new(style.face.at(state))
            .radius(style.radius)
            .border(ui.theme.border_width, self.parts.border.fade(state.enabled))
            .paint(ui, self.rect)
    }

    /// Types into the field and draws its text, caret, selection and placeholder after the chrome,
    /// as [`TextArea::show`] does: call it once a frame, after the chrome is drawn. It sets the
    /// response's editing fields.
    pub fn paint_text<Id: WidgetId>(&mut self, ui: &mut Ui<'_, Id>, id: Id) -> AureaResult<()> {
        let parts = &mut self.parts;
        let input = parts.edit.input;
        ui.state.ime_read_only |= input.focused && parts.edit.rules.read_only;
        let typed = parts.edit.edit(ui, id, parts.text, input)?;
        let edit = &mut parts.edit;
        let mut outcome = TextOutcome {
            changed: typed.changed,
            submitted: typed.submitted,
            cancelled: typed.cancelled,
            refused: typed.refused,
            ..TextOutcome::default()
        };
        outcome.lifecycle(
            ui,
            Key::new(id, 0),
            input,
            &mut *edit.text,
            edit.rules,
            edit.commit_on_blur,
        );
        {
            ui.accessible_description(
                id,
                0,
                Role::MultilineTextInput,
                edit.placeholder,
                Some(edit.text.as_str()),
            );
            if !edit.rules.read_only {
                ui.with_accessible(id, 0, |node| node.add_action(Action::SetValue));
            }
        }
        let response = &mut self.response;
        response.changed = outcome.changed;
        response.submitted = outcome.submitted;
        response.cancelled = outcome.cancelled;
        response.editing_started = outcome.editing_started;
        response.focus_lost = outcome.focus_lost;
        response.committed = outcome.committed;
        response.refused = outcome.refused;
        response.focused = input.focused && !outcome.cancelled;
        Ok(())
    }
}

impl<Id: WidgetId> Widget<Id> for TextArea<'_> {
    fn show(self, ui: &mut Ui<'_, Id>, id: Id, rect: Rect) -> AureaResult<Response> {
        let mut look = self.look(ui, id, rect);
        look.paint_default(ui)?;
        look.paint_text(ui, id)?;
        Ok(look.response)
    }
}

fn edit_input(
    edit: &mut TextEdit,
    view: &mut EditorView,
    text: &mut String,
    typed: &Typed,
    (font, options): (&Font, LayoutOptions),
    rules: Rules<'_>,
    height: f32,
) -> AureaResult<Typing> {
    if let Typed::Key(key, mods) = typed {
        match key {
            KeyCode::Enter => {
                return Ok(Typing {
                    changed: !mods.command() && edit.insert(text, "\n", rules),
                    moved: !mods.command(),
                    submitted: mods.command(),
                    ..Typing::default()
                });
            }
            KeyCode::Home
            | KeyCode::End
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::PageUp
            | KeyCode::PageDown => {
                view.prepare(text, font, options)?;
                navigate(edit, view, text, *key, *mods, height);
                return Ok(Typing {
                    moved: true,
                    ..Typing::default()
                });
            }
            _ => {}
        }
    }
    view.desired_x = None;
    view.visual_line = None;
    Ok(apply(
        edit,
        text,
        typed,
        rules,
        &mut SystemClipboard { enabled: true },
    ))
}

fn navigate(
    edit: &mut TextEdit,
    view: &mut EditorView,
    text: &str,
    key: KeyCode,
    mods: Modifiers,
    height: f32,
) {
    let layout = view.layout();
    let caret = view.caret(edit.caret());
    let line_index = layout.lines.iter().position(|line| line.top == caret.y);
    let line = layout.lines.iter().find(|line| line.top == caret.y);
    let target = match key {
        KeyCode::Home if mods.command() => 0,
        KeyCode::End if mods.command() => text.len(),
        KeyCode::Home => line.map_or(0, |line| line.range.start),
        KeyCode::End => line.map_or(text.len(), |line| line.range.end),
        _ => {
            let x = view.desired_x.unwrap_or(caret.x);
            let delta = match key {
                KeyCode::Up => -caret.height,
                KeyCode::Down => caret.height,
                KeyCode::PageUp => -height.max(caret.height),
                _ => height.max(caret.height),
            };
            let target = view.hit(Point::new(x, caret.y + caret.height * 0.5 + delta));
            view.desired_x = Some(x);
            edit.set_caret(text, target, mods.shift);
            return;
        }
    };
    view.desired_x = None;
    view.visual_line = line_index;
    edit.set_caret(text, target, mods.shift);
}

fn point<Id: WidgetId>(
    ui: &Ui<'_, Id>,
    key: Key<Id>,
    rect: Rect,
    input: Interaction,
    edit: &mut TextEdit,
    view: &mut EditorView,
    text: &mut String,
) -> bool {
    let press = ui.state.press.filter(|press| press.key == key);
    let pointer = press
        .map(|press| press.at)
        .or_else(|| ui.pointer().filter(|_| input.held));
    let Some(pointer) = pointer else {
        return false;
    };
    let at = view.hit(Point::new(
        pointer.x - rect.x + edit.scroll,
        pointer.y - rect.y + view.scroll_y,
    ));
    let moved = press.is_some() || at != edit.caret();
    if let Some(press) = press {
        edit.set_preedit(text, "", None);
        match press.clicks {
            0 | 1 => edit.set_caret(text, at, press.modifiers.shift),
            2 => edit.select_word_at(text, at),
            _ => edit.select_all(text),
        }
    } else {
        edit.set_caret(text, at, true);
    }
    view.desired_x = None;
    moved
}

fn scroll<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    rect: Rect,
    edit: &mut TextEdit,
    view: &mut EditorView,
    index: usize,
    (reveal, hovered): (bool, bool),
) {
    let before = (edit.scroll, view.scroll_y);
    let layout = view.layout();
    let caret = view.caret(index);
    // three lines a wheel click, a trackpad's pixels as they are; x right positive, y up
    let step = caret.height.max(1.0) * 3.0;
    let wheel = if hovered {
        let delta = ui.scroll_delta_stepped(Point::new(step, step));
        (delta.x, delta.y)
    } else {
        (0.0, 0.0)
    };
    let wheel_x = viewport_scroll(
        before.0 + wheel.0,
        0.0,
        0.0,
        layout.width,
        rect.width,
        false,
    );
    let wheel_y = viewport_scroll(
        before.1 - wheel.1,
        0.0,
        0.0,
        layout.height,
        rect.height,
        false,
    );
    if hovered {
        let used = |moved: f32, had: f32| if had == 0.0 { 0.0 } else { moved / had };
        ui.consume_scroll((
            used(wheel_x - before.0, wheel.0),
            used(before.1 - wheel_y, wheel.1),
        ));
    }
    edit.scroll = viewport_scroll(
        edit.scroll + wheel.0,
        caret.x,
        2.0,
        layout.width,
        rect.width,
        reveal,
    );
    view.scroll_y = viewport_scroll(
        view.scroll_y - wheel.1,
        caret.y,
        caret.height,
        layout.height,
        rect.height,
        reveal,
    );
}

fn viewport_scroll(
    mut scroll: f32,
    caret: f32,
    size: f32,
    total: f32,
    viewport: f32,
    reveal: bool,
) -> f32 {
    if reveal {
        if caret < scroll {
            scroll = caret;
        }
        if caret + size > scroll + viewport {
            scroll = caret + size - viewport;
        }
    }
    scroll.clamp(0.0, (total + 2.0 - viewport).max(0.0))
}

fn draw<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    rect: Rect,
    (edit, view): (&TextEdit, &EditorView),
    (font, index, composition): (&Font, usize, Range<usize>),
    (input, color): (Interaction, Option<Color>),
) -> AureaResult<()> {
    let layout = view.layout();
    let origin = Point::new(rect.x - edit.scroll, rect.y - view.scroll_y);
    let ink = color
        .unwrap_or(ui.theme.palette.text)
        .fade(if input.enabled {
            1.0
        } else {
            ui.theme.disabled_alpha
        });
    let paint = fill(ink);
    let start = layout
        .lines
        .partition_point(|line| line.top + line.height < view.scroll_y);
    for line in &layout.lines[start..] {
        if line.top > view.scroll_y + rect.height {
            break;
        }
        if input.focused {
            selection(ui, line, origin, edit.selection(), &composition)?;
        }
        ui.ctx.draw_text_directed(
            &layout.text[line.range.clone()],
            Point::new(origin.x + line.x, origin.y + line.baseline),
            font,
            &paint,
            Some(line.rtl),
        )?;
    }
    if input.focused {
        let caret = view.caret(index);
        let bar = Rect::new(
            (origin.x + caret.x).round(),
            origin.y + caret.y,
            1.5,
            caret.height,
        );
        ui.state.ime_area = Some(bar);
        let on = caret_on(ui.theme.caret_blink, clock::since(ui.state.blink_from));
        if on && (!edit.has_selection() || !composition.is_empty()) {
            ui.fill(bar, ui.theme.palette.accent)?;
        }
    }
    Ok(())
}

fn selection<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    line: &LayoutLine,
    origin: Point,
    selected: Range<usize>,
    composition: &Range<usize>,
) -> AureaResult<()> {
    let range = if composition.is_empty() {
        selected
    } else {
        composition.clone()
    };
    let a = range.start.max(line.range.start);
    let b = range.end.min(line.range.end);
    if a >= b {
        return Ok(());
    }
    for (left, right) in line
        .shaped
        .selection_spans(a - line.range.start..b - line.range.start)
    {
        let band = if composition.is_empty() {
            Rect::new(
                origin.x + line.x + left,
                origin.y + line.top,
                right - left,
                line.height,
            )
        } else {
            Rect::new(
                origin.x + line.x + left,
                origin.y + line.baseline + 1.0,
                right - left,
                1.0,
            )
        };
        let ink = if composition.is_empty() {
            ui.theme.palette.selection
        } else {
            ui.theme.palette.text
        };
        ui.fill(band, ink)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{CpuRasterizer, Renderer};
    use crate::ui::rig::Rig;
    use crate::ui::widget::scroll::wheel_line_pixels;
    use crate::ui::{Theme, UiState};
    use crate::window::WindowEvent;
    use std::sync::Arc;

    fn frame(state: &mut UiState<u8>, raster: &mut CpuRasterizer, text: &mut String) -> Response {
        let theme = Theme::dark();
        let mut ctx = raster.begin_frame().expect("begin");
        let response = {
            let mut ui = state.frame(&mut *ctx, &theme);
            TextArea::new(text)
                .show(&mut ui, 1, Rect::new(0.0, 0.0, 150.0, 80.0))
                .expect("editor")
        };
        drop(ctx);
        raster.end_frame().expect("end");
        response
    }

    fn key(state: &mut UiState<u8>, code: KeyCode, ctrl: bool) {
        state.handle(&WindowEvent::KeyInput {
            key: code,
            pressed: true,
            modifiers: Modifiers {
                ctrl,
                meta: ctrl,
                ..Modifiers::default()
            },
        });
    }

    #[test]
    fn enter_and_multiline_input_edit_with_undo_and_command_enter_submits() {
        let mut state = UiState::new();
        state.set_reduced_motion(true);
        let mut raster = CpuRasterizer::with_size((150, 80));
        let mut text = "first".to_string();
        frame(&mut state, &mut raster, &mut text);
        state.focus(1, 0);
        frame(&mut state, &mut raster, &mut text);
        key(&mut state, KeyCode::End, true);
        frame(&mut state, &mut raster, &mut text);
        key(&mut state, KeyCode::Enter, false);
        assert!(frame(&mut state, &mut raster, &mut text).changed);
        state.handle(&WindowEvent::TextInput {
            text: "한글\r\nthird\rfourth".into(),
        });
        frame(&mut state, &mut raster, &mut text);
        assert_eq!(text, "first\n한글\nthird\nfourth");
        key(&mut state, KeyCode::Z, true);
        frame(&mut state, &mut raster, &mut text);
        assert_eq!(text, "first\n");
        key(&mut state, KeyCode::Enter, true);
        assert!(frame(&mut state, &mut raster, &mut text).submitted);
        assert_eq!(text, "first\n");
    }

    #[test]
    fn shift_enter_makes_a_new_line_and_does_not_submit() {
        let mut state = UiState::new();
        state.set_reduced_motion(true);
        let mut raster = CpuRasterizer::with_size((150, 80));
        let mut text = "first".to_string();
        frame(&mut state, &mut raster, &mut text);
        state.focus(1, 0);
        frame(&mut state, &mut raster, &mut text);
        key(&mut state, KeyCode::End, false);
        frame(&mut state, &mut raster, &mut text);
        state.handle(&WindowEvent::KeyInput {
            key: KeyCode::Enter,
            pressed: true,
            modifiers: Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        });
        let response = frame(&mut state, &mut raster, &mut text);
        assert_eq!(text, "first\n");
        assert!(!response.submitted, "shift+enter is a line break");
    }

    #[test]
    fn keeps_tab_hands_tab_to_the_area_and_otherwise_tab_moves_focus() {
        let mut rig = Rig::<u8>::new(200, 160).still();
        let area = Rect::new(0.0, 0.0, 150.0, 80.0);
        let mut text = String::new();
        let mut seen = Vec::new();
        let draw = |rig: &mut Rig<u8>, keeps: bool, text: &mut String, seen: &mut Vec<KeyCode>| {
            rig.frame(|ui| {
                seen.extend(ui.keys().map(|(key, _)| key));
                TextArea::new(text)
                    .keeps_tab(keeps)
                    .show(ui, 1, area)
                    .expect("area");
                ui.interact(2, 0, Rect::new(0.0, 100.0, 50.0, 20.0), Sense::Click, true);
            });
        };
        draw(&mut rig, true, &mut text, &mut seen);
        rig.state.focus(1, 0);
        draw(&mut rig, true, &mut text, &mut seen);
        seen.clear();
        rig.key(KeyCode::Tab);
        draw(&mut rig, true, &mut text, &mut seen);
        assert_eq!(seen, [KeyCode::Tab], "the area reads it");
        assert_eq!(rig.state.focus, Some(Key::new(1, 0)), "and keeps focus");
        seen.clear();
        draw(&mut rig, false, &mut text, &mut seen);
        rig.key(KeyCode::Tab);
        draw(&mut rig, false, &mut text, &mut seen);
        assert!(seen.is_empty(), "focus moved, so no key is left");
        assert_eq!(rig.state.focus, Some(Key::new(2, 0)));
    }

    #[test]
    fn vertical_navigation_keeps_its_column_across_short_lines() {
        let text = "abcdefgh\nx\nabcdefgh";
        let font = Font::new("sans-serif", 14.0);
        let mut view = EditorView::default();
        view.prepare(text, &font, LayoutOptions::default())
            .expect("layout");
        let mut edit = TextEdit::new();
        edit.set_caret(text, 6, false);
        navigate(
            &mut edit,
            &mut view,
            text,
            KeyCode::Down,
            Modifiers::default(),
            80.0,
        );
        assert_eq!(edit.caret(), 10);
        navigate(
            &mut edit,
            &mut view,
            text,
            KeyCode::Down,
            Modifiers::default(),
            80.0,
        );
        assert_eq!(edit.caret(), 17);
        navigate(
            &mut edit,
            &mut view,
            text,
            KeyCode::Home,
            Modifiers::default(),
            80.0,
        );
        assert_eq!(edit.caret(), 11);
        navigate(
            &mut edit,
            &mut view,
            text,
            KeyCode::End,
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
            80.0,
        );
        assert_eq!(edit.selected(text), "abcdefgh");
    }

    #[test]
    fn wrapped_line_hits_keep_the_caret_on_the_clicked_line_and_reuse_layout() {
        let text = "abcdefghabcdefghabcdefgh";
        let font = Font::new("sans-serif", 14.0);
        let options = LayoutOptions::default().max_width(Some(50.0));
        let mut view = EditorView::default();
        view.prepare(text, &font, options).expect("layout");
        let second = &view.layout().lines[1];
        let (start, top, height) = (second.range.start, second.top, second.height);
        let at = view.hit(Point::new(0.0, top + height * 0.5));
        assert_eq!(at, start);
        assert_eq!(view.caret(at).y, top);
        let shaped = view.layout().lines[1].shaped.clone();
        view.prepare(text, &font, options).expect("same layout");
        assert!(Arc::ptr_eq(&shaped, &view.layout().lines[1].shaped));
        assert_eq!(view.caret(at).y, top);
        let mut edit = TextEdit::new();
        edit.set_caret(text, at, false);
        navigate(
            &mut edit,
            &mut view,
            text,
            KeyCode::Down,
            Modifiers::default(),
            80.0,
        );
        assert!(view.caret(edit.caret()).y > top);
    }

    #[test]
    fn composition_replaces_a_multiline_selection_only_when_committed() {
        let mut state = UiState::new();
        state.set_reduced_motion(true);
        let mut raster = CpuRasterizer::with_size((150, 80));
        let mut text = "first\nsecond".to_string();
        frame(&mut state, &mut raster, &mut text);
        state.focus(1, 0);
        frame(&mut state, &mut raster, &mut text);
        state.edit.select_all(&text);
        state.handle(&WindowEvent::ImePreedit {
            text: "한\n글".into(),
            cursor: Some(3),
        });
        frame(&mut state, &mut raster, &mut text);
        assert_eq!(text, "first\nsecond");
        assert_eq!(
            state
                .edit
                .multiline
                .as_ref()
                .expect("view")
                .layout()
                .text
                .as_ref(),
            "한\n글"
        );
        state.handle(&WindowEvent::TextInput {
            text: "한\n글".into(),
        });
        frame(&mut state, &mut raster, &mut text);
        assert_eq!(text, "한\n글");
        key(&mut state, KeyCode::Z, true);
        frame(&mut state, &mut raster, &mut text);
        assert_eq!(text, "first\nsecond");
    }

    #[test]
    fn the_wheel_scrolls_a_long_line_right_and_left_stays_at_the_start() {
        let mut rig = Rig::new(150, 80);
        let mut text = "x".repeat(400);
        let rect = Rect::new(0.0, 0.0, 150.0, 80.0);
        let draw = |rig: &mut Rig, text: &mut String| {
            let mut left = (0.0, 0.0);
            rig.frame(|ui| {
                TextArea::new(text)
                    .wrap(false)
                    .show(ui, 1, rect)
                    .expect("area");
                let delta = ui.scroll_delta();
                left = (delta.x, delta.y);
            });
            left
        };
        rig.at(50.0, 40.0);
        draw(&mut rig, &mut text);
        rig.wheel(50.0, 40.0, -1.0, 0.0);
        let line = wheel_line_pixels();
        assert_eq!(
            draw(&mut rig, &mut text),
            (-line, 0.0),
            "nothing left of the start"
        );
        draw(&mut rig, &mut text);
        rig.wheel(50.0, 40.0, 1.0, 0.0);
        assert_eq!(
            draw(&mut rig, &mut text),
            (0.0, 0.0),
            "right scrolls the line"
        );
    }

    #[test]
    fn the_app_draws_the_chrome_and_the_text_still_types() {
        let mut rig = Rig::new(150, 80);
        let mut text = String::new();
        let rect = Rect::new(0.0, 0.0, 150.0, 80.0);
        let draw = |rig: &mut Rig, text: &mut String| {
            rig.frame(|ui| {
                let mut field = TextArea::new(text).look(ui, 1, rect);
                ui.fill(field.rect, Color::rgb(0, 200, 0)).expect("chrome");
                field.paint_text(ui, 1).expect("text");
            })
        };
        draw(&mut rig, &mut text);
        assert_eq!(
            rig.pixel(140, 70),
            [0, 200, 0, 255],
            "the app's chrome, not the default"
        );
        rig.state.focus(1, 0);
        draw(&mut rig, &mut text);
        rig.type_text("hi");
        draw(&mut rig, &mut text);
        assert_eq!(text, "hi");
    }

    #[test]
    fn line_height_px_sets_the_distance_between_lines() {
        let mut rig = Rig::new(320, 200).still();
        let mut text = "one\ntwo\nthree".to_string();
        rig.state.focus(1, 0);
        for _ in 0..3 {
            rig.frame(|ui| {
                TextArea::new(&mut text)
                    .line_height_px(26.0)
                    .show(ui, 1, Rect::new(10.0, 10.0, 280.0, 150.0))
                    .expect("area");
            });
        }
        let edit = rig.state.text_edit(1, 0).expect("edit");
        let view = edit.multiline.as_ref().expect("laid out");
        let lines = &view.layout().lines;
        assert!(
            (lines[1].top - lines[0].top - 26.0).abs() < 0.5,
            "{}",
            lines[1].top - lines[0].top
        );
    }

    #[test]
    fn an_area_reports_refused_characters() {
        let mut rig = Rig::new(320, 200).still();
        let mut text = String::new();
        rig.state.focus(1, 0);
        let show = |rig: &mut Rig, text: &mut String| {
            rig.frame(|ui| {
                TextArea::new(text)
                    .max_chars(2)
                    .show(ui, 1, Rect::new(10.0, 10.0, 280.0, 150.0))
                    .expect("area")
            })
        };
        show(&mut rig, &mut text);
        rig.type_text("abcd");
        let shown = show(&mut rig, &mut text);
        assert_eq!((text.as_str(), shown.refused), ("ab", 2));
    }

    #[test]
    fn an_area_font_sets_the_caret_height_and_a_right_click_moves_the_caret() {
        use crate::window::{MouseButton, PointerKind};
        let mut rig = Rig::new(300, 200);
        let mut text = "one two three four".to_string();
        let big = Font::new("Sans", 30.0);
        let show = |rig: &mut Rig, text: &mut String| {
            rig.frame(|ui| {
                TextArea::new(text)
                    .font(&big)
                    .context_menu(true)
                    .show(ui, 1, Rect::new(10.0, 10.0, 280.0, 150.0))
                    .expect("area");
            });
        };
        show(&mut rig, &mut text);
        rig.state.focus_at_end(1, 0);
        show(&mut rig, &mut text);
        show(&mut rig, &mut text);
        let bar = rig.state.ime_area.expect("caret");
        assert!(bar.height >= 30.0, "caret {} tall", bar.height);
        rig.send(WindowEvent::MouseButton {
            button: MouseButton::Right,
            pressed: true,
            modifiers: Modifiers::default(),
            x: 12.0,
            y: 20.0,
            click_count: 1,
            time: Default::default(),
            pointer: PointerKind::Mouse,
        });
        show(&mut rig, &mut text);
        assert_eq!(rig.state.text_edit(1, 0).expect("edit").caret(), 0);
    }
}
