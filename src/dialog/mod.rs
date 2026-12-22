//! The platform's dialogs: open, save and pick a folder, message boxes, and the colour chooser.
//! Each one blocks until the person answers. Needs the `dialog` feature. On iOS and Android they
//! return an unsupported error; use `files` there. [`ask`] does not block and works on every
//! platform, with the system alert on phones.
//!
//! ```rust,no_run
//! use aurea::dialog::{FileDialog, MessageButtons, MessageDialog};
//!
//! # fn main() -> aurea::AureaResult<()> {
//! let window = aurea::Window::new("Notes", (640, 480))?;
//! let picked = FileDialog::new()
//!     .title("Open note")
//!     .filter("Text", &["txt", "md"])
//!     .open(&window)?;
//! if let Some(path) = picked.first() {
//!     let answer = MessageDialog::new("Notes")
//!         .message(format!("Open {}?", path.display()))
//!         .buttons(MessageButtons::YesNo)
//!         .show(&window)?;
//!     println!("{answer:?}");
//! }
//! # Ok(())
//! # }
//! ```

use crate::ffi::NG_ERROR_UNSUPPORTED;

mod ask;
mod color;
mod file;
mod message;
#[cfg(not(feature = "dialog"))]
mod off;
#[cfg(feature = "dialog")]
mod on;
#[cfg(not(feature = "dialog"))]
use off::*;
#[cfg(feature = "dialog")]
use on::*;

pub use ask::ask;
pub use color::ColorDialog;
pub use file::FileDialog;
#[cfg(target_os = "ios")]
pub(crate) use file::path_list;
pub use message::{MessageButtons, MessageChoice, MessageDialog, MessageKind};

/// Whether the native dialogs are built in.
pub(crate) const fn built() -> bool {
    cfg!(feature = "dialog")
}
