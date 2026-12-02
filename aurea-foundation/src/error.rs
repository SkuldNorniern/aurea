use crate::platform::Platform;
use aurea_raster::image::DownsampleError;
use core::error::Error;
use core::fmt::{Display, Formatter, Result as FmtResult};
use core::result::Result as StdResult;

/// Errors from native GUI and render operations. Print one with `Display` for a message.
///
/// ```
/// use aurea_foundation::AureaError;
///
/// let err = AureaError::unsupported("attach_menu");
/// assert!(err.is_unsupported());
/// assert!(err.to_string().starts_with("attach_menu is not implemented on"));
/// ```
#[derive(Debug, Clone)]
pub enum AureaError {
    /// Failed to create a new window.
    WindowCreationFailed,
    /// Failed to create a menu.
    MenuCreationFailed,
    /// Failed to add a menu item.
    MenuItemAddFailed,
    /// The provided title contains invalid characters.
    InvalidTitle,
    /// Text for a control or message holds a NUL byte.
    InvalidText,
    /// A native call failed with the platform's own code.
    PlatformError(i32),
    /// The event loop encountered an error.
    EventLoopError,
    /// An operation on a GUI element failed.
    ElementOperationFailed,
    /// The native element is gone: its window or parent tore it down.
    ElementDestroyed,
    /// A text range runs backwards, past the end, or splits a character.
    InvalidTextRange,
    /// A URL is malformed, or its scheme is not one Aurea opens.
    InvalidUrl,
    /// Rendering operation failed.
    RenderingFailed,
    /// Bytes or a file that hold no usable font.
    InvalidFont,
    /// FFI ABI version mismatch between Rust and native library.
    AbiVersionMismatch {
        /// The version Rust expects.
        expected: i32,
        /// The version the native library reports.
        got: i32,
    },
    /// The platform backend has no implementation for this operation.
    Unsupported {
        /// The operation that has no implementation.
        operation: &'static str,
        /// The platform that lacks the operation.
        platform: Platform,
    },
    /// The native UI has to be brought up on the process main thread, and the thread asking for it
    /// is not that one.
    NotMainThread,
    /// The GPU device is gone: reset by the driver, removed, or hung.
    DeviceLost,
}

/// Result type for GUI operations, with [`AureaError`] as the error.
///
/// ```
/// use aurea_foundation::{AureaError, AureaResult};
///
/// fn find_window(open: bool) -> AureaResult<u32> {
///     if open { Ok(1) } else { Err(AureaError::ElementDestroyed) }
/// }
///
/// assert_eq!(find_window(true).ok(), Some(1));
/// assert!(find_window(false).is_err());
/// ```
pub type AureaResult<T> = StdResult<T, AureaError>;

impl AureaError {
    /// Whether this says the platform lacks the operation, not that the operation failed.
    pub fn is_unsupported(&self) -> bool {
        matches!(self, Self::Unsupported { .. })
    }

    /// An [`AureaError::Unsupported`] for `operation`, on the platform this build runs on.
    pub fn unsupported(operation: &'static str) -> Self {
        Self::Unsupported {
            operation,
            platform: Platform::current(),
        }
    }
}

impl Display for AureaError {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        match self {
            AureaError::WindowCreationFailed => write!(f, "Failed to create a new window"),
            AureaError::MenuCreationFailed => write!(f, "Failed to create a menu"),
            AureaError::MenuItemAddFailed => write!(f, "Failed to add a menu item"),
            AureaError::InvalidTitle => write!(f, "The provided title contains invalid characters"),
            AureaError::InvalidText => write!(f, "The text contains a NUL byte"),
            AureaError::InvalidUrl => {
                write!(f, "The URL is malformed or its scheme is not allowed")
            }
            AureaError::PlatformError(code) => {
                let hint = if *code == 1 {
                    #[cfg(target_os = "linux")]
                    {
                        " Linux: install libgtk-3-dev (apt) or gtk3-devel (dnf)."
                    }
                    #[cfg(target_os = "macos")]
                    {
                        " macOS: ensure Xcode command line tools are installed."
                    }
                    #[cfg(target_os = "windows")]
                    {
                        " Windows: ensure MSVC build tools are installed."
                    }
                    #[cfg(not(any(
                        target_os = "linux",
                        target_os = "macos",
                        target_os = "windows"
                    )))]
                    {
                        " Check platform dependencies."
                    }
                } else {
                    " Check platform dependencies."
                };
                write!(f, "Platform error (code {}){}.", code, hint)
            }
            AureaError::EventLoopError => write!(f, "The event loop encountered an error"),
            AureaError::NotMainThread => write!(
                f,
                "The native UI must be created on the process main thread on this platform."
            ),
            AureaError::ElementOperationFailed => write!(f, "An operation on a GUI element failed"),
            AureaError::ElementDestroyed => write!(f, "The native element was destroyed"),
            AureaError::InvalidTextRange => {
                write!(f, "The text range is not on character boundaries")
            }
            AureaError::RenderingFailed => write!(f, "Rendering operation failed"),
            AureaError::InvalidFont => write!(f, "Not a usable font"),
            AureaError::DeviceLost => write!(f, "The GPU device was lost"),
            AureaError::Unsupported {
                operation,
                platform,
            } => write!(f, "{operation} is not implemented on {platform:?}"),
            AureaError::AbiVersionMismatch { expected, got } => {
                write!(
                    f,
                    "FFI ABI version mismatch: expected {}, got {}",
                    expected, got
                )
            }
        }
    }
}

impl Error for AureaError {}

impl From<DownsampleError> for AureaError {
    fn from(_: DownsampleError) -> Self {
        Self::RenderingFailed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::MobilePlatform;
    use alloc::string::ToString;

    #[test]
    fn abi_version_mismatch_display() {
        let e = AureaError::AbiVersionMismatch {
            expected: 1,
            got: 0,
        };
        let s = e.to_string();
        assert!(s.contains("mismatch"));
        assert!(s.contains("expected 1"));
        assert!(s.contains("got 0"));
    }

    #[test]
    fn platform_error_includes_actionable_hint_for_init_failure() {
        let e = AureaError::PlatformError(1);
        let s = e.to_string();
        assert!(s.contains("Platform error"));
        assert!(s.contains("code 1"));
        assert!(
            s.contains("Linux")
                || s.contains("macOS")
                || s.contains("Windows")
                || s.contains("platform dependencies"),
            "display must include platform-specific or fallback hint"
        );
    }
    #[test]
    fn unsupported_names_the_operation_and_the_platform() {
        let err = AureaError::Unsupported {
            operation: "attach_menu",
            platform: Platform::Mobile(MobilePlatform::Android),
        };
        let text = err.to_string();

        assert!(text.contains("attach_menu"), "got {text}");
        assert!(text.contains("Android"), "got {text}");
    }

    #[test]
    fn unsupported_is_its_own_error() {
        let unsupported = AureaError::Unsupported {
            operation: "x",
            platform: Platform::Mobile(MobilePlatform::IOS),
        };
        assert!(!matches!(unsupported, AureaError::ElementOperationFailed));
    }
}
