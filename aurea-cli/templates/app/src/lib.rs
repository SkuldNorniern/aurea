//! __TITLE__: the app, the same on the desktop, Android and iOS.

use aurea::ui::{Align, Button, Theme, Ui};
use aurea::{AureaResult, Rect};

const TAP: u64 = 1;

/// The look the app starts with.
pub fn theme() -> Theme {
    Theme::dark()
}

/// What the app keeps between frames.
#[derive(Default)]
pub struct App {
    taps: u32,
}

impl App {
    /// Draws one frame, `width` by `height` logical pixels.
    pub fn frame(&mut self, ui: &mut Ui<'_, u64>, width: f32, _height: f32) -> AureaResult<()> {
        let palette = ui.theme.palette;
        let fonts = ui.fonts();
        let row = |y: f32, h: f32| Rect::new(20.0, y, (width - 40.0).max(160.0), h);
        ui.text("__TITLE__", row(20.0, 32.0), &fonts.strong, palette.text, Align::Start)?;
        let taps = format!("Tapped {} times", self.taps);
        ui.text(&taps, row(64.0, 24.0), &fonts.text, palette.dim, Align::Start)?;
        let button = Rect::new(20.0, 100.0, 160.0, 48.0);
        if Button::new("Tap").primary().show(ui, TAP, button)?.clicked {
            self.taps += 1;
        }
        Ok(())
    }
}
