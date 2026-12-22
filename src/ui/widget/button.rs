//! A push button: a [`Surface`], an optional [`IconMark`], a [`Label`] and a [`FocusRing`].

use super::Widget;
use super::look::Look;
use super::repeat::fires;
use crate::AureaResult;
use crate::render::{Color, Font, Rect, glyph_ink_rows, shape_text};
use crate::ui::accessibility::Role;
use crate::ui::component::{FocusRing, StateColors};
use crate::ui::frame::{Align, Response, Ui};
use crate::ui::paint::{Component, IconMark, IconSource, Label, Surface, TextSize};
use crate::ui::state::{Sense, WidgetId};
use crate::ui::theme::Theme;

/// How a button stands out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Tone {
    /// Raised, for most actions.
    #[default]
    Normal,
    /// Filled with the accent: the action a view is for.
    Primary,
    /// No fill until hovered, for actions that should not compete.
    Quiet,
    /// Filled with the danger colour: for actions that cannot be undone.
    Danger,
}

/// How a button looks.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ButtonStyle {
    /// Fill colours by state.
    pub face: StateColors,
    /// Label colours by state.
    pub text: StateColors,
    /// The outline, faded out as the face lights up; `None` for none.
    pub border: Option<Color>,
    /// Corner radius.
    pub radius: f32,
    /// Label font size.
    pub text_size: TextSize,
    /// Space each side of the label.
    pub padding: f32,
    /// How far it sinks when pressed, in pixels.
    pub sink: f32,
}

crate::ui::builders::builders!(ButtonStyle {
    face: StateColors,
    text: StateColors,
    border: Option<Color>,
    radius: f32,
    text_size: TextSize,
    padding: f32,
    sink: f32,
});

impl ButtonStyle {
    /// A button style for `tone` from the theme.
    pub fn new(theme: &Theme, tone: Tone) -> Self {
        let p = theme.palette;
        let lit = |c: Color| c.mix(Color::rgba(255, 255, 255, c.a), 0.12);
        let deep = |c: Color| c.mix(Color::rgba(0, 0, 0, c.a), 0.18);
        let (face, text, border) = match tone {
            Tone::Normal => (
                StateColors::new(p.raised, p.hover, p.pressed),
                StateColors::same(p.text),
                Some(p.border),
            ),
            Tone::Primary => (
                StateColors::new(p.accent, lit(p.accent), deep(p.accent)),
                StateColors::same(p.on_accent),
                None,
            ),
            Tone::Quiet => (
                StateColors::new(p.hover.with_alpha(0), p.hover, p.pressed),
                StateColors::new(p.dim, p.text, p.text),
                None,
            ),
            Tone::Danger => (
                StateColors::new(p.danger, lit(p.danger), deep(p.danger)),
                StateColors::same(p.on_accent),
                None,
            ),
        };
        Self {
            face,
            text,
            border,
            radius: theme.radius,
            text_size: TextSize::Strong,
            padding: theme.padding * 1.2,
            sink: 0.5,
        }
    }
}

/// A button with a label.
///
/// ```rust,no_run
/// # use aurea::ui::{Button, Ui};
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let at = aurea::Rect::new(0.0, 0.0, 90.0, 30.0);
/// if Button::new("Delete").danger().show(ui, 1, at)?.clicked {
///     // delete
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug)]
#[must_use = "a widget does nothing until it is shown"]
pub struct Button<'t> {
    label: &'t str,
    icon: Option<IconSource<'t>>,
    tone: Tone,
    style: Option<ButtonStyle>,
    enabled: bool,
    selected: bool,
    font: Option<&'t Font>,
    align: Align,
    icon_size: Option<f32>,
    repeat: bool,
    on_press: bool,
    name: Option<&'t str>,
    tip: Option<&'t str>,
    toggled: Option<bool>,
    part: u16,
}

impl<'t> Button<'t> {
    /// A button showing `label`.
    pub fn new(label: &'t str) -> Self {
        Self {
            label,
            icon: None,
            tone: Tone::Normal,
            style: None,
            enabled: true,
            selected: false,
            font: None,
            align: Align::Center,
            icon_size: None,
            repeat: false,
            on_press: false,
            name: None,
            tip: None,
            toggled: None,
            part: 0,
        }
    }

    /// A button showing only an icon; give it a [`tooltip`](Self::tooltip) or an
    /// [`accessible_name`](Self::accessible_name), or screen readers find it unnamed.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{Button, Ui};
    /// # use aurea::render::Icon;
    /// # fn f(ui: &mut Ui<'_, u8>, brush: bool) -> aurea::AureaResult<()> {
    /// let at = aurea::Rect::new(0.0, 0.0, 32.0, 32.0);
    /// Button::icon_only(Icon::Brush)
    ///     .quiet()
    ///     .toggle(brush)
    ///     .tooltip("Brush (B)")
    ///     .show(ui, 1, at)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn icon_only(icon: impl Into<IconSource<'t>>) -> Self {
        Self::new("").icon(icon)
    }

    /// An icon before the label.
    pub fn icon(mut self, icon: impl Into<IconSource<'t>>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// Drawn held down, for the current tool in a tool strip.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// A toggle button, on or off: drawn held down when on, and exposed to assistive technology
    /// as pressed or not. Flip your own state when it reports a click, by mouse, key or action.
    pub fn toggle(mut self, on: bool) -> Self {
        self.selected = on;
        self.toggled = Some(on);
        self
    }

    /// The name assistive technology reads, for a button whose face is no text. Defaults to the
    /// label, or for an icon-only button to its [`tooltip`](Self::tooltip).
    pub fn accessible_name(mut self, name: &'t str) -> Self {
        self.name = Some(name);
        self
    }

    /// Shows `text` under the button while the pointer rests on it. Also its accessible name when
    /// it has neither a label nor an [`accessible_name`](Self::accessible_name).
    pub fn tooltip(mut self, text: &'t str) -> Self {
        self.tip = Some(text);
        self
    }

    /// Sets the tone.
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    /// Uses the primary tone.
    pub fn primary(self) -> Self {
        self.tone(Tone::Primary)
    }

    /// Uses the quiet tone.
    pub fn quiet(self) -> Self {
        self.tone(Tone::Quiet)
    }

    /// Uses the danger tone.
    pub fn danger(self) -> Self {
        self.tone(Tone::Danger)
    }

    /// A look of its own instead of the tone's.
    pub fn style(mut self, style: ButtonStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// A disabled button is drawn faded and takes no input.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The label's font instead of the style's.
    pub fn font(mut self, font: &'t Font) -> Self {
        self.font = Some(font);
        self
    }

    /// Where the icon and label sit across it; the middle by default.
    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// The icon's size instead of one from the text size.
    pub fn icon_size(mut self, size: f32) -> Self {
        self.icon_size = Some(size.max(0.0));
        self
    }

    /// Clicks as it is pressed, then again and again while held, as a key does: for steps and
    /// scroll arrows.
    pub fn repeat(mut self, repeat: bool) -> Self {
        self.repeat = repeat;
        self
    }

    /// Clicks as it is pressed instead of as it is let go, for tool strips that should feel
    /// instant. Enter and Space still click it.
    pub fn on_press(mut self, on_press: bool) -> Self {
        self.on_press = on_press;
        self
    }

    /// The width the icon and label need, with the style's padding each side.
    pub fn width<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> f32 {
        let style = self
            .style
            .unwrap_or_else(|| ButtonStyle::new(ui.theme, self.tone));
        let text = if self.label.is_empty() {
            0.0
        } else {
            self.label(&style, Color::rgb(0, 0, 0)).width(ui)
        };
        let size = self.icon_size.unwrap_or_else(|| icon_size(ui));
        let icon = match self.icon {
            Some(_) if text > 0.0 => size + style.padding * 0.5,
            Some(_) => size,
            None => 0.0,
        };
        icon + text + style.padding * 2.0
    }

    fn label(&self, style: &ButtonStyle, color: Color) -> Label<'t> {
        let label = Label::new(self.label, color)
            .size(style.text_size)
            .align(self.align);
        match self.font {
            Some(font) => label.font(font),
            None => label,
        }
    }

    /// Draws as part `part` of its id, for a widget with several.
    pub(crate) const fn part(mut self, part: u16) -> Self {
        self.part = part;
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

fn icon_size<Id: WidgetId>(ui: &Ui<'_, Id>) -> f32 {
    (ui.theme.text_size * 1.35).round()
}

/// What a [`Button`] draws, from [`Button::look`].
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct ButtonParts<'t> {
    /// The label; empty for an icon-only button.
    pub label: &'t str,
    /// The icon before the label.
    pub icon: Option<IconSource<'t>>,
    /// Drawn held down, for the current tool in a tool strip.
    pub selected: bool,
    /// The style it draws with, its tone's unless one was given, selected already applied.
    pub style: ButtonStyle,
    /// Where the icon and label sit across it.
    pub align: Align,
    /// The icon's size, when one was set.
    pub icon_size: Option<f32>,
    /// The label's font, when one was set.
    pub font: Option<&'t Font>,
}

impl<'t> Button<'t> {
    /// Takes the input as [`Button::show`] does and works out what it would draw, without
    /// drawing: the app draws it, or [`Look::paint_default`] does, or its pieces
    /// [`Look::paint_surface`] and [`Look::paint_label`].
    pub fn look<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> Look<ButtonParts<'t>> {
        let input = ui.interact(id, self.part, rect, Sense::Click, self.enabled);
        let mut response = Response::new(rect, input);
        if self.repeat || self.on_press {
            let keyed = input.clicked && ui.keyed_clicks(id, self.part) > 0;
            let fired = if self.repeat {
                fires(ui, id, self.part, input.held && self.enabled) > 0.0
            } else {
                ui.press(id, self.part).is_some()
            };
            response.clicked = keyed || (fired && self.enabled);
        }
        let name = match (self.name, self.label, self.tip) {
            (Some(name), ..) => name,
            (None, "", Some(tip)) => tip,
            _ => self.label,
        };
        ui.accessible_description(id, self.part, Role::Button, name, None);
        if let Some(on) = self.toggled {
            ui.with_accessible(id, self.part, |node| node.set_toggled(on.into()));
        }
        if let Some(tip) = self.tip {
            if tip != name {
                ui.with_accessible(id, self.part, |node| node.set_description(tip));
            }
            ui.tooltip(&response, tip);
        }
        let mut state = ui.eased(id, self.part, input);
        let mut style = self
            .style
            .unwrap_or_else(|| ButtonStyle::new(ui.theme, self.tone));
        if self.selected {
            state.press = state.press.max(1.0);
            style.sink = 0.0;
            style.text = StateColors::same(ui.theme.palette.accent);
        }
        Look {
            rect,
            state,
            held_at: ui.held_at(id, self.part),
            response,
            parts: ButtonParts {
                label: self.label,
                icon: self.icon,
                selected: self.selected,
                style,
                align: self.align,
                icon_size: self.icon_size,
                font: self.font,
            },
        }
    }
}

impl Look<ButtonParts<'_>> {
    /// The rect inside the focus ring that sinks as it is pressed.
    pub fn body(&self) -> Rect {
        self.rect.inset(self.state.press * self.parts.style.sink)
    }

    /// The button's own look: the surface, then the icon and label.
    pub fn paint_default<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        self.paint_surface(ui)?;
        self.paint_label(ui)
    }

    /// The focus ring and the face, with its border.
    pub fn paint_surface<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        let (state, style) = (self.state, &self.parts.style);
        FocusRing::new(ui.theme, style.radius, state.focus).paint(ui, self.rect)?;
        let mut surface = Surface::new(style.face.at(state)).radius(style.radius);
        if let Some(border) = style.border {
            let shown = border.fade(state.enabled * (1.0 - state.hover));
            surface = surface.border(ui.theme.border_width, shown);
        }
        surface.paint(ui, self.body())
    }

    /// The icon and label in the style's text colour.
    pub fn paint_label<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        let parts = &self.parts;
        let style = &parts.style;
        let body = self.body();
        let ink = style.text.at(self.state);
        let inner = body.inset_xy(style.padding * 0.5, 0.0);
        let Some(icon) = parts.icon else {
            let nudge = symbol_nudge(ui, parts.label, parts.font, style.text_size);
            return parts.label(ink).paint(
                ui,
                Rect::new(inner.x, inner.y + nudge, inner.width, inner.height),
            );
        };
        let size = parts
            .icon_size
            .unwrap_or_else(|| icon_size(ui))
            .min(body.height - 4.0)
            .max(0.0);
        let label_w = if parts.label.is_empty() {
            0.0
        } else {
            parts.label(ink).width(ui) + style.padding * 0.5
        };
        let edge = style.padding * 0.5;
        let spare = body.width - size - label_w;
        let x = body.x
            + match parts.align {
                Align::Start | Align::Stretch => edge,
                Align::Center => (spare / 2.0).max(edge),
                Align::End => (spare - edge).max(edge),
            };
        let y = body.y + (body.height - size) / 2.0;
        IconMark::new(icon, ink).paint(ui, Rect::new(x, y, size, size))?;
        if label_w > 0.0 {
            let start = x + size + style.padding * 0.5;
            let text = Rect::new(
                start,
                body.y,
                (body.x + body.width - start).max(0.0),
                body.height,
            );
            parts.label(ink).align(Align::Start).paint(ui, text)?;
        }
        Ok(())
    }
}

impl<'t> ButtonParts<'t> {
    fn label(&self, color: Color) -> Label<'t> {
        let label = Label::new(self.label, color)
            .size(self.style.text_size)
            .align(self.align);
        match self.font {
            Some(font) => label.font(font),
            None => label,
        }
    }
}

impl<Id: WidgetId> Widget<Id> for Button<'_> {
    fn show(self, ui: &mut Ui<'_, Id>, id: Id, rect: Rect) -> AureaResult<Response> {
        let look = self.look(ui, id, rect);
        look.paint_default(ui)?;
        Ok(look.response)
    }
}

/// How far to move a label of one symbol, such as `×` or `↑`, so its ink rather than its line
/// box is centred. Symbols sit around the middle of lowercase letters, below the line's middle.
fn symbol_nudge<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    label: &str,
    font: Option<&Font>,
    size: TextSize,
) -> f32 {
    let mut chars = label.chars();
    let (Some(symbol), None) = (chars.next(), chars.next()) else {
        return 0.0;
    };
    if symbol.is_alphanumeric() {
        return 0.0;
    }
    let fonts = ui.fonts();
    let font = font.unwrap_or_else(|| fonts.of(size));
    let Ok(shaped) = shape_text(label, font) else {
        return 0.0;
    };
    let [glyph] = shaped.glyphs.as_slice() else {
        return 0.0;
    };
    let Ok(Some((top, rows))) = glyph_ink_rows(glyph.face, glyph.id, font.size) else {
        return 0.0;
    };
    // the baseline sits (ascent - descent) / 2 below the line's middle; the ink's middle sits
    // this far above the baseline
    let ink_middle = -(top as f32 + rows as f32 / 2.0);
    ink_middle - (shaped.ascent - shaped.descent) / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::rig::Rig;
    use crate::window::{KeyCode, WindowEvent};

    #[test]
    fn lifting_after_a_long_press_clicks_nothing() {
        let mut rig = Rig::new(120, 40);
        let at = Rect::new(0.0, 0.0, 120.0, 40.0);
        let show = |rig: &mut Rig| {
            rig.frame(|ui| Button::new("Add").show(ui, 1, at).expect("draw").clicked)
        };
        show(&mut rig);
        rig.at(20, 20);
        rig.button(20, 20, true);
        show(&mut rig);
        rig.send(WindowEvent::LongPress { x: 20.0, y: 20.0 });
        show(&mut rig);
        rig.button(20, 20, false);
        assert!(!show(&mut rig));
    }

    #[test]
    fn on_press_clicks_as_it_goes_down_and_enter_still_clicks() {
        let mut rig = Rig::new(120, 40);
        let at = Rect::new(0.0, 0.0, 120.0, 40.0);
        let show = |rig: &mut Rig| {
            rig.frame(|ui| {
                Button::new("Add")
                    .on_press(true)
                    .show(ui, 1, at)
                    .expect("draw")
                    .clicked
            })
        };
        show(&mut rig);
        rig.at(20, 20);
        show(&mut rig);
        rig.button(20, 20, true);
        assert!(show(&mut rig), "down");
        assert!(!show(&mut rig), "held");
        rig.button(20, 20, false);
        assert!(!show(&mut rig), "up");
        rig.key(KeyCode::Tab);
        show(&mut rig);
        rig.key(KeyCode::Enter);
        assert!(show(&mut rig), "Enter");
    }

    #[test]
    fn a_pointer_click_does_not_swallow_enter_on_another_button() {
        for on_press in [false, true] {
            let mut rig = Rig::new(120, 40);
            let (a, b) = (
                Rect::new(0.0, 0.0, 60.0, 40.0),
                Rect::new(60.0, 0.0, 60.0, 40.0),
            );
            let show = |rig: &mut Rig| {
                rig.frame(|ui| {
                    let first = Button::new("A").on_press(on_press).show(ui, 1, a);
                    let second = Button::new("B").on_press(on_press).show(ui, 2, b);
                    (first.expect("a").clicked, second.expect("b").clicked)
                })
            };
            show(&mut rig);
            rig.key(KeyCode::Tab);
            show(&mut rig);
            rig.at(90, 20);
            show(&mut rig);
            rig.key(KeyCode::Enter);
            if on_press {
                rig.button(90, 20, true);
            } else {
                rig.click(90, 20);
            }
            assert_eq!(show(&mut rig), (true, true), "on_press {on_press}");
        }
    }

    #[test]
    fn two_clicks_before_a_frame_make_one_clicked_and_a_count_of_two() {
        let mut rig = Rig::new(120, 40);
        let at = Rect::new(0.0, 0.0, 120.0, 40.0);
        let show = |rig: &mut Rig| {
            rig.frame(|ui| {
                let clicked = Button::new("Add").show(ui, 1, at).expect("draw").clicked;
                (clicked, ui.click_count(1, 0))
            })
        };
        show(&mut rig);
        rig.at(20, 20);
        show(&mut rig);
        rig.click(20, 20);
        rig.click(20, 20);
        assert_eq!(show(&mut rig), (true, 2));
        assert_eq!(show(&mut rig), (false, 0), "a frame later");
    }

    #[cfg(feature = "accessibility")]
    #[test]
    fn a_toggle_button_flips_and_reads_the_same_by_mouse_key_and_action() {
        use crate::ui::accessibility::Toggled;
        use crate::ui::state::Key;
        let mut rig = Rig::new(120, 40);
        rig.state.set_accessibility_snapshots(true);
        let at = Rect::new(0.0, 0.0, 120.0, 40.0);
        let mut bold = false;
        let show = |rig: &mut Rig, bold: &mut bool| {
            rig.frame(|ui| {
                if Button::new("Bold")
                    .toggle(*bold)
                    .show(ui, 1, at)
                    .expect("draw")
                    .clicked
                {
                    *bold = !*bold;
                }
            });
            // the next frame shows the state the click set
            rig.frame(|ui| {
                Button::new("Bold")
                    .toggle(*bold)
                    .show(ui, 1, at)
                    .expect("draw");
            });
            let tree = rig.state.accessibility_snapshot();
            tree.find(Role::Button, "Bold").and_then(|n| n.toggled())
        };
        let read = |on: bool| Some(Toggled::from(on));
        assert_eq!(show(&mut rig, &mut bold), read(false));
        rig.at(20, 20);
        show(&mut rig, &mut bold);
        rig.click(20, 20);
        assert_eq!(show(&mut rig, &mut bold), read(true), "mouse");
        assert!(bold);
        rig.key(KeyCode::Enter);
        assert_eq!(show(&mut rig, &mut bold), read(false), "key");
        assert!(!bold);
        rig.state.clicked.push(Key::new(1, 0));
        assert_eq!(show(&mut rig, &mut bold), read(true), "action");
        assert!(bold);
    }

    #[test]
    fn align_moves_the_label_across() {
        let first_ink = |align: Align| {
            let mut rig = Rig::new(120, 40);
            rig.frame(|ui| {
                Button::new("Add")
                    .align(align)
                    .show(ui, 1, Rect::new(0.0, 0.0, 120.0, 40.0))
                    .expect("draw")
            });
            (4..116)
                .find(|&x| rig.pixel(x, 20) != rig.pixel(x, 8))
                .expect("ink")
        };
        let (start, middle, end) = (
            first_ink(Align::Start),
            first_ink(Align::Center),
            first_ink(Align::End),
        );
        assert!(start < middle && middle < end, "{start} {middle} {end}");
        assert!(start < 20, "{start}");
    }

    #[test]
    fn look_takes_the_input_and_leaves_the_drawing_to_the_app() {
        let mut rig = Rig::new(120, 40);
        let at = Rect::new(0.0, 0.0, 120.0, 40.0);
        let show = |rig: &mut Rig| {
            rig.frame(|ui| {
                let add = Button::new("Add").look(ui, 1, at);
                ui.fill(add.rect, Color::rgb(0, 200, 0)).expect("fill");
                add
            })
        };
        assert_eq!(show(&mut rig).held_at, None);
        assert_eq!(
            rig.pixel(60, 20),
            [0, 200, 0, 255],
            "the app's look, not the default"
        );
        rig.at(30, 12);
        let _ = show(&mut rig);
        rig.button(30, 12, true);
        let held = show(&mut rig).held_at.expect("held");
        assert_eq!((held.x, held.y), (30.0, 12.0));
        rig.button(30, 12, false);
        let add = show(&mut rig);
        assert_eq!(add.held_at, None, "let go");
        assert!(add.response.clicked);
    }

    // The built-in face alone sits a pixel low; this wants an installed font.
    #[cfg(feature = "system-fonts")]
    #[test]
    fn one_symbol_labels_sit_in_the_middle() {
        let font = Font::new("Tuffy", 14.0);
        for symbol in ["\u{d7}", "\u{2191}", "+", "A"] {
            let mut rig = Rig::new(30, 30);
            rig.frame(|ui| {
                Button::new(symbol)
                    .quiet()
                    .font(&font)
                    .show(ui, 1, Rect::new(0.0, 0.0, 30.0, 30.0))
                    .expect("draw");
            });
            let inked: Vec<u32> = (0..30)
                .filter(|&y| (0..30).any(|x| rig.pixel(x, y)[1] > 60))
                .collect();
            let (top, bottom) = (inked[0], inked[inked.len() - 1] + 1);
            let off = (top + bottom) as f32 / 2.0 - 15.0;
            // letters keep the line's middle, which fonts place a pixel apart
            let room = if symbol == "A" { 1.0 } else { 0.5 };
            assert!(
                off.abs() <= room,
                "{symbol} ink {top}..{bottom}, {off} off centre"
            );
        }
    }
}
