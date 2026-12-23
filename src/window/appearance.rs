//! The title, the icons and the menu bar.

use super::Window;
use crate::ffi::c_title;
use crate::ffi::*;
use crate::image::ClipboardImage;
use crate::menu::{self, MenuBar};
use crate::platform::ui_thread;
use crate::render::{Image, ImageSet};
use crate::{AureaError, AureaResult};
use aurea_foundation::Capability;

impl Window {
    /// Builds this window's menu bar and hands back a borrow of it, to add menus to. Errors where
    /// the platform has no window menu bar, or the `menu` feature is off. See [`crate::menu`].
    pub fn create_menu_bar(&mut self) -> AureaResult<&mut MenuBar> {
        let bar = menu::create_bar(self.handle, self.capabilities.has(Capability::MenuBar))?;
        Ok(self.menu_bar.insert(bar))
    }

    /// Hides or shows the menu bar [`create_menu_bar`](Self::create_menu_bar) made, without
    /// dropping it: its shortcuts keep working and its menus keep their items. The content grows
    /// or shrinks by the bar's height, and the window gets a resize.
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
    #[deprecated(since = "0.2.0", note = "use `is_menu_bar_visible`")]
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
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = Window::new("App", (800, 600))?;
    /// window.set_title("New Title")?;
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

    /// Sets the window icon from PNG bytes, as [`Self::set_icon`] does with the decoded image. The
    /// input and the decoded pixels are each limited to 64 MiB.
    ///
    /// # Errors
    ///
    /// The decode error when `png` is not a PNG, else as [`Self::set_icon`].
    pub fn set_icon_png(&self, png: &[u8]) -> AureaResult<()> {
        const MAX_BYTES: usize = 64 * 1024 * 1024;
        let icon = ClipboardImage::from_png(png, MAX_BYTES)?;
        self.set_icon_pixels(&icon.rgba, icon.width, icon.height)
    }

    /// Sets the window icon to `image`. Each side must be non-zero and at most `i32::MAX`.
    ///
    /// ```rust,no_run
    /// use aurea::render::Image;
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = aurea::Window::new("App", (800, 600))?;
    /// window.set_icon(&Image::new((32, 32), [0, 120, 255, 255].repeat(32 * 32)))?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`AureaError::ElementOperationFailed`] for an empty or oversized image, pixel data that is
    /// not `width * height * 4` bytes, or when the platform refuses the icon.
    pub fn set_icon(&self, image: &Image) -> AureaResult<()> {
        self.set_icon_pixels(&image.data, image.width, image.height)
    }

    /// Sets the window icon from tightly packed RGBA8 pixels.
    #[deprecated(since = "0.2.0", note = "use `set_icon` with an `Image`")]
    pub fn set_icon_rgba(&self, rgba: &[u8], width: u32, height: u32) -> AureaResult<()> {
        self.set_icon_pixels(rgba, width, height)
    }

    fn set_icon_pixels(&self, rgba: &[u8], width: u32, height: u32) -> AureaResult<()> {
        ui_thread::check("Window::set_icon");
        if !is_icon(rgba, width, height) {
            return Err(AureaError::ElementOperationFailed);
        }
        self.shared.set_icon(rgba, width, height)
    }

    /// Sets the window's icon from `set`: on Windows a size chosen for the title bar and one for
    /// Alt+Tab at the window's scale, each with its own pixels, picked again when the scale
    /// changes. Elsewhere the largest, which the system scales itself.
    ///
    /// # Errors
    ///
    /// [`AureaError::ElementOperationFailed`] for an empty set, or when one of its images is
    /// refused as in [`Self::set_icon`].
    pub fn set_icon_set(&self, set: &ImageSet) -> AureaResult<()> {
        ui_thread::check("Window::set_icon_set");
        let mut images = set.images().iter();
        if images.len() == 0 || !images.all(|i| is_icon(&i.data, i.width, i.height)) {
            return Err(AureaError::ElementOperationFailed);
        }
        #[cfg(windows)]
        {
            self.shared.apply_icon_set(set)?;
            *self.shared.icon_set.borrow_mut() = Some(set.clone());
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let largest = set
                .images()
                .last()
                .ok_or(AureaError::ElementOperationFailed)?;
            self.set_icon(largest)
        }
    }
}

/// Whether `rgba` holds all pixels of an icon the systems can take.
fn is_icon(rgba: &[u8], width: u32, height: u32) -> bool {
    const MAX: u32 = i32::MAX as u32;
    let len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4));
    (1..=MAX).contains(&width) && (1..=MAX).contains(&height) && len == Some(rgba.len())
}
