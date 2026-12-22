//! A window that hides to the notification area on close. Quit from the tray menu.
//! Run with `cargo run --example tray`.

// Clippy flags const thread_locals on Android too.
#![cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local))]

use aurea::elements::{Container, Label, Orientation, Stack};
use aurea::render::Image;
use aurea::{AureaResult, TrayIcon, Window, on_ui_thread};
use std::cell::RefCell;
use std::rc::Rc;
use std::thread;
use std::time::Duration;

thread_local! {
    static TRAY: RefCell<Option<TrayIcon>> = const { RefCell::new(None) };
}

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
    let mut content = Stack::new(Orientation::Vertical)?;
    content.add(Label::new(
        "Close this window: it waits in the notification area.",
    )?)?;
    window.set_content(content)?;
    window.set_hide_on_close(true)?;
    window.show();
    let window = Rc::new(window);

    let shown = window.clone();
    let mut tray = TrayIcon::new("Aurea tray example", move || shown.show())?;
    tray.set_icon(&Image::new(32, 32, mark()))?;
    let opened = window.clone();
    tray.add_item("Open", move || opened.show())?;
    tray.add_separator()?;
    let leaving = window.clone();
    tray.add_item("Quit", move || {
        let _ = leaving.set_hide_on_close(false);
        leaving.request_close();
    })?;
    TRAY.with(|held| *held.borrow_mut() = Some(tray));

    thread::spawn(|| {
        let mut seconds = 0u64;
        loop {
            thread::sleep(Duration::from_secs(1));
            seconds += 1;
            on_ui_thread(move || {
                TRAY.with(|held| {
                    if let Some(tray) = &*held.borrow() {
                        let _ = tray.set_tooltip(&format!("Running for {seconds} s"));
                    }
                });
            });
        }
    });

    let result = window.run();
    TRAY.with(|held| held.borrow_mut().take());
    result
}
