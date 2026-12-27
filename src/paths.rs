//! Old paths at the crate root. They still build and warn with the new one, and go in 0.3.
//! A `pub use` cannot warn, so types are aliases and functions are calls.
#![allow(deprecated)]

use std::time::Duration;

use aurea_runtime::DamageRegion as Damage;

use crate::input::keymap as keys;
use crate::render::{CanvasId, Font};
use crate::{AureaResult, input, platform};

#[cfg(feature = "widgets")]
#[doc(hidden)]
pub use crate::elements::aliases::root::{
    Button, Checkbox, ComboBox, ImageView, Label, ProgressBar, RadioGroup, RowList, ScrollView,
    ScrollbarPolicy, SidebarList, Slider, Spacer, SpinBox, SplitOrientation, SplitView, TabBar,
    Table, TextEditor, TextField, TextView,
};
#[doc(hidden)]
pub use crate::elements::aliases::root::{Divider, DividerOrientation, Orientation, Stack};
#[doc(hidden)]
pub use crate::window::{clipboard_text, set_clipboard_text};

/// Items of module `$home`, by the old path. `$note` names the new one.
macro_rules! moved {
    ($home:ident, $note:literal, types: $($name:ident)+) => {$(
        #[doc(hidden)]
        #[deprecated(since = "0.2.0", note = $note)]
        pub type $name = crate::$home::$name;
    )+};
    ($home:ident, $note:literal, fns: $(
        fn $name:ident($($arg:ident: $of:ty),*) $(-> $out:ty)?;
    )+) => {$(
        #[doc(hidden)]
        #[deprecated(since = "0.2.0", note = $note)]
        pub fn $name($($arg: $of),*) $(-> $out)? {
            crate::$home::$name($($arg),*)
        }
    )+};
}

moved!(elements, "moved to `aurea::elements`", fns:
    fn set_native_font(font: Option<&Font>) -> AureaResult<()>;
);

#[cfg(feature = "files")]
#[doc(hidden)]
pub use from_files::*;
#[cfg(feature = "files")]
mod from_files {
    use crate::AureaResult;
    use std::path::{Path, PathBuf};

    moved!(files, "moved to `aurea::files`", types: FileCache Stamp);
    moved!(files, "moved to `aurea::files`", fns:
        fn app_cache_dir() -> Option<PathBuf>;
        fn app_config_dir() -> Option<PathBuf>;
        fn app_data_dir() -> Option<PathBuf>;
        fn app_local_data_dir() -> Option<PathBuf>;
        fn cache_dir(app: &str) -> Option<PathBuf>;
        fn config_dir(app: &str) -> Option<PathBuf>;
        fn data_dir(app: &str) -> Option<PathBuf>;
        fn local_data_dir(app: &str) -> Option<PathBuf>;
        fn documents_dir() -> Option<PathBuf>;
        fn open_path(path: &Path) -> AureaResult<()>;
        fn open_url(url: &str) -> AureaResult<()>;
        fn reveal_path(path: &Path) -> AureaResult<()>;
        fn sheet_presented() -> bool;
    );
}

/// Moved to [`crate::input::keymap`].
#[doc(hidden)]
#[deprecated(since = "0.2.0", note = "moved to `aurea::input::keymap`")]
pub mod keymap {
    pub use crate::input::keymap::*;
}
#[doc(hidden)]
#[deprecated(since = "0.2.0", note = "moved to `aurea::input::keymap`")]
pub type Chord = keys::Chord;
#[doc(hidden)]
#[deprecated(since = "0.2.0", note = "moved to `aurea::input::keymap`")]
pub type Keymap<A> = keys::Keymap<A>;
#[doc(hidden)]
#[deprecated(since = "0.2.0", note = "moved to `aurea::input::keymap`")]
pub type Scope = keys::Scope;
/// An alias has no constructor.
#[doc(hidden)]
#[allow(non_snake_case)]
#[deprecated(since = "0.2.0", note = "moved to `aurea::input::keymap`")]
pub const fn Scope(name: &'static str) -> Scope {
    keys::Scope(name)
}

moved!(input, "moved to `aurea::input`", types:
    PenMode PenSource PenStatus TouchMode WintabError
);
moved!(input, "moved to `aurea::input`", fns:
    fn is_keyboard_connected() -> bool;
    fn is_pen_prediction_on() -> bool;
    fn keyboard_height() -> f32;
    fn pen_mode() -> PenMode;
    fn pen_source() -> PenSource;
    fn pen_status() -> PenStatus;
    fn set_keyboard_follows_focus(on: bool);
    fn set_pen_mode(mode: PenMode);
    fn set_pen_prediction(on: bool);
    fn set_press_on_hold(on: bool);
);
#[doc(hidden)]
#[deprecated(since = "0.2.0", note = "use `aurea::input::is_keyboard_connected`")]
pub fn keyboard_connected() -> bool {
    input::is_keyboard_connected()
}
#[doc(hidden)]
#[deprecated(since = "0.2.0", note = "use `aurea::input::is_pointer_pencil`")]
pub fn pointer_is_pencil() -> bool {
    input::is_pointer_pencil()
}
#[doc(hidden)]
#[deprecated(since = "0.2.0", note = "use `aurea::input::is_press_on_hold`")]
pub fn press_on_hold() -> bool {
    input::is_press_on_hold()
}
#[doc(hidden)]
#[deprecated(since = "0.2.0", note = "use `aurea::input::is_pen_prediction_on`")]
pub fn pen_prediction() -> bool {
    input::is_pen_prediction_on()
}

moved!(integration, "moved to `aurea::integration`", types: NativeWindowHandle);

moved!(locale, "moved to `aurea::locale`", fns:
    fn locale() -> Option<String>;
    fn locales() -> Vec<String>;
);

moved!(menu, "moved to `aurea::menu`", types: MenuBar MenuShortcut ShortcutKey SubMenu);

moved!(platform, "moved to `aurea::platform`", types:
    Capability CapabilityChecker DesktopPlatform Device MobilePlatform OsVersion Platform Screen
    Support Thermal WheelScroll
);
moved!(platform, "moved to `aurea::platform`", fns:
    fn beep();
    fn device() -> Device;
    fn double_click() -> (Duration, f32);
    fn gpu_support(
        checker: &CapabilityChecker,
        capability: Capability
    ) -> Support;
    fn is_touch_active() -> bool;
    fn prefers_dark() -> Option<bool>;
    fn screen() -> Screen;
    fn set_high_frame_rate(high: bool) -> bool;
    fn simulate_screen(screen: Screen);
    fn trim_memory();
    fn wheel_scroll() -> WheelScroll;
);
#[doc(hidden)]
#[deprecated(since = "0.2.0", note = "moved to `aurea::platform`")]
pub const fn is_touch() -> bool {
    platform::is_touch()
}
#[doc(hidden)]
#[deprecated(since = "0.2.0", note = "use `aurea::platform::is_motion_reduced`")]
pub fn reduced_motion() -> bool {
    platform::is_motion_reduced()
}
#[doc(hidden)]
#[deprecated(since = "0.2.0", note = "use `aurea::platform::is_touch_active`")]
pub fn touch_active() -> bool {
    platform::is_touch_active()
}

/// What a window keeps for itself.
#[doc(hidden)]
#[deprecated(since = "0.2.0", note = "an app has no use for it")]
pub type DamageRegion = Damage;

/// Moved to [`crate::render::fonts`].
#[doc(hidden)]
#[deprecated(since = "0.2.0", note = "moved to `aurea::render::fonts`")]
pub mod fonts {
    pub use crate::render::fonts::*;
}
moved!(render, "moved to `aurea::render`", types: FrameCallbackId FrameScheduler TickerId);

moved!(task, "moved to `aurea::task`", types: LateWakeHandle WakeHandle);
moved!(task, "moved to `aurea::task`", fns:
    fn after_frame(call: impl FnOnce() + 'static);
    fn on_ui_thread(call: impl FnOnce() + Send + 'static);
    fn run_after(delay: Duration, call: impl FnOnce() + Send + 'static);
    fn wake_canvas(id: CanvasId) -> WakeHandle;
    fn wake_handle() -> WakeHandle;
);

#[cfg(feature = "tray")]
moved!(tray, "moved to `aurea::tray`", types: TrayIcon);

moved!(window, "moved to `aurea::window`", types:
    Attention CloseAnswer CursorGrabMode EventCallback GesturePhase Monitor MouseButtons Occlusion
    PenPhase PenSample PenSampler PenSampling PenTapAction PenTool PointerKind ScreenRect
    ScrollEvent ScrollPhase ScrollSource WindowClosed WindowManager WindowPlacement WindowProxy
    WindowType
);
