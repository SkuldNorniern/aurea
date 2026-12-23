//! A title bar drawn by the app: title, window buttons, and a drag area.

use crate::AureaResult;
use crate::render::{Color, Point, Rect};
use crate::ui::accessibility::Role;
use crate::ui::frame::{Response, Ui};
use crate::ui::paint::Label;
use crate::ui::state::window_bar::BarAsk;
use crate::ui::state::{DRAG_SLOP, Sense, WidgetId};
use crate::ui::theme::Theme;

/// The room macOS's own buttons take at the bar's left.
const TRAFFIC_LIGHTS: f32 = 78.0;
/// The side of the square a button's mark is drawn in.
const MARK: f32 = 10.0;

/// How a [`WindowBar`] looks.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct WindowBarStyle {
    /// The bar.
    pub background: Color,
    /// The title and the buttons' marks.
    pub text: Color,
    /// Behind a button under the pointer.
    pub hover: Color,
    /// Behind a pressed button.
    pub pressed: Color,
    /// Behind the close button under the pointer.
    pub close: Color,
    /// The close button's mark under the pointer.
    pub on_close: Color,
    /// How wide each button is.
    pub button_width: f32,
    /// Space on both sides of the title.
    pub padding: f32,
}

crate::ui::builders::builders!(WindowBarStyle {
    background: Color,
    text: Color,
    hover: Color,
    pressed: Color,
    close: Color,
    on_close: Color,
    button_width: f32,
    padding: f32,
});

impl WindowBarStyle {
    /// Default style from the theme.
    pub fn new(theme: &Theme) -> Self {
        let p = theme.palette;
        Self {
            background: p.surface,
            text: p.text,
            hover: p.hover,
            pressed: p.pressed,
            close: Color::rgb(196, 43, 28),
            on_close: Color::rgb(255, 255, 255),
            button_width: 46.0,
            padding: 12.0,
        }
    }
}

/// A [`WindowBar`] as drawn.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct WindowBarSpace {
    /// The part left between the title and the buttons, for tabs, a search field or a menu.
    /// Widgets there get their own presses, empty space drags the window.
    pub free: Rect,
    /// Input on the bar itself.
    pub response: Response,
}

/// The title bar of a window with [`TitleBar::Custom`](crate::window::TitleBar::Custom), usually
/// along the top of the frame. A drag moves the window, a double click maximizes it and a right
/// click opens the window menu. On macOS the bar leaves room for the system buttons.
///
/// It reaches the window through [`UiState::sync_window`](crate::ui::UiState::sync_window), which
/// [`app::run`](crate::app::run) calls for you.
///
/// ```rust,no_run
/// # use aurea::ui::{Button, Ui, WindowBar};
/// # fn f(ui: &mut Ui<'_, u8>, area: aurea::Rect) -> aurea::AureaResult<()> {
/// let top = aurea::Rect::new(0.0, 0.0, area.width, 36.0);
/// let bar = WindowBar::new("Notes").show(ui, 1, top)?;
/// let at = aurea::Rect::new(bar.free.x, 4.0, 70.0, 28.0);
/// Button::new("New").show(ui, 2, at)?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug)]
#[must_use = "a widget does nothing until it is shown"]
pub struct WindowBar<'t> {
    title: &'t str,
    buttons: bool,
    style: Option<WindowBarStyle>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BarButton {
    Minimize,
    Maximize,
    Close,
}

impl BarButton {
    const ALL: [Self; 3] = [Self::Minimize, Self::Maximize, Self::Close];

    fn part(self) -> u16 {
        1 + self as u16
    }

    fn name(self, maximized: bool) -> &'static str {
        match self {
            Self::Minimize => "Minimize",
            Self::Maximize if maximized => "Restore",
            Self::Maximize => "Maximize",
            Self::Close => "Close",
        }
    }

    fn ask(self, maximized: bool) -> BarAsk {
        match self {
            Self::Minimize => BarAsk::Minimize,
            Self::Maximize => BarAsk::Maximize(!maximized),
            Self::Close => BarAsk::Close,
        }
    }
}

impl<'t> WindowBar<'t> {
    /// A bar with `title` at its left; an empty one draws none.
    pub fn new(title: &'t str) -> Self {
        Self {
            title,
            buttons: true,
            style: None,
        }
    }

    /// Whether to draw the minimize, maximize and close buttons; on by default. macOS draws its
    /// own either way.
    pub fn buttons(mut self, buttons: bool) -> Self {
        self.buttons = buttons;
        self
    }

    /// Sets the look; defaults to the theme's.
    pub fn style(mut self, style: WindowBarStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// Draws the bar in `rect`.
    pub fn show<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<WindowBarSpace> {
        let style = self.style.unwrap_or_else(|| WindowBarStyle::new(ui.theme));
        ui.state.bar.shown = true;
        ui.fill(rect, style.background)?;
        let response = drag(ui, id, rect);

        let mut left = rect.x;
        let mut right = rect.x + rect.width;
        if cfg!(target_os = "macos") && !ui.state.bar.fullscreen {
            left += TRAFFIC_LIGHTS;
        }
        if self.buttons && cfg!(any(windows, target_os = "linux")) {
            let width = style.button_width.min(rect.width.max(0.0) / 3.0);
            right -= width * 3.0;
            for (at, button) in (0u8..).zip(BarButton::ALL) {
                let x = right + width * f32::from(at);
                let at = Rect::new(x, rect.y, width, rect.height);
                show_button(ui, id, at, button, &style)?;
            }
        }
        if !self.title.is_empty() {
            let label = Label::new(self.title, style.text);
            let room = (right - left - style.padding).max(0.0);
            let width = label.width(ui).min(room);
            let at = Rect::new(left + style.padding, rect.y, width, rect.height);
            label.paint(ui, at)?;
            left = (left + width + style.padding * 2.0).min(right);
        }
        Ok(WindowBarSpace {
            free: Rect::new(left, rect.y, right - left, rect.height),
            response,
        })
    }
}

fn drag<Id: WidgetId>(ui: &mut Ui<'_, Id>, id: Id, rect: Rect) -> Response {
    let input = ui.interact_without_focus(id, 0, rect, Sense::Click, true);
    if ui.dragged_past(id, 0, input, DRAG_SLOP) {
        ui.state.move_window();
    } else if input.double_clicked {
        ui.state.bar.ask = Some(BarAsk::Maximize(!ui.state.bar.maximized));
    } else if input.secondary_clicked {
        ui.state.bar.ask = Some(BarAsk::Menu);
    }
    Response::new(rect, input)
}

fn show_button<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    rect: Rect,
    button: BarButton,
    style: &WindowBarStyle,
) -> AureaResult<()> {
    let maximized = ui.state.bar.maximized;
    let input = ui.interact_without_focus(id, button.part(), rect, Sense::Click, true);
    ui.accessible_description(
        id,
        button.part(),
        Role::Button,
        button.name(maximized),
        None,
    );
    if button == BarButton::Maximize {
        ui.state.bar.maximize = Some(rect);
    }
    if input.clicked {
        ui.state.bar.ask = Some(button.ask(maximized));
    }
    let closing = button == BarButton::Close && (input.hovered || input.held);
    let behind = match (input.held, input.hovered) {
        (true, _) if closing => Some(style.close.fade(0.8)),
        (_, true) if closing => Some(style.close),
        (true, _) => Some(style.pressed),
        (_, true) => Some(style.hover),
        _ => None,
    };
    if let Some(color) = behind {
        ui.fill(rect, color)?;
    }
    let ink = if closing { style.on_close } else { style.text };
    mark(ui, rect, button, maximized, ink)
}

/// The button's mark, on whole device pixels so its thin lines stay crisp.
fn mark<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    rect: Rect,
    button: BarButton,
    maximized: bool,
    ink: Color,
) -> AureaResult<()> {
    let scale = ui.scale();
    let snap = |v: f32| (v * scale).round() / scale;
    let thick = scale.round().max(1.0) / scale;
    let x = snap(rect.x + (rect.width - MARK) / 2.0);
    let y = snap(rect.y + (rect.height - MARK) / 2.0);
    let size = snap(MARK);
    match button {
        BarButton::Minimize => ui.fill(Rect::new(x, snap(y + size / 2.0), size, thick), ink),
        BarButton::Maximize if maximized => {
            let back = snap(size * 0.2);
            let front = size - back;
            ui.border(Rect::new(x, y + back, front, front), 0.0, thick, ink)?;
            // the window behind shows only its top and right
            ui.fill(Rect::new(x + back, y, front, thick), ink)?;
            ui.fill(Rect::new(x + size - thick, y, thick, front), ink)
        }
        BarButton::Maximize => ui.border(Rect::new(x, y, size, size), 0.0, thick, ink),
        BarButton::Close => {
            let (right, bottom) = (x + size, y + size);
            ui.line(Point::new(x, y), Point::new(right, bottom), thick, ink)?;
            ui.line(Point::new(right, y), Point::new(x, bottom), thick, ink)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::Button;
    use crate::ui::harness::Harness;

    const BAR: Rect = Rect::new(0.0, 0.0, 400.0, 36.0);

    fn asked(act: fn(&mut Harness<u32>)) -> Option<BarAsk> {
        let mut screen = Harness::<u32>::new((400, 100));
        let frame = |ui: &mut Ui<'_, u32>| {
            WindowBar::new("Notes").show(ui, 1, BAR).expect("bar");
            let at = Rect::new(150.0, 4.0, 60.0, 28.0);
            Button::new("New").show(ui, 2, at).expect("button");
        };
        screen.frame(frame);
        act(&mut screen);
        screen.frame(frame);
        screen.state_mut().bar.ask.take()
    }

    #[test]
    fn a_drag_moves_the_window_and_a_click_does_not() {
        let moved = asked(|screen| {
            screen.press(120.0, 18.0);
            screen.drag_to(140.0, 18.0);
        });
        assert_eq!(moved, Some(BarAsk::Move));
        assert_eq!(asked(|screen| screen.click(120.0, 18.0)), None);
    }

    #[test]
    fn a_double_click_maximizes() {
        let got = asked(|screen| screen.double_click(120.0, 18.0));
        assert_eq!(got, Some(BarAsk::Maximize(true)));
    }

    #[test]
    fn a_widget_in_the_bar_keeps_its_presses() {
        let got = asked(|screen| {
            screen.press(170.0, 18.0);
            screen.drag_to(190.0, 18.0);
        });
        assert_eq!(got, None);
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn the_last_button_closes() {
        assert_eq!(
            asked(|screen| screen.click(395.0, 18.0)),
            Some(BarAsk::Close)
        );
    }
}
