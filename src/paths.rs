//! Second paths at the crate root, kept so old imports still build. Each item is documented in its
//! own module.

#[allow(deprecated)]
#[cfg(feature = "widgets")]
#[doc(hidden)]
pub use crate::elements::aliases::root::{
    Button, Checkbox, ComboBox, ImageView, Label, ProgressBar, RadioGroup, RowList, ScrollView,
    ScrollbarPolicy, SidebarList, Slider, Spacer, SpinBox, SplitOrientation, SplitView, TabBar,
    Table, TextEditor, TextField, TextView,
};
#[allow(deprecated)]
#[doc(hidden)]
pub use crate::elements::aliases::root::{Divider, DividerOrientation, Orientation, Stack};
#[doc(hidden)]
pub use crate::elements::set_native_font;
#[cfg(feature = "files")]
#[doc(hidden)]
pub use crate::files::{
    FileCache, Stamp, app_cache_dir, app_config_dir, app_data_dir, app_local_data_dir, cache_dir,
    config_dir, data_dir, documents_dir, local_data_dir, open_path, open_url, reveal_path,
    sheet_presented,
};
#[doc(hidden)]
pub use crate::input::keymap::{self, Chord, Keymap, Scope};
#[doc(hidden)]
pub use crate::input::{
    PenMode, PenSource, PenStatus, TouchMode, WintabError, is_keyboard_connected,
    is_pen_prediction_on, keyboard_height, pen_mode, pen_source, pen_status, pointer_is_pencil,
    press_on_hold, set_keyboard_follows_focus, set_pen_mode, set_pen_prediction, set_press_on_hold,
};
#[allow(deprecated)]
#[doc(hidden)]
pub use crate::input::{keyboard_connected, pen_prediction};
#[doc(hidden)]
pub use crate::integration::NativeWindowHandle;
#[doc(hidden)]
pub use crate::locale::{locale, locales};
#[doc(hidden)]
pub use crate::menu::{MenuBar, MenuShortcut, ShortcutKey, SubMenu};
#[doc(hidden)]
pub use crate::platform::{
    Capability, CapabilityChecker, DesktopPlatform, Device, MobilePlatform, OsVersion, Platform,
    Screen, Support, Thermal, WheelScroll, beep, device, double_click, gpu_support, is_touch,
    is_touch_active, prefers_dark, reduced_motion, screen, set_high_frame_rate, simulate_screen,
    trim_memory, wheel_scroll,
};
#[doc(hidden)]
pub use crate::render::{FrameCallbackId, FrameScheduler, TickerId, fonts};
#[doc(hidden)]
pub use crate::task::{
    LateWakeHandle, WakeHandle, after_frame, on_ui_thread, run_after, wake_canvas, wake_handle,
};
#[cfg(feature = "tray")]
#[doc(hidden)]
pub use crate::tray::TrayIcon;
#[doc(hidden)]
pub use crate::window::{
    Attention, CloseAnswer, CursorGrabMode, EventCallback, GesturePhase, Monitor, MouseButtons,
    Occlusion, PenPhase, PenSample, PenSampler, PenSampling, PenTapAction, PenTool, PointerKind,
    ScreenRect, ScrollEvent, ScrollPhase, ScrollSource, WindowClosed, WindowManager,
    WindowPlacement, WindowProxy, WindowType,
};
#[allow(deprecated)]
#[doc(hidden)]
pub use crate::window::{clipboard_text, set_clipboard_text};

/// See [`is_touch_active`].
#[deprecated(note = "use `is_touch_active`")]
pub fn touch_active() -> bool {
    is_touch_active()
}
