//! The element a window draws, and replacing it.

use super::{Content, Window, native};
use crate::AureaResult;
use crate::elements::Element;
use crate::ffi::*;
use crate::platform::ui_thread;
use log::error;
use std::os::raw::c_void;

impl Window {
    /// Sets the window's content, replacing whatever was there, which is then released.
    ///
    /// # Errors
    ///
    /// [`AureaError::ElementDestroyed`](crate::AureaError::ElementDestroyed) when the platform
    /// already tore the element down, and
    /// [`AureaError::ElementOperationFailed`](crate::AureaError::ElementOperationFailed) when it
    /// refuses it. The window keeps its old content then.
    pub fn set_content<E>(&mut self, element: E) -> AureaResult<()>
    where
        E: Element + 'static,
    {
        ui_thread::check("Window::set_content");
        let control = element.native();
        let content_handle = control.live()?;

        let result = unsafe { ng_platform_set_window_content(self.handle, content_handle) };
        native::plain_status(result)?;

        control.released_to_parent();
        let control = control.share();

        if let Some(previous) = self.content.replace((control, Box::new(element))) {
            retire_content(previous, content_handle);
        }
        Ok(())
    }
}

/// Frees the content that `set_content` replaced. The platform detaches it first. It is freed
/// only if the detach works or the platform has no detach; otherwise it is left alive, since the
/// native side still holds it.
fn retire_content(previous: Content, current: *mut c_void) {
    // the control outlives the detach and destroy below
    let (control, element) = previous;
    let stale = control.handle();
    drop(element);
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
