//! Cursor visibility, shape, custom image and grab.

use super::{CursorGrabMode, CursorIcon, Window, native};
use crate::ffi::*;
use crate::input::raw;
use crate::platform::ui_thread;
use crate::render::Image;
use crate::{AureaError, AureaResult, Point};

impl Window {
    /// Shows or hides the cursor over this window.
    pub fn set_cursor_visible(&self, visible: bool) -> AureaResult<()> {
        ui_thread::check("Window::set_cursor_visible");
        let result =
            unsafe { ng_platform_window_set_cursor_visible(self.handle, i32::from(visible)) };
        native::plain_status(result)
    }

    /// Sets the cursor shown over this window's content, until changed.
    pub fn set_cursor(&self, icon: CursorIcon) -> AureaResult<()> {
        ui_thread::check("Window::set_cursor");
        let result = unsafe { ng_platform_window_set_cursor_icon(self.handle, icon as i32) };
        native::plain_status(result)
    }

    /// Sets an RGBA8 cursor with a hotspot in image pixels. The hotspot must lie inside the image.
    ///
    /// # Errors
    ///
    /// [`AureaError::ElementOperationFailed`] for an empty image, a hotspot outside it, or pixel
    /// data that is not `width * height * 4` bytes.
    pub fn set_cursor_image(
        &self,
        image: &Image,
        hotspot: impl Into<Point<u32>>,
    ) -> AureaResult<()> {
        ui_thread::check("Window::set_cursor_image");
        let hotspot = hotspot.into();
        if image.width == 0
            || image.height == 0
            || hotspot.x >= image.width
            || hotspot.y >= image.height
            || (image.width as usize)
                .checked_mul(image.height as usize)
                .and_then(|n| n.checked_mul(4))
                != Some(image.data.len())
        {
            return Err(AureaError::ElementOperationFailed);
        }
        let result = unsafe {
            ng_platform_window_set_cursor_rgba(
                self.handle,
                image.data.as_ptr(),
                image.width,
                image.height,
                hotspot.x,
                hotspot.y,
            )
        };
        native::plain_status(result)
    }

    /// Confines or locks the cursor to this window, or lets it go. `Locked` needs the `raw-mouse`
    /// feature; without it this returns [`AureaError::Unsupported`] and changes nothing.
    pub fn set_cursor_grab(&self, mode: CursorGrabMode) -> AureaResult<()> {
        ui_thread::check("Window::set_cursor_grab");
        if mode == CursorGrabMode::Locked && !raw::built() {
            return Err(AureaError::unsupported(
                "cursor lock without the raw-mouse feature",
            ));
        }
        let result = unsafe { ng_platform_window_set_cursor_grab(self.handle, mode as i32) };
        native::plain_status(result)
    }
}

// libtest is off the main thread, which Apple needs
#[cfg(all(test, not(target_vendor = "apple")))]
mod tests {
    use super::*;
    use crate::render::Image;

    #[test]
    #[ignore = "creates a native window; run on the platform UI thread"]
    fn custom_cursors_replace_release_and_validate_pixels() -> AureaResult<()> {
        let window = Window::new("cursor lifecycle", (80, 80))?;
        let image = Image::new((16, 16), [255, 0, 0, 128].repeat(256));
        assert!(window.set_cursor_image(&image, (16, 0)).is_err());
        assert!(
            window
                .set_cursor_image(&Image::new((16, 16), vec![0; 4]), (0, 0))
                .is_err()
        );
        #[cfg(windows)]
        let before = handles();
        for _ in 0..300 {
            window.set_cursor_image(&image, (8, 8))?;
            window.set_cursor_image(&image, (0, 0))?;
            window.set_cursor(CursorIcon::ResizeNwSe)?;
            window.set_cursor(CursorIcon::ResizeNeSw)?;
        }
        #[cfg(windows)]
        assert!(handles() <= before + 2, "native cursor objects leaked");
        window.set_cursor_image(&image, (8, 8))?;
        drop(window);
        #[cfg(windows)]
        assert!(
            handles() <= before + 2,
            "window destruction leaked its cursor"
        );
        Ok(())
    }

    #[cfg(windows)]
    fn handles() -> u32 {
        use std::ffi::c_void;
        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetGuiResources(process: *mut c_void, flags: u32) -> u32;
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut c_void;
        }
        unsafe { GetGuiResources(GetCurrentProcess(), 1) }
    }
}
