//! What the platform has, and how far Aurea supports each feature on it.

use crate::platform::{DesktopPlatform, MobilePlatform, Platform};
use alloc::vec::Vec;

/// How well Aurea supports something on a platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Support {
    /// The platform cannot do it at all.
    Unavailable,
    /// The platform can, and Aurea has no code for it yet.
    Unimplemented,
    /// Aurea does it, but the implementation is young enough to be worth saying so.
    Experimental,
    /// Aurea does it.
    Supported,
}

impl Support {
    /// Whether an application can use it.
    ///
    /// ```
    /// use aurea_foundation::Support;
    ///
    /// assert!(Support::Supported.is_usable());
    /// assert!(Support::Experimental.is_usable());
    /// assert!(!Support::Unimplemented.is_usable());
    /// ```
    pub fn is_usable(self) -> bool {
        matches!(self, Self::Supported | Self::Experimental)
    }
}

/// A feature that a platform may or may not have. Ask [`CapabilityChecker`] whether Aurea can use
/// it.
///
/// ```
/// use aurea_foundation::{Capability, DesktopPlatform, Platform, Support};
///
/// let linux = Platform::Desktop(DesktopPlatform::Linux);
/// assert!(!Capability::Metal.is_available_on(linux));
/// assert_eq!(Capability::SystemTray.support_on(linux), Support::Unimplemented);
/// assert_eq!(Capability::MenuBar.description(), "Menu Bar");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Capability {
    /// Multiple windows.
    MultipleWindows,
    /// Resizing a window.
    WindowResizing,
    /// Minimizing a window.
    WindowMinimization,
    /// Maximizing a window.
    WindowMaximization,
    /// Fullscreen display mode.
    FullscreenMode,
    /// A menu bar.
    MenuBar,
    /// Context menus.
    ContextMenus,
    /// Keyboard shortcuts.
    KeyboardShortcuts,
    /// File open and save dialogs.
    FileDialogs,
    /// Color picker dialog.
    ColorPicker,
    /// Font picker dialog.
    FontPicker,
    /// System notifications.
    SystemNotifications,
    /// Mouse input.
    MouseInput,
    /// Touch input.
    TouchInput,
    /// Keyboard input.
    KeyboardInput,
    /// Stylus or pen input.
    StylusInput,
    /// Hardware-accelerated rendering.
    HardwareAcceleration,
    /// OpenGL rendering.
    OpenGL,
    /// Metal rendering.
    Metal,
    /// Vulkan rendering.
    Vulkan,
    /// DirectX rendering.
    DirectX,
    /// System tray icon.
    SystemTray,
    /// Dock integration.
    DockIntegration,
    /// Taskbar integration.
    TaskbarIntegration,
    /// App indicators.
    AppIndicators,
    /// Drag and drop.
    DragAndDrop,
    /// Clipboard.
    Clipboard,
    /// Screen capture.
    ScreenCapture,
    /// Window transparency.
    WindowTransparency,
    /// Window shadows.
    WindowShadows,
}

impl Capability {
    /// Whether `platform` has this feature at all, whatever Aurea does with it.
    pub fn is_available_on(&self, platform: Platform) -> bool {
        match platform {
            Platform::Desktop(desktop) => self.is_available_on_desktop(desktop),
            Platform::Mobile(mobile) => self.is_available_on_mobile(mobile),
            Platform::Other => false,
        }
    }

    fn is_available_on_desktop(&self, desktop: DesktopPlatform) -> bool {
        match self {
            Capability::MultipleWindows => true,
            Capability::WindowResizing => true,
            Capability::WindowMinimization => true,
            Capability::WindowMaximization => true,
            Capability::FullscreenMode => true,
            Capability::MenuBar => true,
            Capability::ContextMenus => true,
            Capability::KeyboardShortcuts => true,
            Capability::FileDialogs => true,
            Capability::ColorPicker => true,
            Capability::FontPicker => true,
            Capability::SystemNotifications => true,
            Capability::MouseInput => true,
            Capability::TouchInput => false,
            Capability::KeyboardInput => true,
            Capability::StylusInput => {
                matches!(desktop, DesktopPlatform::Windows | DesktopPlatform::MacOS)
            }
            Capability::HardwareAcceleration => true,
            Capability::OpenGL => true,
            Capability::Metal => matches!(desktop, DesktopPlatform::MacOS),
            Capability::Vulkan => {
                matches!(desktop, DesktopPlatform::Linux | DesktopPlatform::Windows)
            }
            Capability::DirectX => matches!(desktop, DesktopPlatform::Windows),
            Capability::SystemTray => true,
            Capability::DockIntegration => matches!(desktop, DesktopPlatform::MacOS),
            Capability::TaskbarIntegration => matches!(desktop, DesktopPlatform::Windows),
            Capability::AppIndicators => matches!(desktop, DesktopPlatform::Linux),
            Capability::DragAndDrop => true,
            Capability::Clipboard => true,
            Capability::ScreenCapture => true,
            Capability::WindowTransparency => true,
            Capability::WindowShadows => true,
        }
    }

    fn is_available_on_mobile(&self, mobile: MobilePlatform) -> bool {
        match self {
            Capability::MultipleWindows => true,
            Capability::WindowResizing => true,
            Capability::WindowMinimization => false,
            Capability::WindowMaximization => false,
            Capability::FullscreenMode => true,
            Capability::MenuBar => matches!(mobile, MobilePlatform::IOS),
            Capability::ContextMenus => true,
            Capability::KeyboardShortcuts => true,
            Capability::FileDialogs => matches!(mobile, MobilePlatform::IOS),
            Capability::ColorPicker => true,
            Capability::FontPicker => false,
            Capability::SystemNotifications => true,
            Capability::MouseInput => true,
            Capability::TouchInput => true,
            Capability::KeyboardInput => true,
            Capability::StylusInput => true,
            Capability::HardwareAcceleration => true,
            Capability::OpenGL => matches!(mobile, MobilePlatform::Android),
            Capability::Metal => matches!(mobile, MobilePlatform::IOS),
            Capability::Vulkan => matches!(mobile, MobilePlatform::Android),
            Capability::DirectX => false,
            Capability::SystemTray => false,
            Capability::DockIntegration => false,
            Capability::TaskbarIntegration => false,
            Capability::AppIndicators => false,
            Capability::DragAndDrop => matches!(mobile, MobilePlatform::IOS),
            Capability::Clipboard => true,
            Capability::ScreenCapture => true,
            Capability::WindowTransparency => true,
            Capability::WindowShadows => true,
        }
    }

    /// How well Aurea supports this on `platform`. [`Support::Unavailable`] when the platform lacks
    /// it, [`Support::Unimplemented`] when the platform has it but Aurea does not.
    pub fn support_on(&self, platform: Platform) -> Support {
        if !self.is_available_on(platform) {
            return Support::Unavailable;
        }
        let desktop = match platform {
            Platform::Desktop(desktop) => desktop,
            Platform::Mobile(MobilePlatform::IOS) => return self.support_on_ios(),
            Platform::Mobile(_) | Platform::Other => return Support::Unimplemented,
        };
        match self {
            Self::MultipleWindows | Self::WindowResizing => Support::Supported,
            Self::MenuBar | Self::KeyboardShortcuts => Support::Supported,
            Self::MouseInput | Self::KeyboardInput => Support::Supported,
            Self::Clipboard => Support::Supported,
            Self::FileDialogs | Self::ColorPicker => Support::Supported,
            Self::DragAndDrop => Support::Experimental,
            Self::StylusInput => Support::Experimental,
            Self::SystemTray | Self::SystemNotifications => {
                if desktop == DesktopPlatform::Linux {
                    Support::Unimplemented
                } else {
                    Support::Supported
                }
            }
            Self::HardwareAcceleration
            | Self::Vulkan
            | Self::Metal
            | Self::DirectX
            | Self::OpenGL => Support::Experimental,
            _ => Support::Unimplemented,
        }
    }

    fn support_on_ios(&self) -> Support {
        match self {
            Self::TouchInput | Self::KeyboardInput | Self::Clipboard | Self::FileDialogs => {
                Support::Supported
            }
            Self::StylusInput
            | Self::MouseInput
            | Self::MenuBar
            | Self::KeyboardShortcuts
            | Self::ColorPicker
            | Self::DragAndDrop => Support::Experimental,
            Self::HardwareAcceleration | Self::Metal => Support::Experimental,
            _ => Support::Unimplemented,
        }
    }

    /// A name for UI or logs, such as `Menu Bar`.
    pub fn description(&self) -> &'static str {
        match self {
            Capability::MultipleWindows => "Multiple Windows",
            Capability::WindowResizing => "Window Resizing",
            Capability::WindowMinimization => "Window Minimization",
            Capability::WindowMaximization => "Window Maximization",
            Capability::FullscreenMode => "Fullscreen Mode",
            Capability::MenuBar => "Menu Bar",
            Capability::ContextMenus => "Context Menus",
            Capability::KeyboardShortcuts => "Keyboard Shortcuts",
            Capability::FileDialogs => "File Dialogs",
            Capability::ColorPicker => "Color Picker",
            Capability::FontPicker => "Font Picker",
            Capability::SystemNotifications => "System Notifications",
            Capability::MouseInput => "Mouse Input",
            Capability::TouchInput => "Touch Input",
            Capability::KeyboardInput => "Keyboard Input",
            Capability::StylusInput => "Stylus/Pen Input",
            Capability::HardwareAcceleration => "Hardware Acceleration",
            Capability::OpenGL => "OpenGL",
            Capability::Metal => "Metal",
            Capability::Vulkan => "Vulkan",
            Capability::DirectX => "DirectX",
            Capability::SystemTray => "System Tray",
            Capability::DockIntegration => "Dock Integration",
            Capability::TaskbarIntegration => "Taskbar Integration",
            Capability::AppIndicators => "App Indicators",
            Capability::DragAndDrop => "Drag and Drop",
            Capability::Clipboard => "Clipboard",
            Capability::ScreenCapture => "Screen Capture",
            Capability::WindowTransparency => "Window Transparency",
            Capability::WindowShadows => "Window Shadows",
        }
    }
}

const ALL: &[Capability] = &[
    Capability::MultipleWindows,
    Capability::WindowResizing,
    Capability::WindowMinimization,
    Capability::WindowMaximization,
    Capability::FullscreenMode,
    Capability::MenuBar,
    Capability::ContextMenus,
    Capability::KeyboardShortcuts,
    Capability::FileDialogs,
    Capability::ColorPicker,
    Capability::FontPicker,
    Capability::SystemNotifications,
    Capability::MouseInput,
    Capability::TouchInput,
    Capability::KeyboardInput,
    Capability::StylusInput,
    Capability::HardwareAcceleration,
    Capability::OpenGL,
    Capability::Metal,
    Capability::Vulkan,
    Capability::DirectX,
    Capability::SystemTray,
    Capability::DockIntegration,
    Capability::TaskbarIntegration,
    Capability::AppIndicators,
    Capability::DragAndDrop,
    Capability::Clipboard,
    Capability::ScreenCapture,
    Capability::WindowTransparency,
    Capability::WindowShadows,
];

/// Answers what Aurea can do on a platform.
///
/// ```
/// use aurea_foundation::{Capability, CapabilityChecker, DesktopPlatform, Platform, Support};
///
/// let checker = CapabilityChecker::for_platform(Platform::Desktop(DesktopPlatform::Linux));
/// assert!(checker.has(Capability::MenuBar));
/// assert_eq!(checker.support(Capability::SystemTray), Support::Unimplemented);
/// ```
#[derive(Debug, Clone, Copy)]
pub struct CapabilityChecker {
    platform: Platform,
}

impl CapabilityChecker {
    /// A checker for the platform this build targets.
    pub fn new() -> Self {
        Self {
            platform: Platform::current(),
        }
    }

    /// A checker for `platform`.
    pub fn for_platform(platform: Platform) -> Self {
        Self { platform }
    }

    /// Whether Aurea can use this here. [`Support::Experimental`] counts as yes.
    pub fn has(&self, capability: Capability) -> bool {
        self.support(capability).is_usable()
    }

    /// How well Aurea supports this here.
    pub fn support(&self, capability: Capability) -> Support {
        capability.support_on(self.platform)
    }

    /// Whether `capability` is a GPU rendering backend. The support answers do not check what was
    /// compiled in.
    ///
    /// ```
    /// use aurea_foundation::{Capability, CapabilityChecker};
    ///
    /// assert!(CapabilityChecker::is_gpu(Capability::Vulkan));
    /// assert!(!CapabilityChecker::is_gpu(Capability::MenuBar));
    /// ```
    pub fn is_gpu(capability: Capability) -> bool {
        matches!(
            capability,
            Capability::HardwareAcceleration
                | Capability::Vulkan
                | Capability::Metal
                | Capability::DirectX
                | Capability::OpenGL
        )
    }

    /// Everything Aurea can do here.
    pub fn available_capabilities(&self) -> Vec<Capability> {
        ALL.iter().copied().filter(|&cap| self.has(cap)).collect()
    }

    /// Everything it cannot, whether because the platform lacks it or because Aurea has no code for
    /// it.
    pub fn unavailable_capabilities(&self) -> Vec<Capability> {
        ALL.iter().copied().filter(|&cap| !self.has(cap)).collect()
    }

    /// The capabilities the platform offers that Aurea has not implemented.
    ///
    /// ```
    /// use aurea_foundation::{Capability, CapabilityChecker, DesktopPlatform, Platform};
    ///
    /// let checker = CapabilityChecker::for_platform(Platform::Desktop(DesktopPlatform::Linux));
    /// let missing = checker.unimplemented_capabilities();
    /// assert!(missing.contains(&Capability::SystemTray));
    /// assert!(!missing.contains(&Capability::MenuBar));
    /// ```
    pub fn unimplemented_capabilities(&self) -> Vec<Capability> {
        ALL.iter()
            .copied()
            .filter(|&cap| self.support(cap) == Support::Unimplemented)
            .collect()
    }

    /// The platform this checker is for.
    pub fn platform(&self) -> Platform {
        self.platform
    }
}

impl Default for CapabilityChecker {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_means_the_platform_lacks_it() {
        for platform in [
            Platform::Desktop(DesktopPlatform::Windows),
            Platform::Desktop(DesktopPlatform::MacOS),
            Platform::Desktop(DesktopPlatform::Linux),
            Platform::Mobile(MobilePlatform::IOS),
            Platform::Mobile(MobilePlatform::Android),
        ] {
            let checker = CapabilityChecker::for_platform(platform);
            for &capability in ALL {
                let unavailable = checker.support(capability) == Support::Unavailable;
                assert_eq!(
                    unavailable,
                    !capability.is_available_on(platform),
                    "{capability:?} on {platform:?}"
                );
                assert_eq!(
                    checker.has(capability),
                    checker.support(capability).is_usable()
                );
            }
        }
    }

    #[test]
    fn the_three_lists_partition_everything() {
        let checker = CapabilityChecker::for_platform(Platform::Desktop(DesktopPlatform::Windows));
        let available = checker.available_capabilities().len();
        let unavailable = checker.unavailable_capabilities().len();

        assert_eq!(available + unavailable, ALL.len());
    }

    #[test]
    fn experimental_is_usable_and_the_rest_are_not() {
        assert!(Support::Supported.is_usable());
        assert!(Support::Experimental.is_usable());
        assert!(!Support::Unimplemented.is_usable());
        assert!(!Support::Unavailable.is_usable());
    }

    #[test]
    fn every_capability_has_a_description() {
        for cap in ALL {
            assert!(!cap.description().is_empty(), "{cap:?} has no description");
        }
    }
}
