//! Shows an image and plays an animated GIF, PNG or WebP.
//! Run with `cargo run --example image_viewer -- picture.gif`.

use std::env;
use std::path::PathBuf;

use aurea::app::{self, App, WindowOptions};
use aurea::task::Task;
use aurea::ui::{AsyncImage, Button, Ui};
use aurea::{AureaResult, Rect, files};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Id {
    Image,
    Open,
    Pause,
    Restart,
}

#[derive(Default)]
struct Viewer {
    image: Option<AsyncImage>,
    picking: Option<Task<Vec<PathBuf>>>,
}

impl App<Id> for Viewer {
    fn options(&self) -> WindowOptions {
        WindowOptions::new().title("Image viewer").size((480, 360))
    }

    fn draw(&mut self, ui: &mut Ui<'_, Id>, area: Rect) -> AureaResult<()> {
        if let Some(task) = &self.picking
            && let Some(paths) = task.try_take()
        {
            if let Some(path) = paths.first() {
                self.image = Some(AsyncImage::from_path(path));
            }
            self.picking = None;
        }

        let tall = ui.theme.control_height;
        let button = |n: f32| Rect::new(16.0 + n * 108.0, 16.0, 100.0, tall);
        if Button::new("Open...")
            .show(ui, Id::Open, button(0.0))?
            .clicked
        {
            self.picking = Some(files::open_many(&[], None)?);
        }
        let Some(image) = &self.image else {
            return Ok(());
        };
        if image.is_animated() {
            let paused = image.is_paused();
            let label = if paused { "Play" } else { "Pause" };
            if Button::new(label).show(ui, Id::Pause, button(1.0))?.clicked {
                if paused { image.play() } else { image.pause() }
            }
            if Button::new("Restart")
                .show(ui, Id::Restart, button(2.0))?
                .clicked
            {
                image.restart();
            }
        }
        let top = 32.0 + tall;
        let view = Rect::new(16.0, top, area.width - 32.0, area.height - top - 16.0);
        image.show(ui, Id::Image, view)?;
        Ok(())
    }
}

fn main() -> AureaResult<()> {
    let image = env::args_os().nth(1).map(AsyncImage::from_path);
    app::run(Viewer {
        image,
        picking: None,
    })
}
