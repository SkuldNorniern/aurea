use crate::platform::Platform;
use alloc::string::String;
use aurea_raster::image::DownsampleError;
use core::error::Error;
use core::fmt::{Display, Formatter, Result as FmtResult};
use core::result::Result as StdResult;
#[cfg(feature = "std")]
use std::path::Path;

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
#[non_exhaustive]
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
    /// A file or folder the call names is not there. Holds the path, lossy.
    FileNotFound(String),
    /// Another process holds the clipboard open. Try again shortly.
    ClipboardBusy,
    /// A read is bigger than the byte budget the caller gave.
    ReadLimitExceeded,
    /// The platform backend has no implementation for this operation. `operation` is the call's
    /// snake_case name, such as `"message_box"`; build it with [`AureaError::unsupported`].
    Unsupported {
        /// The operation that has no implementation.
        operation: &'static str,
        /// The platform that lacks the operation.
        platform: Platform,
    },
    /// Nothing here decodes this sound, video or file. Another device may. Holds what it is, such
    /// as `"AV1 video"`.
    CodecUnsupported(&'static str),
    /// The app was built without the Cargo feature it needs.
    MissingFeature {
        /// What needs it, such as `"AV1 video"`.
        what: &'static str,
        /// The feature of `aurea`.
        feature: &'static str,
    },
    /// The native UI has to be brought up on the process main thread, and the thread asking for it
    /// is not that one.
    NotMainThread,
    /// The named printer is not installed, or no printer is.
    PrinterNotFound(String),
    /// The system's print path failed at `stage`, with its own error `code`.
    PrintFailed {
        /// The step that failed: `"start_page"`, `"worker"`, or the name of the system call.
        stage: &'static str,
        /// The system's error code, 0 when it gave none.
        code: i32,
    },
    /// The GPU device is gone: reset by the driver, removed, or hung.
    DeviceLost,
    /// No GPU device opened, with the driver's or the GPU backend's reason: none there, or a driver
    /// without what the backend needs, such as Vulkan descriptor indexing.
    GpuUnavailable(String),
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
    /// Whether the platform, the device or the build lacks the operation, instead of the operation
    /// failing.
    pub fn is_unsupported(&self) -> bool {
        matches!(
            self,
            Self::Unsupported { .. } | Self::CodecUnsupported(_) | Self::MissingFeature { .. }
        )
    }

    /// An [`AureaError::FileNotFound`] for `path`.
    #[cfg(feature = "std")]
    pub fn file_not_found(path: impl AsRef<Path>) -> Self {
        Self::FileNotFound(path.as_ref().to_string_lossy().into_owned())
    }

    /// An [`AureaError::Unsupported`] for `operation`, on the platform this build runs on.
    /// `operation` is the call's snake_case name, such as `"message_box"`.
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
            AureaError::PrinterNotFound(name) if name.is_empty() => {
                write!(f, "No printer is installed")
            }
            AureaError::PrinterNotFound(name) => write!(f, "No printer called {name}"),
            AureaError::PrintFailed { stage, code } => {
                write!(f, "Printing failed at {stage} (code {code})")
            }
            AureaError::FileNotFound(path) => write!(f, "Nothing at {path}"),
            AureaError::ClipboardBusy => write!(f, "The clipboard is in use by another process"),
            AureaError::ReadLimitExceeded => write!(f, "The data is over the read limit"),
            AureaError::DeviceLost => write!(f, "The GPU device was lost"),
            AureaError::GpuUnavailable(reason) => write!(f, "No GPU device opened: {reason}"),
            AureaError::Unsupported {
                operation,
                platform,
            } => write!(f, "{operation} is not implemented on {platform}"),
            AureaError::CodecUnsupported(what) => {
                write!(f, "This device cannot decode this {what}")
            }
            AureaError::MissingFeature { what, feature } => {
                write!(f, "{what} needs the `{feature}` feature of aurea")
            }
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
