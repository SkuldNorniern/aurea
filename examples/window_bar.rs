//! A window whose app draws the title bar, with a button in it.
//! Run with `cargo run --example window_bar`.

use aurea::app::{self, App, WindowOptions};
use aurea::ui::{Button, Label, Ui, WindowBar};
use aurea::window::TitleBar;
use aurea::{AureaResult, Rect};

#[derive(Default)]
struct Notes {
    notes: u32,
}

impl App for Notes {
    fn options(&self) -> WindowOptions {
        WindowOptions::new()
            .title("Notes")
            .size((640, 400))
            .title_bar(TitleBar::Custom)
    }

    fn draw(&mut self, ui: &mut Ui<'_>, area: Rect) -> AureaResult<()> {
        let bar = WindowBar::new("Notes").show(ui, 1, Rect::new(0.0, 0.0, area.width, 36.0))?;
        let at = Rect::new(bar.free.x, 4.0, 64.0, 28.0);
        if Button::new("New").show(ui, 2, at)?.clicked {
            self.notes += 1;
        }
        let text = format!("{} notes", self.notes);
        let ink = ui.theme.palette.text;
        Label::new(&text, ink).paint(ui, Rect::new(16.0, 52.0, area.width - 32.0, 24.0))
    }
}

fn main() -> AureaResult<()> {
    app::run(Notes::default())
}
