//! A window with a menu bar, labels and buttons. Run with `cargo run --example window`.

use aurea::MenuBar;
use aurea::WindowProxy;
use aurea::elements::{Axis, Button, Container, Label, Stack};
use aurea::logger;
use aurea::{AureaResult, Window};
use log::LevelFilter;

fn main() -> AureaResult<()> {
    logger::init(LevelFilter::Debug).unwrap_or_else(|e| {
        eprintln!("Failed to initialize logger: {}", e);
    });

    let mut window = Window::new("Aurea Example", (800, 600))?;
    setup_menu_bar(&mut window)?;
    setup_ui(&mut window)?;
    window.run()
}

fn setup_menu_bar(window: &mut Window) -> AureaResult<()> {
    // a menu callback has no window to borrow, so it goes through a proxy
    let proxy = window.proxy();
    let menu_bar = window.create_menu_bar()?;

    setup_file_menu(menu_bar, proxy)?;
    setup_edit_menu(menu_bar)?;
    setup_help_menu(menu_bar)?;

    Ok(())
}

fn setup_file_menu(menu_bar: &mut MenuBar, window: WindowProxy) -> AureaResult<()> {
    let mut file_menu = menu_bar.add_submenu("File")?;
    file_menu.add_item("New", || println!("File -> New clicked"))?;
    file_menu.add_item("Open...", || println!("File -> Open clicked"))?;
    file_menu.add_item("Save", || println!("File -> Save clicked"))?;
    file_menu.add_item("Exit", move || {
        println!("File -> Exit clicked");
        // closing the window ends `run`; fails only once it is gone already
        let _ = window.dispatch(Window::request_close);
    })?;
    Ok(())
}

fn setup_edit_menu(menu_bar: &mut MenuBar) -> AureaResult<()> {
    let mut edit_menu = menu_bar.add_submenu("Edit")?;
    edit_menu.add_item("Cut", || println!("Edit -> Cut clicked"))?;
    edit_menu.add_item("Copy", || println!("Edit -> Copy clicked"))?;
    edit_menu.add_item("Paste", || println!("Edit -> Paste clicked"))?;
    Ok(())
}

fn setup_help_menu(menu_bar: &mut MenuBar) -> AureaResult<()> {
    let mut help_menu = menu_bar.add_submenu("Help")?;
    help_menu.add_item("About", || println!("Help -> About clicked"))?;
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
