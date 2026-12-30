//! __TITLE__: the app, the same on the desktop, Android and iOS.

use aurea::app::App;
use aurea::ui::{Align, Button, Ui};
use aurea::{AureaResult, Rect};

const TAP: u32 = 1;

/// What the app keeps between frames.
#[derive(Default)]
pub struct Counter {
    taps: u32,
}

impl App for Counter {
    fn draw(&mut self, ui: &mut Ui<'_>, area: Rect) -> AureaResult<()> {
        let palette = ui.theme.palette;
        let fonts = ui.fonts();
        let row = |y: f32, h: f32| {
            Rect::new(area.x + 20.0, area.y + y, (area.width - 40.0).max(160.0), h)
        };
        let title = row(20.0, 32.0);
        ui.text("__TITLE__", title, &fonts.strong, palette.text, Align::Start)?;
        let taps = format!("Tapped {} times", self.taps);
        let line = row(64.0, 24.0);
        ui.text(&taps, line, &fonts.text, palette.dim, Align::Start)?;
        let button = Rect::new(area.x + 20.0, area.y + 100.0, 160.0, 48.0);
        if Button::new("Tap").primary().show(ui, TAP, button)?.clicked {
            self.taps += 1;
        }
        Ok(())
    }
}
