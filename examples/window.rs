//! A window with a menu bar, labels and buttons. Run with `cargo run --example window`.

use aurea::elements::{Axis, Button, Container, Label, Stack};
use aurea::logger;
use aurea::menu::{self, MenuEntry};
use aurea::{AureaResult, Window, WindowEvent};
use log::LevelFilter;

const NEW: u32 = 1;
const OPEN: u32 = 2;
const SAVE: u32 = 3;
const EXIT: u32 = 4;
const CUT: u32 = 5;
const COPY: u32 = 6;
const PASTE: u32 = 7;
const ABOUT: u32 = 8;

fn main() -> AureaResult<()> {
    logger::init(LevelFilter::Debug).unwrap_or_else(|e| {
        eprintln!("Failed to initialize logger: {}", e);
    });

    let mut window = Window::new("Aurea Example", (800, 600))?;
    setup_menu_bar(&mut window)?;
    setup_ui(&mut window)?;
    window.show();
    loop {
        for event in window.wait_events(None) {
            if matches!(event, WindowEvent::CloseRequested | WindowEvent::Closed) {
                return Ok(());
            }
        }
        while let Some(command) = menu::picked() {
            match command {
                NEW => println!("File -> New clicked"),
                OPEN => println!("File -> Open clicked"),
                SAVE => println!("File -> Save clicked"),
                EXIT => return Ok(()),
                CUT => println!("Edit -> Cut clicked"),
                COPY => println!("Edit -> Copy clicked"),
                PASTE => println!("Edit -> Paste clicked"),
                ABOUT => println!("Help -> About clicked"),
                _ => {}
            }
        }
    }
}

fn setup_menu_bar(window: &mut Window) -> AureaResult<()> {
    let menu_bar = window.create_menu_bar()?;

    let mut file = menu_bar.add_submenu("File")?;
    file.add(MenuEntry::new("New", NEW))?;
    file.add(MenuEntry::new("Open...", OPEN))?;
    file.add(MenuEntry::new("Save", SAVE))?;
    file.add(MenuEntry::new("Exit", EXIT))?;

    let mut edit = menu_bar.add_submenu("Edit")?;
    edit.add(MenuEntry::new("Cut", CUT))?;
    edit.add(MenuEntry::new("Copy", COPY))?;
    edit.add(MenuEntry::new("Paste", PASTE))?;

    let mut help = menu_bar.add_submenu("Help")?;
    help.add(MenuEntry::new("About", ABOUT))?;

    Ok(())
}

fn setup_ui(window: &mut Window) -> AureaResult<()> {
    let mut main_box = Stack::new(Axis::Column)?;

    main_box.add(Label::new("Welcome to Aurea!")?)?;
    main_box.add(create_button_row()?)?;
    main_box.add(Label::new(
        "This is a native GUI application built with Aurea.",
    )?)?;
    main_box.add(Label::new("Status: Ready")?)?;

    window.set_content(main_box)?;
    Ok(())
}

fn create_button_row() -> AureaResult<Stack> {
    let mut button_box = Stack::new(Axis::Row)?;
    button_box.add(Button::new("Button 1")?.on_click(|| {
        println!("Button 1 clicked!");
    })?)?;
    button_box.add(Button::new("Button 2")?.on_click(|| {
        println!("Button 2 clicked!");
    })?)?;
    button_box.add(Button::new("Button 3")?.on_click(|| {
        println!("Button 3 clicked!");
    })?)?;
    Ok(button_box)
}
