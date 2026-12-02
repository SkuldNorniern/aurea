//! The element a window draws, and replacing it.

use super::{Window, native};
use crate::elements::Element;
use crate::ffi::*;
use crate::platform::ui_thread;
use crate::{AureaError, AureaResult};
use log::error;
use std::os::raw::c_void;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
use std::ptr::null_mut;

impl Window {
    /// Sets the window's content, replacing whatever was there, which is then released.
    ///
    /// # Errors
    ///
    /// [`AureaError::ElementOperationFailed`] when the element has no native handle or the
    /// platform refuses it. The window keeps its old content then.
    pub fn set_content<E>(&mut self, element: E) -> AureaResult<()>
    where
        E: Element + 'static,
    {
        ui_thread::check("Window::set_content");
        let content_handle = element.handle();
        if content_handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        let result = unsafe { ng_platform_set_window_content(self.handle, content_handle) };
        native::plain_status(result)?;

        element.released_to_parent();

        if let Some(previous) = self.content.replace(Box::new(element)) {
            retire_content(previous, content_handle);
        }
        Ok(())
    }
}

/// Frees the content that `set_content` replaced. The platform detaches it first. It is freed
/// only if the detach works or the platform has no detach; otherwise it is left alive, since the
/// native side still holds it.
fn retire_content(previous: Box<dyn Element>, current: *mut c_void) {
    let stale = previous.handle();
    drop(previous);
    if stale.is_null() || stale == current {
        return;
    }
    let detached = unsafe { ng_platform_detach_element(stale) };
    if detached == NG_SUCCESS || detached == NG_ERROR_UNSUPPORTED {
        unsafe { ng_platform_destroy_element(stale) };
    } else {
        error!(
            "could not reclaim the previous window content (error {detached}); leaving it rather than freeing something this window no longer owns"
        );
    }
}

#[cfg(test)]
mod tests {

    #[cfg(test)]
    #[cfg(feature = "widgets")]
    mod widgets {
        use crate::{AureaResult, Window};

        #[test]
        #[ignore = "creates native elements; run with --ignored"]
        fn replacing_window_content_destroys_the_old_content() -> AureaResult<()> {
            use crate::elements::{Element, Label};

            let mut window = Window::new("replace", 300, 200)?;

            let first = Label::new("first")?;
            let first_handle = first.handle();
            window.set_content(first)?;

            let second = Label::new("second")?;
            let second_handle = second.handle();
            window.set_content(second)?;

            assert_ne!(first_handle, second_handle);
            window.set_title("replaced")?;
            Ok(())
        }
    }
}
