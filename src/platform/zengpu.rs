//! Convert a [`NativeWindowHandle`] into ZenGPU's window/display handle pair.

#[cfg(target_os = "linux")]
use super::handles::LinuxWindowHandle;
use super::handles::NativeWindowHandle;
use crate::{AureaError, AureaResult};
#[cfg(target_os = "windows")]
use std::num::NonZeroIsize;
#[cfg(target_os = "linux")]
use std::num::NonZeroU32;
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "linux",
    target_os = "android"
))]
use std::ptr::NonNull;
use zengpu::hal::WindowHandles;
#[cfg(target_os = "android")]
use zengpu::hal::window_handle::{AndroidNdkWindowHandle, DisplayHandle, WindowHandle};
#[cfg(target_os = "macos")]
use zengpu::hal::window_handle::{AppKitWindowHandle, DisplayHandle, WindowHandle};
#[cfg(target_os = "ios")]
use zengpu::hal::window_handle::{DisplayHandle, UiKitWindowHandle, WindowHandle};
#[cfg(target_os = "linux")]
use zengpu::hal::window_handle::{
    DisplayHandle, WaylandDisplayHandle, WaylandWindowHandle, WindowHandle, XcbDisplayHandle,
    XcbWindowHandle,
};
#[cfg(target_os = "windows")]
use zengpu::hal::window_handle::{DisplayHandle, Win32WindowHandle, WindowHandle};

/// Build the `zengpu` window/display handle pair for a native window or canvas handle already
/// taken from a window or canvas.
pub fn window_handles(native: &NativeWindowHandle) -> AureaResult<WindowHandles> {
    #[cfg(target_os = "macos")]
    {
        let NativeWindowHandle::MacOS { ns_view } = native;
        let view = NonNull::new(*ns_view).ok_or(AureaError::ElementOperationFailed)?;
        Ok(WindowHandles::from_raw(
            WindowHandle::AppKit(AppKitWindowHandle::new(view)),
            DisplayHandle::AppKit,
        ))
    }
    #[cfg(target_os = "ios")]
    {
        let NativeWindowHandle::IOS { ui_view } = native;
        let view = NonNull::new(*ui_view).ok_or(AureaError::ElementOperationFailed)?;
        Ok(WindowHandles::from_raw(
            WindowHandle::UiKit(UiKitWindowHandle::new(view)),
            DisplayHandle::UiKit,
        ))
    }
    #[cfg(target_os = "windows")]
    {
        let NativeWindowHandle::Windows { hwnd } = native;
        let hwnd = NonZeroIsize::new(*hwnd as isize).ok_or(AureaError::ElementOperationFailed)?;
        Ok(WindowHandles::from_raw(
            WindowHandle::Win32(Win32WindowHandle::new(hwnd)),
            DisplayHandle::Windows,
        ))
    }
    #[cfg(target_os = "linux")]
    {
        let NativeWindowHandle::Linux(handle) = native;
        match handle {
            LinuxWindowHandle::Xcb { window, connection } => {
                let window = NonZeroU32::new(*window).ok_or(AureaError::ElementOperationFailed)?;
                let connection =
                    NonNull::new(*connection).ok_or(AureaError::ElementOperationFailed)?;
                Ok(WindowHandles::from_raw(
                    WindowHandle::Xcb(XcbWindowHandle::new(window)),
                    DisplayHandle::Xcb(XcbDisplayHandle {
                        connection: Some(connection),
                    }),
                ))
            }
            LinuxWindowHandle::Wayland { surface, display } => {
                let surface = NonNull::new(*surface).ok_or(AureaError::ElementOperationFailed)?;
                let display = NonNull::new(*display).ok_or(AureaError::ElementOperationFailed)?;
                Ok(WindowHandles::from_raw(
                    WindowHandle::Wayland(WaylandWindowHandle::new(surface)),
                    DisplayHandle::Wayland(WaylandDisplayHandle { display }),
                ))
            }
        }
    }
    #[cfg(target_os = "android")]
    {
        let NativeWindowHandle::Android { native_window } = native;
        let window = NonNull::new(*native_window).ok_or(AureaError::ElementOperationFailed)?;
        Ok(WindowHandles::from_raw(
            WindowHandle::AndroidNdk(AndroidNdkWindowHandle::new(window)),
            DisplayHandle::Android,
        ))
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "windows",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        let _ = native;
        Err(AureaError::ElementOperationFailed)
    }
}
