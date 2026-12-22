//! A pager: a dot per page in a row, the current one drawn long.

use super::Widget;
use super::look::Look;
use crate::AureaResult;
use crate::render::{Color, Rect};
use crate::ui::component::FocusRing;
use crate::ui::frame::{Eased, Response, Ui};
use crate::ui::paint::{Component, Surface};
use crate::ui::state::{Channel, Sense, WidgetId};
use crate::ui::theme::Theme;
use crate::window::{CursorIcon, KeyCode};

/// How a pager looks.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct PagerStyle {
    /// Dot colour.
    pub dot: Color,
    /// Dot colour under the pointer.
    pub hover: Color,
    /// Colour of the current page's dot.
    pub current: Color,
    /// Dot diameter.
    pub size: f32,
    /// How long the current page's dot is, in dots.
    pub stretch: f32,
    /// Space between dots.
    pub gap: f32,
}

crate::ui::builders::builders!(PagerStyle {
    dot: Color,
    hover: Color,
    current: Color,
    size: f32,
    stretch: f32,
    gap: f32,
});

impl PagerStyle {
    /// Default style from the theme.
    pub fn new(theme: &Theme) -> Self {
        let p = theme.palette;
        Self {
            dot: p.faint.fade(0.6),
            hover: p.dim,
            current: p.accent,
            size: 7.0,
            stretch: 2.6,
            gap: 7.0,
        }
    }
}

/// `count` pages, `page` the one showing. Past the pages, no dot is current, and the value is left
/// as it is until a click or a key. With no pages nothing is drawn.
///
/// ```rust,no_run
/// # use aurea::ui::{Pager, Ui};
/// # fn f(ui: &mut Ui<'_, u8>, page: &mut usize) -> aurea::AureaResult<()> {
/// let at = aurea::Rect::new(0.0, 0.0, 120.0, 20.0);
/// Pager::new(5, page).show(ui, 1, at)?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
#[must_use = "a widget does nothing until it is shown"]
pub struct Pager<'v> {
    count: usize,
    page: &'v mut usize,
    style: Option<PagerStyle>,
}

impl<'v> Pager<'v> {
    /// Creates a pager for `count` pages, showing `page`.
    pub fn new(count: usize, page: &'v mut usize) -> Self {
        Self {
            count,
            page,
            style: None,
        }
    }

    /// Sets the look; defaults to the theme's.
    pub fn style(mut self, style: PagerStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// Draws the pager in `rect`.
    pub fn show<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<Response> {
        Widget::show(self, ui, id, rect)
    }
}

/// One dot of a [`Pager`], for its painter.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct PagerDot {
    /// Its rect, longer as it takes the current page.
    pub rect: Rect,
    /// How far it is the current page, 0 away to 1 current, eased.
    pub current: f32,
    /// The pointer is over it.
    pub hovered: bool,
}

/// What a [`Pager`] draws, from [`Pager::look`].
///
/// The dots are one [`Look`] between them, each a [`PagerDot`] in `dots`, from the left.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct PagerParts {
    /// The dots, from the left.
    pub dots: Vec<PagerDot>,
    /// The focus ring round the row of dots.
    pub focus_ring: Rect,
    /// The style it draws with, the theme's unless one was given.
    pub style: PagerStyle,
}

impl<'v> Pager<'v> {
    /// Takes the input as [`Pager::show`] does and works out what it would draw, without drawing:
    /// the app draws it, or [`Look::paint_default`] does, or its pieces [`Look::paint_dot`] and
    /// [`Look::paint_focus`]. With no pages there is nothing to draw.
    pub fn look<Id: WidgetId>(self, ui: &mut Ui<'_, Id>, id: Id, rect: Rect) -> Look<PagerParts> {
        let style = self.style.unwrap_or_else(|| PagerStyle::new(ui.theme));
        let input = ui.interact(id, 0, rect, Sense::Adjust, self.count > 1);
        let mut response = Response::new(rect, input);
        let mut dots = Vec::with_capacity(self.count);
        if self.count == 0 {
            return Look {
                rect,
                state: Eased::default(),
                held_at: None,
                response,
                parts: PagerParts {
                    dots,
                    focus_ring: rect,
                    style,
                },
            };
        }
        let last = self.count - 1;
        let mut to = (*self.page).min(last);
        if input.focused {
            for (key, _) in ui.keys() {
                match key {
                    KeyCode::Right => to = (to + 1).min(last),
                    KeyCode::Left => to = to.saturating_sub(1),
                    KeyCode::Home => to = 0,
                    KeyCode::End => to = last,
                    _ => {}
                }
            }
        }
        #[allow(clippy::cast_precision_loss)]
        let total = style.size * (style.stretch + last as f32) + style.gap * last as f32;
        let mut x = rect.center().x - total / 2.0;
        let y = rect.center().y - style.size / 2.0;
        let rate = ui.theme.motion.slide;
        for i in 0..self.count {
            let part = 1 + u16::try_from(i).unwrap_or(u16::MAX - 1);
            let on = ui.animate(
                id,
                part,
                Channel::Value,
                f32::from(u8::from(i == *self.page)),
                rate,
            );
            let w = style.size * (1.0 + (style.stretch - 1.0) * on);
            let dot = Rect::new(x, y, w, style.size);
            x += w + style.gap;
            let reach = dot.inset(-style.gap / 2.0);
            let hit = ui.interact(id, part, reach, Sense::Hover, true);
            if hit.hovered {
                ui.set_cursor(CursorIcon::Pointer);
            }
            if ui.press(id, part).is_some() {
                to = i;
            }
            dots.push(PagerDot {
                rect: dot,
                current: on,
                hovered: hit.hovered,
            });
        }
        let state = ui.eased(id, 0, input);
        if to != *self.page {
            *self.page = to;
            response.changed = true;
            ui.mark_changed();
        }
        Look {
            rect,
            state,
            held_at: ui.held_at(id, 0),
            response,
            parts: PagerParts {
                dots,
                focus_ring: Rect::new(
                    rect.center().x - total / 2.0 - 6.0,
                    y - 6.0,
                    total + 12.0,
                    style.size + 12.0,
                ),
                style,
            },
        }
    }
}

impl Look<PagerParts> {
    /// Every dot from the left, then the focus ring. Nothing with no pages.
    pub fn paint_default<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        if self.parts.dots.is_empty() {
            return Ok(());
        }
        for i in 0..self.parts.dots.len() {
            self.paint_dot(ui, i)?;
        }
        self.paint_focus(ui)
    }

    /// Dot `i`, in the hover colour under the pointer, and mixed towards the current colour as it
    /// takes the current page.
    pub fn paint_dot<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, i: usize) -> AureaResult<()> {
        let Some(dot) = self.parts.dots.get(i) else {
            return Ok(());
        };
        let style = &self.parts.style;
        let rest = if dot.hovered { style.hover } else { style.dot };
        Surface::new(rest.mix(style.current, dot.current))
            .pill()
            .paint(ui, dot.rect)
    }

    /// The focus ring round the row of dots, from the keyboard only.
    pub fn paint_focus<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        FocusRing::new(ui.theme, self.rect.height / 2.0, self.state.focus)
            .paint(ui, self.parts.focus_ring)
    }
}

impl<Id: WidgetId> Widget<Id> for Pager<'_> {
    fn show(self, ui: &mut Ui<'_, Id>, id: Id, rect: Rect) -> AureaResult<Response> {
        let look = self.look(ui, id, rect);
        look.paint_default(ui)?;
        Ok(look.response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{CpuRasterizer, Renderer};
    use crate::ui::UiState;
    use crate::ui::rig::Rig;
    use crate::ui::state::Key;
    use crate::window::{Modifiers, MouseButton, PointerKind, WindowEvent};

    #[test]
    fn a_dot_click_goes_there_and_the_arrows_step() {
        let theme = Theme::dark();
        let mut raster = CpuRasterizer::with_size((200, 30));
        let mut state = UiState::<u8>::new();
        state.set_reduced_motion(true);
        let mut page = 0;
        let mut frame = |state: &mut UiState<u8>, page: &mut usize| {
            let mut ctx = raster.begin_frame().expect("frame");
            {
                let mut ui = state.frame(&mut *ctx, &theme);
                Pager::new(4, page)
                    .show(&mut ui, 1, Rect::new(0.0, 0.0, 200.0, 30.0))
                    .expect("draw");
            }
            drop(ctx);
            raster.end_frame().expect("end");
        };
        frame(&mut state, &mut page);
        state.handle(&WindowEvent::MouseButton {
            button: MouseButton::Left,
            pressed: true,
            modifiers: Modifiers::default(),
            x: 128.0,
            y: 15.0,
            click_count: 1,
            time: Default::default(),
            pointer: PointerKind::Mouse,
        });
        frame(&mut state, &mut page);
        assert_eq!(page, 3);
        state.give_focus(Some(Key::new(1, 0)));
        state.handle(&WindowEvent::KeyInput {
            key: KeyCode::Left,
            pressed: true,
            modifiers: Modifiers::default(),
        });
        frame(&mut state, &mut page);
        assert_eq!(page, 2);
    }

    #[test]
    fn look_paints_the_dots_and_still_goes_to_the_one_pressed() {
        let mut rig = Rig::new(200, 30).still();
        let at = Rect::new(0.0, 0.0, 200.0, 30.0);
        let mut page = 0;
        let show = |rig: &mut Rig, page: &mut usize| {
            rig.frame(|ui| {
                let pager = Pager::new(4, page).look(ui, 1, at);
                for dot in &pager.parts.dots {
                    ui.fill(dot.rect, Color::rgb(0, 200, 0)).expect("draw");
                }
                pager.response
            })
        };
        show(&mut rig, &mut page);
        assert_eq!(
            rig.pixel(79, 15),
            [0, 200, 0, 255],
            "the app's dot, not the default"
        );
        rig.at(128, 15);
        show(&mut rig, &mut page);
        rig.button(128, 15, true);
        show(&mut rig, &mut page);
        assert_eq!(page, 3, "the press still goes to that page");
    }
}
