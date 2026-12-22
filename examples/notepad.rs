//! A native text editor with File and Edit menus. The menu items only print.
//! Run with `cargo run --example notepad`.

use aurea::menu::{self, MenuEntry};
use aurea::prelude::native::*;

const FILE: [&str; 3] = ["New", "Open...", "Save"];
const EDIT: [&str; 3] = ["Cut", "Copy", "Paste"];

fn main() -> AureaResult<()> {
    let mut window = Window::new("Notepad", (800, 600))?;

    // a command is the item's place in the two lists
    let menu_bar = window.create_menu_bar()?;
    let mut file = menu_bar.add_submenu("File")?;
    for (title, command) in FILE.iter().zip(0..) {
        file.add(MenuEntry::new(title, command))?;
    }
    let mut edit = menu_bar.add_submenu("Edit")?;
    for (title, command) in EDIT.iter().zip(3..) {
        edit.add(MenuEntry::new(title, command))?;
    }

    let editor = TextEditor::new()?.initial_content("Welcome to Notepad!")?;

    window.set_content(editor)?;
    window.show();

    loop {
        for event in window.wait_events(None) {
            if matches!(event, WindowEvent::CloseRequested | WindowEvent::Closed) {
                return Ok(());
            }
        }
        while let Some(command) = menu::picked() {
            if let Some(title) = FILE.iter().chain(&EDIT).nth(command as usize) {
                println!("{title}");
            }
        }
    }
}
