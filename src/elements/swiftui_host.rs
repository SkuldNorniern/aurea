//! Host element for a SwiftUI view hierarchy. Works only on macOS with the Swift host library.

use super::native::NativeElement;
use super::traits::Element;
#[cfg(target_os = "macos")]
use crate::ffi::*;
use crate::render::Size;
#[cfg(target_os = "macos")]
use crate::window::require_ui;
use aurea_foundation::opaque_debug;
use std::error::Error;
use std::fmt::{Display, Formatter, Result as FmtResult};
#[cfg(target_os = "macos")]
use std::os::raw::c_int;

/// No SwiftUI host: not macOS, the Swift library is not linked, or the call was refused.
#[derive(Debug, Clone)]
pub struct SwiftUIHostNotAvailable;

impl Display for SwiftUIHostNotAvailable {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        write!(
            f,
            "SwiftUI host element is only available on macOS with the Swift host library linked"
        )
    }
}

impl Error for SwiftUIHostNotAvailable {}

/// A SwiftUI view hierarchy inside an Aurea window. macOS only.
///
/// ```rust,no_run
/// use aurea::elements::SwiftUIHost;
///
/// match SwiftUIHost::new((320, 200)) {
///     Ok(host) => drop(host), // hand it to a container or a window
///     Err(e) => println!("{e}"),
/// }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct SwiftUIHost {
    handle: NativeElement,
}

impl SwiftUIHost {
    /// A host of `size` logical pixels. Errors on a zero size, off the main thread, or when no
    /// host can be made.
    pub fn new(size: impl Into<Size<u32>>) -> Result<Self, SwiftUIHostNotAvailable> {
        let size = size.into();
        #[cfg(target_os = "macos")]
        {
            let w = size.width as c_int;
            let h = size.height as c_int;
            if w <= 0 || h <= 0 || require_ui().is_err() {
                return Err(SwiftUIHostNotAvailable);
            }
            let handle = unsafe { ng_platform_create_swiftui_host(w, h) };
            if handle.is_null() {
                return Err(SwiftUIHostNotAvailable);
            }
            Ok(Self {
                handle: NativeElement::new(handle),
            })
        }

        #[cfg(not(target_os = "macos"))]
        {
            let _ = size;
            Err(SwiftUIHostNotAvailable)
        }
    }
}

impl Element for SwiftUIHost {
    fn native(&self) -> &NativeElement {
        &self.handle
    }
}

opaque_debug! {
    [] SwiftUIHost, "SwiftUIHost" { handle }
}
