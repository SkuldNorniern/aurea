//! An app as a struct: a text field, a list, a file picker, a menu and a second window.
//! Run with `cargo run --example app_tour`.

use aurea::app::{self, App, Context, WindowOptions};
use aurea::menu::MenuEntry;
use aurea::task::Task;
use aurea::ui::{Align, Button, TextField, Ui};
use aurea::{AureaResult, Rect, files};
use std::mem;
use std::path::PathBuf;

const OPEN: u32 = 1;
const ABOUT: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Id {
    Name,
    Add,
    Open,
    About,
    Quit,
    Item(usize),
}

#[derive(Default)]
struct Tour {
    name: String,
    items: Vec<String>,
    picking: Option<Task<Vec<PathBuf>>>,
}

impl Tour {
    fn pick(&mut self) -> AureaResult<()> {
        self.picking = Some(files::open_many(&[], None)?);
        Ok(())
    }
}

impl App<Id> for Tour {
    fn options(&self) -> WindowOptions {
        WindowOptions::new().title("Tour").size((480, 360))
    }

    fn start(&mut self, cx: &mut Context<'_>) -> AureaResult<()> {
        let mut file = cx.menu_bar()?.add_submenu("File")?;
        file.add(MenuEntry::new("Open...", OPEN))?;
        file.add(MenuEntry::new("About", ABOUT))?;
        Ok(())
    }

    fn draw(&mut self, ui: &mut Ui<'_, Id>, area: Rect) -> AureaResult<()> {
        if let Some(task) = &self.picking
            && let Some(paths) = task.try_take()
        {
            self.items
                .extend(paths.iter().map(|path| path.display().to_string()));
            self.picking = None;
        }

        let tall = ui.theme.control_height;
        let row = |n: f32| Rect::new(16.0, 16.0 + n * (tall + 8.0), area.width - 32.0, tall);
        let half = |n: f32, line: f32| {
            let width = (area.width - 40.0) / 2.0;
            Rect::new(16.0 + n * (width + 8.0), row(line).y, width, tall)
        };
        TextField::new(&mut self.name)
            .placeholder("Name")
            .show(ui, Id::Name, row(0.0))?;
        if Button::new("Add")
            .show(ui, Id::Add, half(0.0, 1.0))?
            .clicked
            && !self.name.is_empty()
        {
            self.items.push(mem::take(&mut self.name));
        }
        if Button::new("Open...")
            .show(ui, Id::Open, half(1.0, 1.0))?
            .clicked
        {
            self.pick()?;
        }
        if Button::new("About")
            .show(ui, Id::About, half(0.0, 2.0))?
            .clicked
        {
            app::open(About);
        }
        if Button::new("Quit")
            .show(ui, Id::Quit, half(1.0, 2.0))?
            .clicked
        {
            app::close();
        }

        let mut removed = None;
        for (index, (item, n)) in self.items.iter().zip(3_u16..).enumerate() {
            if Button::new(item)
                .show(ui, Id::Item(index), row(f32::from(n)))?
                .clicked
            {
                removed = Some(index);
            }
        }
        if let Some(index) = removed {
            self.items.remove(index);
            ui.keep_animating();
        }
        Ok(())
    }

    fn command(&mut self, command: u32, _: &mut Context<'_>) -> AureaResult<()> {
        match command {
            OPEN => self.pick()?,
            ABOUT => app::open(About),
            _ => {}
        }
        Ok(())
    }
}

struct About;

impl App for About {
    fn options(&self) -> WindowOptions {
        WindowOptions::new().title("About").size((280, 120))
    }

    fn draw(&mut self, ui: &mut Ui<'_>, area: Rect) -> AureaResult<()> {
        let fonts = ui.fonts();
        let color = ui.theme.palette.text;
        ui.text("An Aurea tour", area, &fonts.text, color, Align::Center)
    }
}

fn main() -> AureaResult<()> {
    app::run(Tour::default())
}
