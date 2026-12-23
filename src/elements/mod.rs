//! Native widgets and layout: the system's own controls.
//!
//! Every widget has `new` with only what it cannot exist without. The rest are builders that take
//! `self` and return [`AureaResult`](crate::AureaResult), so `?` chains them. A builder whose name
//! a getter already has starts with `initial_`. Live changes are `set_*`.
//!
//! In 0.1 `on_change`, `on_select` and `on_activate` set the handler of a live widget. They are
//! builders now and take the widget, so a live one needs `set_on_change` and the like:
//!
//! ```no_run
//! # fn f() -> aurea::AureaResult<()> {
//! use aurea::elements::ComboBox;
//!
//! let mut sizes = ComboBox::new()?.on_change(|i| println!("picked {i}"))?;
//! sizes.set_on_change(|i| println!("now {i}"))?;
//! # Ok(())
//! # }
//! ```
//!
//! A call here errors with [`ElementDestroyed`](crate::AureaError::ElementDestroyed) once the
//! platform tore the control down, or
//! [`ElementOperationFailed`](crate::AureaError::ElementOperationFailed) when it refuses.
//!
//! ```no_run
//! # fn main() -> aurea::AureaResult<()> {
//! use aurea::Window;
//! use aurea::elements::{Axis, Button, ComboBox, Container, Stack};
//!
//! let sizes = ComboBox::new()?.items(["Small", "Large"])?.initial_selected(1)?;
//! let column = Stack::new(Axis::Column)?
//!     .spacing(8)?
//!     .child(sizes)?
//!     .child(Button::new("Save")?.on_click(|| println!("saved"))?)?;
//! let mut window = Window::new("Form", (320, 200))?;
//! window.set_content(column)?;
//! # Ok(())
//! # }
//! ```

// Layout and the base traits stay in every build: a window's content and a canvas are elements.
// The native controls live in `widgets` and need that feature.
pub(crate) mod aliases;
mod container;
mod divider;
mod native;
mod shared;
mod traits;

#[cfg(feature = "widgets")]
mod widgets;

#[cfg(feature = "embed")]
mod swiftui_host;

pub use crate::native_font::set_native_font;
#[allow(deprecated)]
pub use aliases::{DividerOrientation, Orientation, SplitOrientation};
pub use aurea_foundation::Axis;
pub use container::Stack;
pub use divider::Divider;
pub use native::NativeElement;
pub use shared::Shared;
pub use traits::{Container, Element};

#[cfg(feature = "widgets")]
pub use widgets::*;

#[cfg(feature = "embed")]
pub use swiftui_host::{SwiftUIHost, SwiftUIHostNotAvailable};
