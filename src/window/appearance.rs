//! The title, the icons and the menu bar.

use super::{Window, native};
use crate::ffi::c_title;
use crate::ffi::*;
use crate::image::ClipboardImage;
use crate::menu::{self, MenuBar};
use crate::platform::ui_thread;
use crate::render::ImageSet;
use crate::{AureaError, AureaResult};
use aurea_foundation::Capability;
#[cfg(windows)]
use std::os::raw::{c_int, c_void};
#[cfg(windows)]
use std::sync::PoisonError;

impl Window {
    /// Builds this window's menu bar and hands back a borrow of it, to add menus to. Errors where
    /// the platform has no window menu bar, or the `menu` feature is off. See [`crate::menu`].
    pub fn create_menu_bar(&mut self) -> AureaResult<&mut MenuBar> {
        let bar = menu::create_bar(self.handle, self.capabilities.has(Capability::MenuBar))?;
        Ok(self.menu_bar.insert(bar))
    }

    /// Hides or shows the menu bar [`create_menu_bar`](Self::create_menu_bar) made, without
    /// dropping it: its shortcuts keep working and its menus keep their items. The content grows
    /// or shrinks by the bar's height, and the window hears a resize.
    ///
    /// On Windows a hidden bar shows for a moment when Alt is pressed and released on its own, or
    /// Alt and a menu's letter are pressed, with the keyboard focus in it, and hides again when
    /// the menu closes. On Linux the bar widget is hidden. On macOS the bar belongs to the app and
    /// not the window, so this changes nothing and [`is_menu_bar_visible`](Self::is_menu_bar_visible)
    /// stays true; the same holds on iOS and Android.
    ///
    /// # Errors
    ///
    /// [`AureaError::ElementOperationFailed`] when the platform refuses, and an unsupported error
    /// without the `menu` feature.
    pub fn set_menu_bar_visible(&self, visible: bool) -> AureaResult<()> {
        ui_thread::check("Window::set_menu_bar_visible");
        menu::set_bar_visible(self.handle, visible)
    }

    /// False while [`set_menu_bar_visible`](Self::set_menu_bar_visible) has the bar hidden, also
    /// during a short Alt peek. Always true where the call changes nothing.
    pub fn is_menu_bar_visible(&self) -> bool {
        ui_thread::check("Window::is_menu_bar_visible");
        menu::bar_visible(self.handle)
    }

    /// See [`is_menu_bar_visible`](Self::is_menu_bar_visible).
    #[deprecated(note = "use `is_menu_bar_visible`")]
    pub fn menu_bar_visible(&self) -> bool {
        self.is_menu_bar_visible()
    }

    /// Sets the window title.
    ///
    /// # Errors
    ///
    /// [`AureaError::InvalidTitle`] when the title has a NUL byte.
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let window = Window::new("App", (800, 600))?;
    /// window.set_title("New Title");
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_title(&self, title: &str) -> AureaResult<()> {
        ui_thread::check("Window::set_title");
        let title_cstr = c_title(title)?;
        unsafe {
            ng_platform_window_set_title(self.handle, title_cstr.as_ptr());
        }
        Ok(())
    }

    /// Sets the window icon from PNG bytes. The image is decoded to RGBA and passed to
    /// [`Self::set_icon_rgba`]. The input and the decoded pixels are each limited to 64 MiB.
    ///
    /// # Errors
    ///
    /// The decode error when `png` is not a PNG, or [`AureaError::ElementOperationFailed`] from
    /// [`Self::set_icon_rgba`].
    pub fn set_icon_png(&self, png: &[u8]) -> AureaResult<()> {
        const MAX_BYTES: usize = 64 * 1024 * 1024;
        let icon = ClipboardImage::from_png(png, MAX_BYTES)?;
        self.set_icon_rgba(&icon.rgba, icon.width, icon.height)
    }

    /// Sets the window icon from tightly packed RGBA8 pixels, `width` by `height`, four bytes a
    /// pixel. Each side must be non-zero and at most `i32::MAX`.
    ///
    /// # Errors
    ///
    /// [`AureaError::ElementOperationFailed`] when the sizes do not fit `rgba`, or the platform
    /// refuses the icon.
    pub fn set_icon_rgba(&self, rgba: &[u8], width: u32, height: u32) -> AureaResult<()> {
        ui_thread::check("Window::set_icon_rgba");
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or(AureaError::ElementOperationFailed)?;
        if width == 0
            || height == 0
            || width > i32::MAX as u32
            || height > i32::MAX as u32
            || rgba.len() != expected
        {
            return Err(AureaError::ElementOperationFailed);
        }
        let result =
            unsafe { ng_platform_window_set_icon_rgba(self.handle, rgba.as_ptr(), width, height) };
        native::plain_status(result)
    }

    /// Sets the window's icon from `set`: on Windows a size chosen for the title bar and one for
    /// Alt+Tab at the window's scale, each with its own pixels, picked again when the scale
    /// changes. Elsewhere the largest, which the system scales itself.
    pub fn set_icon_set(&self, set: &ImageSet) -> AureaResult<()> {
        if set.images().is_empty() {
            return Err(AureaError::ElementOperationFailed);
        }
        #[cfg(windows)]
        {
            self.apply_icon_set(set)?;
            *self.icon_set.lock().unwrap_or_else(PoisonError::into_inner) = Some(set.clone());
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let largest = set
                .images()
                .last()
                .ok_or(AureaError::ElementOperationFailed)?;
            self.set_icon_rgba(&largest.data, largest.width, largest.height)
        }
    }

    /// Sets the icons from the set given to `set_icon_set`, for the window's new scale.
    #[cfg(windows)]
    pub(super) fn repick_icon_set(&self) {
        let set = self
            .icon_set
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(set) = set {
            let _ = self.apply_icon_set(&set);
        }
    }

    #[cfg(windows)]
    fn apply_icon_set(&self, set: &ImageSet) -> AureaResult<()> {
        let largest = set
            .images()
            .last()
            .ok_or(AureaError::ElementOperationFailed)?;
        {
            #[link(name = "user32")]
            unsafe extern "system" {
                fn GetSystemMetricsForDpi(metric: i32, dpi: u32) -> i32;
            }
            const SM_CXICON: i32 = 11;
            const SM_CXSMICON: i32 = 49;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let dpi = (self.scale_factor() * 96.0).round() as u32;
            let size = |metric| {
                let pixels = unsafe { GetSystemMetricsForDpi(metric, dpi) };
                u32::try_from(pixels).unwrap_or(16)
            };
            let big = set.nearest(size(SM_CXICON)).unwrap_or(largest);
            self.set_icon_rgba(&big.data, big.width, big.height)?;
            let small = set.nearest(size(SM_CXSMICON)).unwrap_or(largest);
            unsafe extern "C" {
                fn ng_windows_window_set_small_icon_rgba(
                    window: *mut c_void,
                    rgba: *const u8,
                    width: u32,
                    height: u32,
                ) -> c_int;
            }
            let result = unsafe {
                ng_windows_window_set_small_icon_rgba(
                    self.handle,
                    small.data.as_ptr(),
                    small.width,
                    small.height,
                )
            };
            if result == 0 {
                Ok(())
            } else {
                Err(AureaError::ElementOperationFailed)
            }
        }
    }
}
