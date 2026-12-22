//! A list of rows built from elements, with labels and controls in each row. Rows keep their ids.
//! Run with `cargo run --example row_list`.

use aurea::elements::{
    Axis, Button, Checkbox, Container, Label, RowList, Shared, Stack, TextStyle,
};
use aurea::{AureaResult, Window};

const ADAPTERS: [(u64, &str, &str); 4] = [
    (1, "FT4232H", "UART, I2C, SPI · 4 channels"),
    (2, "MCP2221A", "UART, I2C"),
    (3, "CP2112", "I2C"),
    (4, "CH347", "UART, I2C, SPI"),
];

fn adapter(name: &str, buses: &str) -> AureaResult<Stack> {
    let text = Stack::new(Axis::Column)?
        .child(Label::new(name)?.style(TextStyle::Strong)?)?
        .child(Label::new(buses)?.style(TextStyle::Small)?)?;
    Stack::new(Axis::Row)?
        .child_weighted(text, 1.0)?
        .child(Checkbox::new("Enabled")?.checked(true)?)?
        .child(Button::new("Configure…")?)
}

fn main() -> AureaResult<()> {
    let mut window = Window::new("Aurea row list", (620, 380))?;
    window.show();
    let status = Shared::new(Label::new("Select an adapter.")?);
    let list = Shared::new(RowList::new()?);
    for (id, name, buses) in ADAPTERS {
        list.borrow_mut().add_row(id, adapter(name, buses)?)?;
    }
    let name = |id: u64| ADAPTERS.iter().find(|a| a.0 == id).map_or("?", |a| a.1);
    let shown = status.clone();
    list.borrow().set_on_select(move |row| {
        let text = row.map_or("Nothing selected.".to_owned(), |id| {
            format!("{} selected.", name(id))
        });
        let _ = shown.borrow_mut().set_text(&text);
    })?;
    let opened = status.clone();
    list.borrow().set_on_activate(move |id| {
        let _ = opened
            .borrow_mut()
            .set_text(&format!("Opening {}…", name(id)));
    })?;
    list.borrow_mut().set_selected(Some(2))?;

    let root = Stack::new(Axis::Column)?
        .child(Label::new("Bus adapters")?.style(TextStyle::Heading)?)?
        .child_weighted(list, 1.0)?
        .child(status)?;
    window.set_content(root)?;
    window.run()
}
