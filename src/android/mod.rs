//! Android: the app's UI filling an `AureaActivity`, drawn on the GPU with the `zengpu` feature
//! and on the CPU otherwise, or when the GPU cannot start. A finger comes in as the mouse; two
//! fingers scroll as the wheel, pinch as [`WindowEvent::Magnify`] and twist as
//! [`WindowEvent::Rotate`]. A pen also comes as [`WindowEvent::Pen`] with its pressure and lean.
//!
//! Not on Android, and they return [`crate::AureaError::Unsupported`]: menu bars and menu items,
//! tray icons, native widgets and their handles, several windows and their position or size,
//! hiding a window, keyboard shortcuts, cursor icon and grab, and the native color dialog. Android
//! keeps one window per Activity, and the system sizes it.
//!
//! The Java side is `dev.aurea.AureaActivity`, in the `aurea` Gradle module next to the sample in
//! `mobile/android/`. An app subclasses it, names its native library, and defines `aurea_main`,
//! which calls [`run`]:
//!
//! ```rust,ignore
//! #[unsafe(no_mangle)]
//! pub extern "C" fn aurea_main() -> std::ffi::c_int {
//!     aurea::android::run(Theme::dark(), |ui, width, height| draw(ui, width, height));
//!     0
//! }
//! ```

mod documents;
mod host;
mod java;
mod logcat;
mod sheets;
mod window;

use std::cell::RefCell;
use std::ffi::{c_int, c_void};
use std::path::PathBuf;
use std::rc::Rc;
#[cfg(feature = "zengpu")]
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, Once, OnceLock};

use crate::app::{self, Hosted, opened};
use crate::{Insets, Rect};
use aurea_ffi::{
    ng_android_on_destroy, ng_android_on_pause, ng_android_on_resume, ng_android_on_surface_lost,
    ng_android_on_surface_recreated, ng_android_set_activity,
};

pub use documents::{export_files, pick_files, share_files};
#[cfg(feature = "accessibility")]
pub(crate) use java::with_host_view;
use java::{
    Arg, JClass, JFloatArray, JNI_FALSE, JNI_TRUE, JNI_VERSION_1_6, JNIEnv, JObject, JString, call,
    jboolean, jdouble, jfloat, jint,
};
pub use sheets::alert;

use crate::dispatch;
#[cfg(feature = "zengpu")]
use crate::gpu_ready;
use crate::input::gamepad;
use crate::render::{CanvasId, register_host_canvas};
use crate::ui::{FrameAsk, Theme, Ui};
use crate::{AureaResult, WindowEvent};
#[cfg(feature = "zengpu")]
use aurea_render::ZenGpuContext;

unsafe extern "C" {
    /// The app's entry: it calls [`run`]. `AureaActivity` calls it once, when it is first made.
    fn aurea_main() -> c_int;
}

/// Runs `app` as the app's UI: it draws the UI each frame, given the safe area's logical width and
/// height. Call it from `aurea_main`; it returns, and the Activity drives frames from then on.
pub fn run<R: Into<FrameAsk>>(
    theme: Theme,
    app: impl FnMut(&mut Ui<'_, u64>, f32, f32) -> AureaResult<R> + 'static,
) {
    if let Err(e) = app::run_with(theme, app) {
        log::warn!("android app: {e}");
    }
}

/// [`crate::app::run`]'s end on Android.
pub(crate) fn run_hosted(app: Rc<RefCell<dyn Hosted>>, theme: Theme) {
    host::set_app(app, theme);
}

/// Calls `listener` with each finger, as mouse events, and each pen reading, as
/// [`WindowEvent::Pen`] with pressure and tilt, the way a desktop window reports a pen. It also
/// gets the app's lifecycle: focus, [`WindowEvent::Minimized`] on going to the background (save
/// there; Android may stop the app after), and [`WindowEvent::MemoryWarning`].
/// Every listener gets every event, in the order they were added. Call it on the UI thread,
/// as from `aurea_main`: listeners are kept per thread, so one added elsewhere never runs.
pub fn on_event(listener: impl FnMut(&WindowEvent) + 'static) {
    host::add_listener(Box::new(listener));
}

/// Total memory, the app's limit, thermal status and battery saving, all from the Activity. All
/// zero when it isn't there.
pub(crate) fn device_values() -> [i64; 4] {
    java::call_longs("deviceFromNative", "()[J").unwrap_or_default()
}

/// Asks for a frame from any thread, such as when background work finishes. The UI's own
/// animations and input already draw frames; this is for what they cannot see.
pub fn request_frame() {
    call("requestFrameFromNative", "()V", &[]);
}

/// Shows the on-screen keyboard, or hides it, from any thread, such as when a text field takes or
/// loses focus. What it types comes as [`WindowEvent::TextInput`], what an input method such as
/// Korean or Japanese is still composing as [`WindowEvent::ImePreedit`], and keys such as delete
/// and enter as [`WindowEvent::KeyInput`].
///
/// # Errors
///
/// [`AureaError::ElementOperationFailed`](crate::AureaError::ElementOperationFailed) when the
/// Activity is not up.
pub fn show_keyboard(show: bool) -> AureaResult<()> {
    reached(call("showKeyboardFromNative", "(Z)V", &[Arg::Bool(show)]))
}

fn reached(called: bool) -> AureaResult<()> {
    if called {
        Ok(())
    } else {
        Err(crate::AureaError::ElementOperationFailed)
    }
}

/// Where text is being typed, in logical pixels from the safe area's top left, so input methods
/// show their candidates beside it. Call when the caret moves, from any thread.
///
/// # Errors
///
/// As [`show_keyboard`].
pub fn set_text_area(area: Rect) -> AureaResult<()> {
    let Insets { left, top, .. } = safe_area();
    let scale = scale();
    reached(call(
        "setTextAreaFromNative",
        "(FFFF)V",
        &[
            Arg::Float((area.x + left) * scale),
            Arg::Float((area.y + top) * scale),
            Arg::Float(area.width * scale),
            Arg::Float(area.height * scale),
        ],
    ))
}

/// The screen's refresh rate in hertz, as it runs now; 60 before the Activity is up.
pub fn refresh_rate() -> f32 {
    java::call_float("refreshRateFromNative", "()F", &[])
        .filter(|rate| *rate > 0.0)
        .unwrap_or(60.0)
}

/// Asks for frames at the screen's top rate while `high`, such as while a pen stroke is live, and
/// the system's own pacing again after, which saves power. Android 11 and later, and false where
/// older or before the Activity is up; from any thread.
pub fn set_high_frame_rate(high: bool) -> bool {
    java::call_bool("setHighFrameRateFromNative", "(Z)Z", &[Arg::Bool(high)])
}

/// The screen as a canvas id, so code that wakes a [`crate::Canvas`] with
/// [`crate::render::request_canvas_redraw`] or [`crate::render::request_canvas_redraw_at`], such
/// as background jobs, wakes the Android host the same way. Any thread may use it.
pub fn canvas_id() -> CanvasId {
    static CANVAS: LazyLock<CanvasId> = LazyLock::new(|| register_host_canvas(request_frame));
    *CANVAS
}

/// Whether the mouse event currently being delivered came from a pen, such as an Apple Pencil or
/// a stylus.
pub(crate) fn is_pointer_pencil() -> bool {
    host::POINTER_PENCIL.load(Ordering::Relaxed)
}

/// Old path of [`crate::input::is_pointer_pencil`].
#[deprecated(since = "0.2.0", note = "use `aurea::input::is_pointer_pencil`")]
pub fn pointer_is_pencil() -> bool {
    is_pointer_pencil()
}

/// The app's private files folder, `Context.getFilesDir()`; `None` before the Activity is up.
pub(crate) fn files_dir() -> Option<PathBuf> {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    app_folder(&DIR, "getFilesDir")
}

/// The app's cache folder, `Context.getCacheDir()`, which the system may empty when space runs out.
pub(crate) fn cache_dir() -> Option<PathBuf> {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    app_folder(&DIR, "getCacheDir")
}

/// Hears the back gesture or button: `handler` answers true when it took it, as by closing a panel,
/// and on false Android does its default and leaves the app. An open popup closes before this is
/// asked. Call it on the UI thread, where `handler` runs; one set elsewhere is never asked. A frame
/// is requested after it.
pub fn on_back(handler: impl FnMut() -> bool + 'static) {
    host::set_back(Box::new(handler));
}

/// The system's languages, most preferred first; none before the Activity is up.
pub(crate) fn language_tags() -> Vec<String> {
    let tags =
        java::call_text("localesFromNative", "()Ljava/lang/String;", &[]).unwrap_or_default();
    tags.split(',')
        .filter(|tag| !tag.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The path of the `java.io.File` the Activity's `getter` returns, kept once read.
fn app_folder(slot: &OnceLock<PathBuf>, getter: &str) -> Option<PathBuf> {
    if let Some(dir) = slot.get() {
        return Some(dir.clone());
    }
    let dir = PathBuf::from(java::call_file(getter)?);
    Some(slot.get_or_init(|| dir).clone())
}

/// Opens `url` in the app that handles it, such as the browser; [`crate::files::open_url`] checks it
/// first.
pub(crate) fn open_url(url: &str) -> bool {
    java::call_bool(
        "openUrlFromNative",
        "(Ljava/lang/String;)Z",
        &[Arg::Text(url)],
    )
}

pub(crate) fn clipboard_text() -> Option<String> {
    java::call_text("clipboardTextFromNative", "()Ljava/lang/String;", &[])
}

pub(crate) fn set_clipboard_text(text: &str) -> bool {
    call(
        "setClipboardTextFromNative",
        "(Ljava/lang/String;)V",
        &[Arg::Text(text)],
    )
}

pub(crate) fn clipboard_png(max_bytes: usize) -> Option<Vec<u8>> {
    let max = i64::try_from(max_bytes).unwrap_or(i64::MAX);
    java::call_bytes("clipboardPngFromNative", "(J)[B", &[Arg::Long(max)])
}

pub(crate) fn set_clipboard_png(png: &[u8]) -> bool {
    java::call_bool("setClipboardPngFromNative", "([B)Z", &[Arg::Bytes(png)])
}

/// The screen's pixels per logical pixel: about 2.6 on a typical phone, 1 before the first surface.
pub fn scale() -> f32 {
    host::scale()
}

/// The safe area's insets, left, top, right and bottom, in logical pixels. The app draws only
/// inside them: the UI's origin is the safe area's top left, the drawing context is its size, and
/// the theme's background fills the rest of the screen.
pub fn safe_area() -> Insets {
    Insets::from(host::safe_area())
}

/// How much of the safe area the on-screen keyboard covers from the bottom, in logical pixels; 0
/// when it is down. Keep what is being typed into above it. Android 11 and later.
pub fn keyboard_height() -> f32 {
    let covered = f32::from_bits(KEYBOARD.load(Ordering::Relaxed)) / scale().max(1.0);
    (covered - safe_area().bottom).max(0.0)
}

/// The keyboard's height from the bottom of the screen, in device pixels, as an `f32`'s bits.
static KEYBOARD: AtomicU32 = AtomicU32::new(0);

/// Whether to draw on the GPU, through ZenGPU's Vulkan backend; call before [`run`]. On by default
/// with the `zengpu` feature, which it needs; the CPU draws when it is off, or when the GPU cannot
/// start.
pub fn use_gpu(on: bool) {
    host::GPU_WANTED.store(on, Ordering::Relaxed);
}

/// The GPU the host draws with, once it has a surface on it, for the app's own textures and
/// renderers to share. `None` off the UI thread.
#[cfg(feature = "zengpu")]
pub fn gpu_context() -> Option<Arc<ZenGpuContext>> {
    host::gpu_context()
}

/// Calls `ready` with the host's GPU once it is up, or now if it is, for the app's own textures and
/// renderers; it is not called while the host draws on the CPU. Call it on the UI thread.
#[cfg(feature = "zengpu")]
pub fn on_gpu_ready(ready: impl FnOnce(Arc<ZenGpuContext>) + 'static) {
    gpu_ready::on_ready(ready);
}

/// Switches the theme from the next frame, and asks for one. From any thread.
pub fn set_theme(theme: Theme) {
    host::set_theme(theme);
}

#[unsafe(no_mangle)]
extern "system" fn JNI_OnLoad(_vm: *mut c_void, _reserved: *mut c_void) -> jint {
    logcat::install();
    JNI_VERSION_1_6
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeCreate(
    env: JNIEnv,
    _class: JClass,
    activity: JObject,
) {
    let Some((vm, activity)) = java::set_activity(&env, &activity) else {
        return;
    };
    unsafe { ng_android_set_activity(vm, activity) };
    // the Activity is made again on rotation and on reopening; the app keeps running.
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        unsafe { aurea_main() };
    });
}

/// The surface view, for TalkBack's accessibility delegate; called again on a new Activity.
#[cfg(feature = "accessibility")]
#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeAccessibilityView(
    env: JNIEnv,
    _class: JClass,
    view: JObject,
) {
    if java::set_host_view(&env, &view) {
        host::accessibility_view_changed();
    }
}

/// Without screen reader support the Activity still hands over its view, and nothing takes it.
#[cfg(not(feature = "accessibility"))]
#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeAccessibilityView(
    _env: JNIEnv,
    _class: JClass,
    _view: JObject,
) {
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeDestroy(
    _env: JNIEnv,
    _class: JClass,
    finishing: jboolean,
) {
    unsafe { ng_android_on_destroy() };
    // a finished Activity is let go; one made for a rotation replaces it in nativeCreate.
    if finishing != JNI_FALSE {
        java::forget_activity();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeLifecycle(
    _env: JNIEnv,
    _class: JClass,
    state: jint,
) {
    match state {
        0 => unsafe { ng_android_on_resume() },
        1 => unsafe { ng_android_on_pause() },
        _ => {}
    }
    host::lifecycle(state);
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeSurfaceChanged(
    env: JNIEnv,
    _class: JClass,
    surface: JObject,
    width: jint,
    height: jint,
    density: jfloat,
) {
    let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
        return;
    };
    unsafe { ng_android_on_surface_recreated() };
    host::surface_changed(java::raw(&env, &surface), width, height, density);
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeSurfaceDestroyed(
    _env: JNIEnv,
    _class: JClass,
) {
    host::surface_destroyed();
    unsafe { ng_android_on_surface_lost() };
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
extern "system" fn Java_dev_aurea_AureaActivity_nativePointer(
    _env: JNIEnv,
    _class: JClass,
    phase: jint,
    id: jint,
    tool: jint,
    x: jfloat,
    y: jfloat,
    pressure: jfloat,
    tilt: jfloat,
    orientation: jfloat,
    barrel: jboolean,
    age: jdouble,
) {
    host::pointer(
        phase,
        id,
        tool,
        (x, y),
        pressure,
        (tilt, orientation),
        barrel != JNI_FALSE,
        age,
    );
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeMouse(
    _env: JNIEnv,
    _class: JClass,
    action: jint,
    x: jfloat,
    y: jfloat,
    button: jint,
    held: jint,
    meta: jint,
) {
    host::mouse(action, (x, y), button, held, meta);
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeWheel(
    _env: JNIEnv,
    _class: JClass,
    h: jfloat,
    v: jfloat,
    x: jfloat,
    y: jfloat,
    meta: jint,
) {
    host::wheel(h, v, (x, y), meta);
}

/// Pad `id` as it is now, or gone when `name` is null: buttons as bits in `PadButton`'s order,
/// and the six axes in `PadAxis`'s.
#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativePad(
    mut env: JNIEnv,
    _class: JClass,
    id: jint,
    name: JString,
    buttons: jint,
    axes: JFloatArray,
) {
    let name = (!name.is_null())
        .then(|| java::text_of(&mut env, &name))
        .flatten();
    let mut values = [0.0f32; 6];
    if java::floats_of(&env, &axes, &mut values).is_none() {
        values = [0.0; 6];
    }
    gamepad::send(id, name, buttons.cast_unsigned(), values);
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeInsets(
    _env: JNIEnv,
    _class: JClass,
    left: jfloat,
    top: jfloat,
    right: jfloat,
    bottom: jfloat,
) {
    host::set_insets(left, top, right, bottom);
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeDeviceChanged(_env: JNIEnv, _class: JClass) {
    host::device_changed();
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeHardKeyboard(
    _env: JNIEnv,
    _class: JClass,
    connected: jboolean,
) {
    host::hard_keyboard(connected != JNI_FALSE);
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeOpened(
    mut env: JNIEnv,
    _class: JClass,
    path: JString,
) {
    if let Some(path) = java::text_of(&mut env, &path) {
        opened(vec![PathBuf::from(path)]);
    }
}

/// [`WindowEvent::OpenRequested`], for the app to take what it was asked to open.
pub(crate) fn open_requested() {
    host::open_requested();
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeBack(
    _env: JNIEnv,
    _class: JClass,
) -> jboolean {
    if host::back() { JNI_TRUE } else { JNI_FALSE }
}

/// Gesture insets and corner radii then cutouts: one `Rect` is four values, four cutouts at most.
const SHAPE_VALUES: usize = 24;

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeScreenShape(
    env: JNIEnv,
    _class: JClass,
    values: JFloatArray,
) {
    let mut shape = [0.0; SHAPE_VALUES];
    if let Some(len) = java::floats_of(&env, &values, &mut shape) {
        host::set_shape(&shape[..len]);
        request_frame();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeKeyboard(
    _env: JNIEnv,
    _class: JClass,
    bottom: jfloat,
) {
    KEYBOARD.store(bottom.max(0.0).to_bits(), Ordering::Relaxed);
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeLightTheme(
    _env: JNIEnv,
    _class: JClass,
) -> jboolean {
    if host::light_theme() {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeKey(
    _env: JNIEnv,
    _class: JClass,
    code: jint,
    pressed: jboolean,
    meta: jint,
) {
    host::key(code, pressed != JNI_FALSE, meta);
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeText(
    mut env: JNIEnv,
    _class: JClass,
    text: JString,
) {
    if let Some(text) = java::text_of(&mut env, &text) {
        host::text(text);
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativePreedit(
    mut env: JNIEnv,
    _class: JClass,
    text: JString,
    cursor: jint,
) {
    if let Some(text) = java::text_of(&mut env, &text) {
        host::preedit(text, cursor);
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativePenTap(_env: JNIEnv, _class: JClass) {
    host::pen_tap();
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeFrame(
    _env: JNIEnv,
    _class: JClass,
) -> jboolean {
    let more = host::frame();
    // after the frame, with nothing borrowed: what workers and `after_frame` queued
    dispatch::drain();
    if more { JNI_TRUE } else { JNI_FALSE }
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_aurea_AureaActivity_nativeTrimMemory(
    _env: JNIEnv,
    _class: JClass,
    level: jint,
) {
    host::memory_low(level);
}
