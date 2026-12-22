//! Native input widgets: placeholders, a search field, a spin box, radio buttons and a tooltip.
//! Run with `cargo run --example native_inputs`.

use aurea::elements::{Axis, Container, Element, RadioGroup, SpinBox, Stack, TextField};
use aurea::{AureaResult, Window};

fn main() -> AureaResult<()> {
    let mut window = Window::new("Native inputs", (420, 340))?;

    let name = TextField::new()?.placeholder("Your name")?;
    let search = TextField::search()?.placeholder("Search layers")?;
    let size = SpinBox::new(0.0, 100.0, 2.5)?
        .initial_value(42.5)?
        .on_change(|value| println!("size {value}"))?;
    size.set_tooltip("Brush size")?;
    let quality = RadioGroup::new(["Low", "Medium", "High"])?
        .initial_selected(1)?
        .on_change(|picked| println!("quality {picked}"))?;

    let stack = Stack::new(Axis::Column)?
        .padding(12)?
        .spacing(8)?
        .child(name)?
        .child(search)?
        .child(size)?
        .child(quality)?;

    window.set_content(stack)?;
    window.run()
}
