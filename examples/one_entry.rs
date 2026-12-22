//! A small [`App`] run through `app::run`, the start-up path every platform shares. Shows the
//! window size and a press counter. Run with `cargo run --example one_entry`.

use aurea::AureaResult;
use aurea::app::{self, App};
use aurea::render::Rect;
use aurea::ui::{Align, Button, Ui};

struct Presses(u32);

impl App for Presses {
    fn draw(&mut self, ui: &mut Ui<'_>, area: Rect) -> AureaResult<()> {
        let fonts = ui.fonts();
        let color = ui.theme.palette.text;
        let line = Rect::new(16.0, 16.0, area.width - 32.0, 24.0);
        ui.text_fmt(
            format_args!(
                "{:.0} by {:.0}, pressed {} times",
                area.width, area.height, self.0
            ),
            line,
            &fonts.text,
            color,
            Align::Start,
        )?;
        let button = Rect::new(16.0, 52.0, 160.0, ui.theme.control_height);
        if Button::new("Press").show(ui, 1, button)?.clicked {
            self.0 += 1;
        }
        Ok(())
    }
}

fn main() -> AureaResult<()> {
    app::run(Presses(0))
}
