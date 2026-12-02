//! Which platform this build targets, with its name and kind.

use core::fmt::{Display, Formatter, Result as FmtResult};

/// The platform this build targets: a desktop OS, a mobile OS, or `Other`.
///
/// ```
/// use aurea_foundation::{DesktopPlatform, Platform};
///
/// let linux = Platform::Desktop(DesktopPlatform::Linux);
/// assert_eq!(linux.name(), "Linux");
/// assert_eq!(linux.family(), "Desktop");
/// assert_eq!(linux.to_string(), "Linux (Desktop)");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    /// A desktop platform.
    Desktop(DesktopPlatform),
    /// A mobile platform.
    Mobile(MobilePlatform),
    /// Any other target, such as bare metal, where Aurea draws but has no native platform.
    Other,
}

/// A desktop operating system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
///
/// ```
/// use aurea_foundation::{DesktopPlatform, Platform};
///
/// let windows = Platform::Desktop(DesktopPlatform::Windows);
/// assert_eq!(windows.as_desktop(), Some(DesktopPlatform::Windows));
/// assert_eq!(windows.as_mobile(), None);
/// assert_eq!(DesktopPlatform::MacOS.name(), "macOS");
/// ```
pub enum DesktopPlatform {
    /// macOS.
    MacOS,
    /// Windows.
    Windows,
    /// Linux.
    Linux,
}

/// A mobile operating system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
///
/// ```
/// use aurea_foundation::{MobilePlatform, Platform};
///
/// let phone = Platform::Mobile(MobilePlatform::Android);
/// assert!(phone.is_mobile());
/// assert_eq!(phone.as_mobile(), Some(MobilePlatform::Android));
/// assert_eq!(MobilePlatform::IOS.name(), "iOS");
/// ```
pub enum MobilePlatform {
    /// iOS.
    IOS,
    /// Android.
    Android,
}

impl Platform {
    /// The platform this build targets. Fixed at compile time.
    pub fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Platform::Desktop(DesktopPlatform::MacOS)
        }

        #[cfg(target_os = "windows")]
        {
            Platform::Desktop(DesktopPlatform::Windows)
        }

        #[cfg(target_os = "linux")]
        {
            Platform::Desktop(DesktopPlatform::Linux)
        }

        #[cfg(target_os = "ios")]
        {
            Platform::Mobile(MobilePlatform::IOS)
        }

        #[cfg(target_os = "android")]
        {
            Platform::Mobile(MobilePlatform::Android)
        }

        #[cfg(not(any(
            target_os = "macos",
            target_os = "windows",
            target_os = "linux",
            target_os = "ios",
            target_os = "android"
        )))]
        {
            Platform::Other
        }
    }

    /// Whether this is a desktop platform.
    pub fn is_desktop(&self) -> bool {
        matches!(self, Platform::Desktop(_))
    }

    /// Whether this is a mobile platform.
    pub fn is_mobile(&self) -> bool {
        matches!(self, Platform::Mobile(_))
    }

    /// The desktop platform, if this is one.
    pub fn as_desktop(&self) -> Option<DesktopPlatform> {
        match self {
            Platform::Desktop(platform) => Some(*platform),
            Platform::Mobile(_) | Platform::Other => None,
        }
    }

    /// The mobile platform, if this is one.
    pub fn as_mobile(&self) -> Option<MobilePlatform> {
        match self {
            Platform::Mobile(platform) => Some(*platform),
            Platform::Desktop(_) | Platform::Other => None,
        }
    }

    /// Display name, such as `macOS`. `other` for `Other`.
    pub fn name(&self) -> &'static str {
        match self {
            Platform::Desktop(DesktopPlatform::MacOS) => "macOS",
            Platform::Desktop(DesktopPlatform::Windows) => "Windows",
            Platform::Desktop(DesktopPlatform::Linux) => "Linux",
            Platform::Mobile(MobilePlatform::IOS) => "iOS",
            Platform::Mobile(MobilePlatform::Android) => "Android",
            Platform::Other => "other",
        }
    }

    /// `Desktop`, `Mobile` or `Other`: the kind of platform, not the OS.
    pub fn family(&self) -> &'static str {
        match self {
            Platform::Desktop(_) => "Desktop",
            Platform::Mobile(_) => "Mobile",
            Platform::Other => "Other",
        }
    }
}

impl DesktopPlatform {
    /// Display name.
    pub fn name(&self) -> &'static str {
        match self {
            DesktopPlatform::MacOS => "macOS",
            DesktopPlatform::Windows => "Windows",
            DesktopPlatform::Linux => "Linux",
        }
    }
}

impl MobilePlatform {
    /// Display name.
    pub fn name(&self) -> &'static str {
        match self {
            MobilePlatform::IOS => "iOS",
            MobilePlatform::Android => "Android",
        }
    }
}

impl Display for Platform {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        write!(f, "{} ({})", self.name(), self.family())
    }
}

impl Display for DesktopPlatform {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        write!(f, "{}", self.name())
    }
}

impl Display for MobilePlatform {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        write!(f, "{}", self.name())
    }
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;

    #[test]
    fn test_platform_detection() {
        let platform = Platform::current();
        assert!(platform.is_desktop() || platform.is_mobile());
    }

    #[test]
    fn test_platform_display() {
        let platform = Platform::current();
        let display = format!("{}", platform);
        assert!(!display.is_empty());
    }
}
