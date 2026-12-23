//! A window that hides to the notification area on close. Quit from the tray menu.
//! Run with `cargo run --example tray`.

use aurea::elements::{Axis, Container, Label, Stack};
use aurea::menu::{self, MenuEntry};
use aurea::render::Image;
use aurea::tray::TrayIcon;
use aurea::{AureaResult, Window};
use std::time::{Duration, Instant};

const OPEN: u32 = 1;
const QUIT: u32 = 2;

fn mark() -> Vec<u8> {
    let mut rgba = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32 {
        for x in 0..32 {
            let (dx, dy) = (x as f32 - 15.5, y as f32 - 15.5);
            let inside = (dx * dx + dy * dy).sqrt() <= 14.0;
            rgba.extend_from_slice(if inside {
                &[110, 178, 255, 255]
            } else {
                &[0, 0, 0, 0]
            });
        }
    }
    rgba
}

fn main() -> AureaResult<()> {
    let mut window = Window::new("Tray", (420, 200))?;
    let mut content = Stack::new(Axis::Column)?;
    content.add(Label::new(
        "Close this window: it waits in the notification area.",
    )?)?;
    window.set_content(content)?;
    window.set_hide_on_close(true)?;
    window.show();

    let mut tray = TrayIcon::with_command("Aurea tray example", OPEN)?;
    tray.set_icon(&Image::new((32, 32), mark()))?;
    tray.add(MenuEntry::new("Open", OPEN))?;
    tray.add_separator()?;
    tray.add(MenuEntry::new("Quit", QUIT))?;

    let started = Instant::now();
    loop {
        window.wait_events(Some(Duration::from_secs(1)));
        tray.set_tooltip(&format!("Running for {} s", started.elapsed().as_secs()))?;
        while let Some(command) = menu::picked() {
            match command {
                OPEN => window.show(),
                QUIT => return Ok(()),
                _ => {}
            }
        }
    }
}
