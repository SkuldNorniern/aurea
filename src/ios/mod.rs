//! iOS: the app's UI filling the screen, drawn on the GPU with the `zengpu` feature and on the CPU
//! otherwise, or when the GPU cannot start. A finger comes in as the mouse; two fingers scroll
//! as the wheel, pinch as [`WindowEvent::Magnify`] and twist as [`WindowEvent::Rotate`].

mod documents;
mod sheets;

pub use documents::{export_files, pick_files};
pub use sheets::{Opacity, alert, ask_color, open_url, pick_color, share_files};
pub(crate) use sheets::{preview_path, reveal_path};

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_char, c_int};
use std::process::exit;
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

#[cfg(feature = "zengpu")]
use aurea_ffi::ng_ios_gpu_view;
use aurea_ffi::{
    NGIosHost, ng_ios_background_time, ng_ios_drop_gpu_view, ng_ios_end_background,
    ng_ios_hide_native, ng_ios_keyboard_height, ng_ios_refresh_rate, ng_ios_run_host,
    ng_ios_set_high_frame_rate, ng_ios_set_secure_text, ng_ios_set_text_area, ng_ios_show_keyboard,
    ng_ios_show_native, ng_ios_wake,
};

use crate::app::{Call, Context, FromFn, Hosted, Pending, Runner, Waiting, apply_on_phone};
use crate::appearance;
use crate::dispatch;
use crate::elements::Element;
use crate::ffi::callbacks::event_time;
use crate::ffi::{ng_platform_attach_menu, ng_platform_create_menu, ng_platform_destroy_menu};
#[cfg(feature = "zengpu")]
use crate::gpu_ready;
use crate::input::keyboard::{KeyboardFocus, set_keyboard_connected};
use crate::input::touch::Touches;
use crate::input::{drop, gamepad, ime, pen, text};
use crate::locale::{self};
use crate::menu::MenuBar;
use crate::platform::trim_memory;
use crate::platform::ui_thread;
use crate::render::{CanvasId, CpuRasterizer, Renderer, SurfaceInfo, register_host_canvas};
use crate::screen::{self, Screen};
use crate::ui::{FrameAsk, Theme, Ui};
use crate::wake::wake_at;
use crate::window::WindowId;
use crate::window::{MouseButtons, PointerKind, ScrollEvent, ScrollPhase, ScrollSource};
use crate::window::{PenPhase, PenSample, PenTapAction, PenTool};
use crate::{AureaError, AureaResult, KeyCode, Modifiers, MouseButton, Rect, WindowEvent};
use crate::{Insets, Point};
#[cfg(feature = "zengpu")]
use crate::{
    platform::{handles::NativeWindowHandle, zengpu::window_handles},
    render::{ZenGpuContext, ZenGpuRenderer},
};
use aurea_render::FrameOutcome;
#[cfg(feature = "zengpu")]
use std::sync::Arc;

/// The app and its widget state.
type App = Rc<RefCell<dyn Hosted>>;

struct Host {
    app: Option<App>,
    /// Whether [`App::start`](crate::app::App::start) ran.
    started: bool,
    theme: Theme,
    raster: Box<dyn Renderer>,
    /// Whether the GPU was tried yet; it is, on the first frame.
    gpu_tried: bool,
    pixels: (u32, u32),
    scale: f32,
    insets: [f32; 4],
    touches: Touches,
    keyboard: KeyboardFocus,
}

impl Host {
    /// Sizes the surface to the safe area of a `width` x `height` pixel screen, trying the GPU on
    /// the first call; false when the surface could not take the size.
    fn fit(&mut self, width: u32, height: u32, scale: f32, insets: [f32; 4]) -> bool {
        self.insets = insets.map(|v| v.max(0.0));
        let [left, top, right, bottom] = self.insets;
        // the surface is the safe area alone, so the UI's size is the size it can use.
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            clippy::cast_sign_loss
        )]
        let inside = |px: u32, before: f32, after: f32| {
            ((px as f32 - (before + after) * scale).round().max(1.0)) as u32
        };
        let pixels = (inside(width, left, right), inside(height, top, bottom));
        if self.pixels == pixels && (self.scale - scale).abs() <= f32::EPSILON {
            return true;
        }
        self.pixels = pixels;
        self.scale = scale;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let logical = |px: u32| (f64::from(px) / f64::from(scale)).ceil() as u32;
        let info =
            SurfaceInfo::with_size((logical(pixels.0).max(1), logical(pixels.1).max(1)), scale)
                .pixels(pixels);
        if !self.gpu_tried {
            self.gpu_tried = true;
            self.try_gpu(&info);
        }
        if let Err(e) = self.raster.configure(info) {
            log::warn!("ios surface: {e}");
            return false;
        }
        true
    }

    fn try_gpu(&mut self, info: &SurfaceInfo) {
        if !GPU_WANTED.load(Ordering::Relaxed) || !cfg!(feature = "zengpu") {
            return;
        }
        match gpu_renderer(info) {
            Ok(renderer) => self.raster = renderer,
            Err(e) => {
                log::warn!("ios: no gpu, drawing on the cpu: {e}");
                // SAFETY: on the main thread, as frames are.
                unsafe { ng_ios_drop_gpu_view() };
            }
        }
    }
}

/// Whether the host may draw on the GPU; see [`use_gpu`].
static GPU_WANTED: AtomicBool = AtomicBool::new(true);

/// The pen phase code the host uses for a predicted sample; see `host.h`.
const NG_IOS_PEN_PREDICTED: i32 = 4;

/// Set from any thread by [`request_frame`]; the display link polls it.
static WAKE: AtomicBool = AtomicBool::new(false);

static CANVAS: LazyLock<CanvasId> = LazyLock::new(|| register_host_canvas(request_frame));

/// Hears the events the host feeds the app.
type Listener = Box<dyn FnMut(&WindowEvent)>;

/// A theme to switch to from the next frame, from any thread.
static NEXT_THEME: Mutex<Option<Theme>> = Mutex::new(None);

thread_local! {
    static POINTER_PENCIL: Cell<bool> = const { Cell::new(false) };
    /// The screen's scale and safe area as of the last frame, apart from `HOST` so the app can read
    /// them while it draws.
    static SCREEN: Cell<(f32, [f32; 4])> = const { Cell::new((1.0, [0.0; 4])) };
    static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
    static HOST: RefCell<Host> = RefCell::new(Host {
        app: None,
        started: false,
        theme: Theme::dark(),
        raster: Box::new(CpuRasterizer::with_size((1, 1))),
        gpu_tried: false,
        pixels: (0, 0),
        scale: 1.0,
        insets: [0.0; 4],
        touches: Touches::new(),
        keyboard: KeyboardFocus::default(),
    });
}

/// Runs `app` as the whole iOS app: it draws the UI each frame, given the safe area's logical width
/// and height. UIKit owns the main thread from here, so this never returns. Panics off the main
/// thread.
pub fn run<R: Into<FrameAsk>>(
    theme: Theme,
    app: impl FnMut(&mut Ui<'_, u64>, f32, f32) -> AureaResult<R> + 'static,
) -> ! {
    let app = Runner::new(FromFn::new(theme.clone(), app));
    run_hosted(Rc::new(RefCell::new(app)), theme)
}

/// [`crate::app::run`]'s end on iOS.
pub(crate) fn run_hosted(app: Rc<RefCell<dyn Hosted>>, theme: Theme) -> ! {
    assert!(
        ui_thread::require().is_ok(),
        "ios::run must be called on the main thread"
    );
    // VoiceOver reads the drawn controls; the tree is built only once it asks
    #[cfg(feature = "accessibility")]
    if let Err(e) = app.borrow_mut().state().bind_accessibility(*CANVAS) {
        log::warn!("[aurea] VoiceOver: {e}");
    }
    HOST.with_borrow_mut(|host| {
        host.app = Some(app);
        host.theme = theme;
    });
    let host = NGIosHost {
        frame,
        touch,
        pen,
        light_theme,
        wake,
        background,
        lifecycle,
        key,
        preedit,
        pen_tap,
        mouse,
        dropped,
        keyboard,
        scroll,
    };
    exit(unsafe { ng_ios_run_host(host) })
}

/// Calls `listener` with each touch, as mouse events, and each Apple Pencil sample, as
/// [`WindowEvent::Pen`] with pressure and tilt, the way a desktop window reports a pen, with the
/// samples iOS predicts ahead of it as [`WindowEvent::PenPredicted`]. It also gets the app's
/// lifecycle: focus, [`WindowEvent::Minimized`] on going to the background (save there; iOS may
/// stop the app after), [`WindowEvent::MemoryWarning`], and [`WindowEvent::ThemeChanged`] when
/// the system switches between light and dark.
/// Every listener gets every event, in the order they were added. Call on the main thread,
/// where listeners also run; elsewhere this logs and adds nothing.
pub fn on_event(listener: impl FnMut(&WindowEvent) + 'static) {
    if ui_thread::allowed("ios::on_event") {
        LISTENERS.with_borrow_mut(|all| all.push(Box::new(listener)));
    }
}

/// Gives `events` to the UI and the app, then to the listeners.
fn hear(events: &[WindowEvent]) {
    WAITING.with(|waiting| {
        for event in events {
            waiting.event(event, run_hook);
        }
    });
    // taken out while they run, so one can add another; that one hears from the next event on.
    let mut running = LISTENERS.take();
    for event in events {
        for listener in &mut running {
            listener(event);
        }
    }
    LISTENERS.with_borrow_mut(|added| {
        running.append(added);
        *added = running;
    });
}

/// The app, when there is one and the host is free to say.
fn app() -> Option<App> {
    HOST.with(|host| host.try_borrow().ok()?.app.clone())
}

thread_local! {
    /// The menu bar [`crate::app::Context::menu_bar`] made, kept for the app's life.
    static MENU: RefCell<Option<MenuBar>> = const { RefCell::new(None) };
    static WAITING: Waiting = const { Waiting::new() };
}

/// Runs a hook now, outside the host's borrow so it may call back in. False while the host or
/// the app is busy.
fn run_hook(call: Call<'_>) -> bool {
    let Ok(app) = HOST.with(|host| host.try_borrow().map(|host| host.app.clone())) else {
        return false;
    };
    // without an app, events are for the listeners alone
    let Some(app) = app else {
        return true;
    };
    let Ok(mut app) = app.try_borrow_mut() else {
        return false;
    };
    let reply = app.hook(call, Context::detached());
    drop(app);
    if let Err(e) = reply.result {
        log::warn!("ios app: {e}");
    }
    if let Some(bar) = reply.menu {
        MENU.set(Some(bar));
    }
    apply_on_phone(reply.theme, reply.redraw);
    true
}

/// Runs `hook` after what waits already.
fn send(hook: Pending) {
    WAITING.with(|waiting| waiting.send(hook, run_hook));
}

/// Gives a menu's pick to the app. False in a program without one.
pub(crate) fn command(command: u32, _: Option<WindowId>) -> bool {
    let none = HOST.with(|host| host.try_borrow().is_ok_and(|host| host.app.is_none()));
    if none {
        return false;
    }
    send(Pending::Command(command));
    true
}

/// Builds the app's menu bar, shown on iPads with a keyboard; its shortcuts show in the
/// hold-Command overlay. The app's menus replace UIKit's standard ones. Keep the bar for as long
/// as the menus
/// should stay. Call [`request_frame`] from an item whose callback changes what is drawn.
pub fn create_menu_bar() -> AureaResult<MenuBar> {
    ui_thread::require()?;
    let handle = unsafe { ng_platform_create_menu() };
    if handle.is_null() {
        return Err(AureaError::MenuCreationFailed);
    }
    if unsafe { ng_platform_attach_menu(null_mut(), handle) } != 0 {
        unsafe { ng_platform_destroy_menu(handle) };
        return Err(AureaError::MenuCreationFailed);
    }
    Ok(MenuBar::new(handle, None))
}

/// Shows native `element` over the canvas at `area`, in points from the safe area's top left, or
/// moves it there. Touches on it stay with it, and it gets the system background if it has none.
/// Keep the element for as long as it should show. Call on the UI thread.
///
/// # Errors
///
/// [`AureaError::NotMainThread`] off the UI thread, and [`AureaError::ElementDestroyed`] when the
/// element is gone.
pub fn show_native(element: &impl Element, area: Rect) -> AureaResult<()> {
    ui_thread::require()?;
    // from `native`, not `handle`, which an element may override
    let view = element.native().live()?;
    // SAFETY: the handle is the element's own view, kept alive by `element` and the host.
    unsafe {
        ng_ios_show_native(view, area.x, area.y, area.width, area.height);
    }
    Ok(())
}

/// Takes native `element` off the canvas again. Call on the UI thread.
///
/// # Errors
///
/// As [`show_native`].
pub fn hide_native(element: &impl Element) -> AureaResult<()> {
    ui_thread::require()?;
    let view = element.native().live()?;
    // SAFETY: as in `show_native`.
    unsafe { ng_ios_hide_native(view) };
    Ok(())
}

unsafe extern "C" fn dropped(paths: *const c_char, x: f32, y: f32) {
    let [left, top, ..] = HOST.with_borrow(|host| host.insets);
    // SAFETY: the host passes the paths list as `drop::dropped` takes it.
    if let Some(event) = unsafe { drop::dropped(paths, f64::from(x - left), f64::from(y - top)) } {
        hear(&[event]);
    }
}

/// Asks for a frame from any thread, such as when background work finishes. The UI's own
/// animations and input already draw frames; this is for what they cannot see.
pub fn request_frame() {
    WAKE.store(true, Ordering::Release);
    // the display link pauses when idle; this starts it again on the main thread.
    unsafe { ng_ios_wake() };
}

/// The screen as a canvas id, so code that wakes a [`crate::Canvas`] with
/// [`crate::render::request_canvas_redraw`] or [`crate::render::request_canvas_redraw_at`], such
/// as background jobs, wakes the iOS host the same way. Any thread may use it.
pub fn canvas_id() -> CanvasId {
    *CANVAS
}

/// Whether the mouse event currently being delivered came from Apple Pencil.
pub(crate) fn is_pointer_pencil() -> bool {
    POINTER_PENCIL.get()
}

/// Old path of [`crate::input::is_pointer_pencil`].
#[deprecated(since = "0.2.0", note = "use `aurea::input::is_pointer_pencil`")]
pub fn pointer_is_pencil() -> bool {
    is_pointer_pencil()
}

/// The screen's pixels per point: 2 or 3 on current devices, 1 before the host draws a frame.
/// Read it on the main thread; other threads always see 1.
pub fn scale() -> f32 {
    SCREEN.get().0
}

/// The safe area's insets, left, top, right and bottom, in points. The app draws only inside them:
/// the UI's origin is the safe area's top left, the drawing context is its size, and the theme's
/// background fills the rest of the screen. Read it on the main thread; other threads always see
/// zero.
pub fn safe_area() -> Insets {
    Insets::from(SCREEN.get().1)
}

/// Whether to draw on the GPU, through ZenGPU's Metal backend; call before [`run`]. On by default
/// with the `zengpu` feature, which it needs; the CPU draws when it is off, or when the GPU cannot
/// start.
pub fn use_gpu(on: bool) {
    GPU_WANTED.store(on, Ordering::Relaxed);
}

/// The GPU the host draws with, once it has drawn a frame on it, for the app's own textures and
/// renderers to share. `None` off the main thread.
#[cfg(feature = "zengpu")]
pub fn gpu_context() -> Option<Arc<ZenGpuContext>> {
    gpu_ready::current()
}

/// Calls `ready` with the host's GPU once it is up, or now if it is, for the app's own textures and
/// renderers; it is not called while the host draws on the CPU. Call on the main thread; elsewhere
/// this logs and does nothing.
#[cfg(feature = "zengpu")]
pub fn on_gpu_ready(ready: impl FnOnce(Arc<ZenGpuContext>) + 'static) {
    if ui_thread::allowed("ios::on_gpu_ready") {
        gpu_ready::on_ready(ready);
    }
}

/// A renderer on the host's GPU view, the safe area's size.
#[cfg(feature = "zengpu")]
fn gpu_renderer(info: &SurfaceInfo) -> AureaResult<Box<dyn Renderer>> {
    // SAFETY: called on the main thread while the host view exists.
    let ui_view = unsafe { ng_ios_gpu_view() };
    let handles = window_handles(&NativeWindowHandle::IOS { ui_view })?;
    let context = Arc::new(ZenGpuContext::new()?);
    let renderer = ZenGpuRenderer::with_context(
        &handles,
        Arc::clone(&context),
        (info.width, info.height),
        info.scale_factor,
    )?;
    gpu_ready::made(&context);
    log::info!("ios: drawing with the gpu");
    Ok(Box::new(renderer))
}

#[cfg(not(feature = "zengpu"))]
fn gpu_renderer(_: &SurfaceInfo) -> AureaResult<Box<dyn Renderer>> {
    Err(AureaError::RenderingFailed)
}

/// Shows the on-screen keyboard, or hides it; call on the main thread, such as from the UI when a
/// text field takes or loses focus. What it types comes as [`WindowEvent::TextInput`], delete and
/// return as [`KeyCode::Backspace`] and [`KeyCode::Enter`] presses, and what an input method such
/// as Korean or Japanese is still composing as [`WindowEvent::ImePreedit`].
///
/// # Errors
///
/// [`AureaError::NotMainThread`] off the main thread.
pub fn show_keyboard(show: bool) -> AureaResult<()> {
    ui_thread::require()?;
    // SAFETY: on the main thread, checked above.
    unsafe { ng_ios_show_keyboard(c_int::from(show)) };
    Ok(())
}

/// Where text is being typed, in points from the safe area's top left, so input methods show
/// their candidates beside it; call on the main thread when the caret moves.
///
/// # Errors
///
/// [`AureaError::NotMainThread`] off the main thread.
pub fn set_text_area(area: Rect) -> AureaResult<()> {
    ui_thread::require()?;
    // SAFETY: on the main thread, checked above.
    unsafe { ng_ios_set_text_area(area.x, area.y, area.width, area.height) };
    Ok(())
}

/// How much of the safe area the on-screen keyboard covers from the bottom, in points; 0 when it
/// is down. Keep what is being typed into above it.
pub fn keyboard_height() -> f32 {
    if !ui_thread::allowed("ios::keyboard_height") {
        return 0.0;
    }
    // SAFETY: reads host state on the main thread, where the app draws.
    let covered = unsafe { ng_ios_keyboard_height() };
    (covered - safe_area().bottom).max(0.0)
}

/// The screen's top refresh rate in hertz: 120 on ProMotion screens, else 60.
pub fn refresh_rate() -> f32 {
    if !ui_thread::allowed("ios::refresh_rate") {
        return 0.0;
    }
    // SAFETY: reads UIKit state on the main thread, where the app draws.
    unsafe { ng_ios_refresh_rate() }
}

/// Asks for frames at the screen's top rate while `high`, such as while a pencil stroke is live,
/// and the system's own pacing again after, which saves power. iPhones also need
/// `CADisableMinimumFrameDurationOnPhone` in the app's Info.plist to go past 60. Call on the main
/// thread. False before iOS 15 or with no host view yet, where nothing changes.
pub fn set_high_frame_rate(high: bool) -> bool {
    // SAFETY: on the main thread, checked first.
    ui_thread::allowed("ios::set_high_frame_rate")
        && unsafe { ng_ios_set_high_frame_rate(c_int::from(high)) != 0 }
}

/// Switches the theme from the next frame, and asks for one. From any thread.
pub fn set_theme(theme: Theme) {
    *NEXT_THEME.lock().unwrap_or_else(PoisonError::into_inner) = Some(theme);
    request_frame();
}

unsafe extern "C" fn light_theme() -> i32 {
    HOST.with_borrow(|host| {
        let c = host.theme.palette.background;
        i32::from(u32::from(c.r) * 299 + u32::from(c.g) * 587 + u32::from(c.b) * 114 > 128_000)
    })
}

unsafe extern "C" fn background() -> u32 {
    HOST.with_borrow(|host| {
        let c = host.theme.palette.background;
        u32::from(c.r) << 16 | u32::from(c.g) << 8 | u32::from(c.b)
    })
}

/// The app going to and from the background: [`WindowEvent::Focused`] and
/// [`WindowEvent::Unfocused`] as it gains and loses the screen, [`WindowEvent::Minimized`] when it
/// goes to the background, where iOS may stop it without warning, so save then, and
/// [`WindowEvent::Restored`] when it comes back.
unsafe extern "C" fn lifecycle(state: i32) {
    if state == 7 {
        appearance_moved();
        return;
    }
    let event = match state {
        0 => {
            gamepad::set_app_focus(true);
            WindowEvent::Focused
        }
        1 => {
            gamepad::set_app_focus(false);
            WindowEvent::Unfocused
        }
        2 => WindowEvent::Minimized,
        3 => WindowEvent::Restored,
        4 => {
            HOST.with_borrow_mut(|host| host.raster.trim_memory());
            trim_memory();
            WindowEvent::MemoryWarning
        }
        5 => WindowEvent::DeviceChanged,
        6 => WindowEvent::Suspending {
            // SAFETY: the host calls this on the main thread, where it may be read.
            time_left: Duration::try_from_secs_f64(unsafe { ng_ios_background_time() }).ok(),
        },
        _ => return,
    };
    hear(&[event]);
    if state == 0 && locale::changed() {
        hear(&[WindowEvent::LocaleChanged]);
        request_frame();
    }
    if state == 0 {
        appearance_moved();
    }
}

/// Tells the app when the system went dark or light since it last looked.
fn appearance_moved() {
    if let Some(dark) = appearance::dark_changed() {
        hear(&[WindowEvent::ThemeChanged { dark }]);
        request_frame();
    }
}

/// Ends the time asked for on going to the background.
pub(crate) fn end_background() {
    // SAFETY: only touches state of the host, which is safe to end twice.
    unsafe { ng_ios_end_background() };
}

/// A key, and the text a press types: from a hardware keyboard, or text alone from the on-screen
/// one.
unsafe extern "C" fn key(code: u32, pressed: i32, modifiers: u32, text: *const c_char) {
    // SAFETY: the host passes a NUL-terminated string that lives for the call, or null.
    let text = (!text.is_null()).then(|| unsafe { CStr::from_ptr(text) }.to_string_lossy());
    let text = text.filter(|t| !t.is_empty());
    let key = KeyCode::from_raw(code);
    let mut events = Vec::new();
    // the on-screen keyboard types text with no key.
    if !matches!(key, KeyCode::Unknown(_)) || text.is_none() {
        events.push(WindowEvent::KeyInput {
            key,
            pressed: pressed != 0,
            modifiers: Modifiers::from_bits(modifiers),
        });
    }
    if let Some(text) = text {
        events.extend(text::typed(text.into_owned()));
    }
    hear(&events);
}

/// What an input method is composing, before it becomes text.
unsafe extern "C" fn preedit(text: *const c_char, cursor: c_int) {
    // SAFETY: the host passes a NUL-terminated string that lives for the call, or null.
    let text = if text.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    };
    if let Some(event) = ime::composing(text, cursor) {
        hear(&[event]);
    }
}

/// [`WindowEvent::OpenRequested`], for the app to take what it was asked to open.
pub(crate) fn open_requested() {
    hear(&[WindowEvent::OpenRequested]);
    request_frame();
}

/// A hardware keyboard came or went.
unsafe extern "C" fn keyboard(connected: c_int) {
    let connected = connected != 0;
    if set_keyboard_connected(connected) {
        let event = WindowEvent::KeyboardConnected { connected };
        hear(&[event]);
        request_frame();
    }
}

/// An Apple Pencil double tap or Pencil Pro squeeze.
unsafe extern "C" fn pen_tap(squeeze: c_int, action: c_int) {
    let action = PenTapAction::from_raw(u32::try_from(action).unwrap_or(u32::MAX));
    if let Some(event) = pen::tap(squeeze != 0, action) {
        hear(&[event]);
    }
}

/// A trackpad or mouse pointer: `action` is one of the host's `NG_IOS_MOUSE_*` codes, and `button`
/// the button held or pressed, -1 for none.
unsafe extern "C" fn mouse(action: i32, x: f32, y: f32, button: i32) {
    let button = u8::try_from(button).ok().map(MouseButton::from_raw);
    let event = HOST.with_borrow_mut(|host| {
        let [left, top, ..] = host.insets;
        let (x, y) = (f64::from(x - left), f64::from(y - top));
        let event = match action {
            0 => WindowEvent::MouseMove {
                x,
                y,
                buttons: MouseButtons::from_bits(button.map_or(0, |b| 1u32 << b.to_raw())),
                modifiers: Modifiers::default(),
                time: Duration::default(),
                pointer: PointerKind::Mouse,
            },
            1 | 2 => WindowEvent::MouseButton {
                button: button.unwrap_or(MouseButton::Left),
                pressed: action == 1,
                modifiers: Modifiers::default(),
                x,
                y,
                click_count: 1,
                pointer: PointerKind::Mouse,
                time: Duration::default(),
            },
            _ => WindowEvent::MouseExited,
        };
        event
    });
    POINTER_PENCIL.set(false);
    hear(&[event]);
}

/// A trackpad or mouse wheel scroll: deltas in points, `source` and `phase` as `NG_SCROLL_*`.
unsafe extern "C" fn scroll(dx: f32, dy: f32, x: f32, y: f32, source: i32, phase: i32) {
    let event = HOST.with_borrow_mut(|host| {
        let [left, top, ..] = host.insets;
        let event = WindowEvent::Scroll(
            ScrollEvent::new(
                f64::from(dx),
                f64::from(dy),
                scroll_source(source),
                scroll_phase(phase),
            )
            .inverted(true)
            .at(f64::from(x - left), f64::from(y - top)),
        );
        event
    });
    hear(&[event]);
}

fn scroll_source(source: i32) -> ScrollSource {
    match source {
        1 => ScrollSource::Trackpad,
        2 => ScrollSource::Touch,
        _ => ScrollSource::Wheel,
    }
}

fn scroll_phase(phase: i32) -> ScrollPhase {
    match phase {
        1 => ScrollPhase::Began,
        2 => ScrollPhase::Moved,
        3 => ScrollPhase::Ended,
        4 => ScrollPhase::Momentum,
        5 => ScrollPhase::MomentumEnded,
        _ => ScrollPhase::Discrete,
    }
}

unsafe extern "C" fn wake() -> i32 {
    dispatch::drain();
    let asked = WAKE.swap(false, Ordering::AcqRel);
    i32::from(asked || touch_waiting())
}

/// Whether a finger is waiting to be told apart, so a frame is wanted soon.
fn touch_waiting() -> bool {
    HOST.with_borrow(|host| host.touches.waiting())
}

unsafe extern "C" fn touch(action: i32, x: f32, y: f32, id: usize, pencil: i32) {
    let events = HOST.with_borrow_mut(|host| {
        let [left, top, ..] = host.insets;
        let at = Point::new(x - left, y - top);
        host.touches
            .native(action, id, at, pencil != 0, Instant::now())
    });
    if let Some(events) = events {
        POINTER_PENCIL.set(pencil != 0);
        hear(&events);
    }
}

/// A finger held still long enough becomes the mouse; checked before each frame.
fn settle_touches() {
    let events = HOST.with_borrow_mut(|host| host.touches.tick(Instant::now()));
    hear(&events);
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn pen(
    phase: i32,
    x: f64,
    y: f64,
    pressure: f32,
    tilt_x: f32,
    tilt_y: f32,
    twist: f32,
    age: f64,
) {
    let event = HOST.with_borrow_mut(|host| {
        let [left, top, ..] = host.insets;
        let sample = PenSample::at(x - f64::from(left), y - f64::from(top))
            .pressure(pressure.clamp(0.0, 1.0))
            .tilt(tilt_x.clamp(-90.0, 90.0), tilt_y.clamp(-90.0, 90.0))
            .twist(twist.rem_euclid(360.0))
            .phase(PenPhase::from_raw(u32::try_from(phase).unwrap_or(0)))
            .tool(PenTool::Tip)
            .time(event_time(age));
        // a predicted sample is ahead of the pen; the UI waits for the real one.
        if phase == NG_IOS_PEN_PREDICTED {
            return pen::predicted(sample.phase(PenPhase::Move));
        }
        pen::sample(sample)
    });
    if let Some(event) = event {
        hear(&[event]);
    }
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn frame(
    width: u32,
    height: u32,
    scale: f32,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    words: *mut *const u32,
    out_width: *mut u32,
    out_height: *mut u32,
    damage: *mut u32,
) -> i32 {
    // SAFETY: the host passes valid out pointers for the length of the call, `damage` four words.
    unsafe {
        *words = null();
        *out_width = 0;
        *out_height = 0;
        damage.write_bytes(0, 4);
    }
    settle_touches();
    if HOST
        .with_borrow_mut(|host| host.app.is_some() && !std::mem::replace(&mut host.started, true))
    {
        send(Pending::Start);
    }
    let again = HOST.with_borrow_mut(|host| {
        let scale = scale.max(1.0);
        if !host.fit(width, height, scale, [left, top, right, bottom]) {
            return 0;
        }
        SCREEN.set((host.scale, host.insets));
        screen::set(Screen::safe(host.insets.into()));
        let Host {
            app: Some(app),
            theme,
            raster,
            pixels: (pw, ph),
            ..
        } = host
        else {
            return 0;
        };
        let Ok(mut app) = app.try_borrow_mut() else {
            return 0;
        };
        #[allow(clippy::cast_precision_loss)]
        let (w, h) = (*pw as f32 / scale, *ph as f32 / scale);
        let drawn = (|| -> AureaResult<FrameOutcome> {
            let mut ctx = raster.begin_frame()?;
            ctx.clear(theme.palette.background)?;
            app.draw(&mut *ctx, theme, Rect::new(0.0, 0.0, w, h))?;
            drop(ctx);
            raster.end_frame()
        })();
        let outcome = match drawn {
            Ok(outcome) => outcome,
            Err(e) => {
                log::warn!("ios frame: {e}");
                return 0;
            }
        };
        // an unchanged frame keeps the layer's picture: no copy, no upload.
        if let (FrameOutcome::Presented, Some(out)) = (outcome, raster.frame_output()) {
            // SAFETY: as above; the words stay alive in the rasterizer until the next frame.
            let changed = changed_pixels(raster.last_frame_damage(), out.width, out.height);
            unsafe {
                *words = out.words().as_ptr();
                *out_width = out.width;
                *out_height = out.height;
                for (i, v) in changed.into_iter().enumerate() {
                    *damage.add(i) = v;
                }
            }
        }
        let next = NEXT_THEME
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(next) = next {
            *theme = next;
            return 1;
        }
        let state = app.state();
        let more = state.wants_frame();
        if !more && let Some(at) = state.next_frame_at() {
            wake_at(at, request_frame);
        }
        i32::from(more)
    });
    // Outside the host's borrow, as the view may call back.
    let ((wanted, caret), secure) = app()
        .and_then(|app| {
            let mut app = app.try_borrow_mut().ok()?;
            let state = app.state();
            Some((state.keyboard_wanted(), state.ime_secure()))
        })
        .unwrap_or(((false, None), false));
    let ask = HOST.with_borrow_mut(|host| host.keyboard.sync(wanted, caret));
    // SAFETY: on the main thread, in the host's frame; the view skips it when nothing changed.
    unsafe { ng_ios_set_secure_text(c_int::from(secure)) };
    // on the main thread, where neither fails
    if let Some(area) = ask.area {
        let _ = set_text_area(area);
    }
    if let Some(show) = ask.show {
        let _ = show_keyboard(show);
    }
    send(Pending::AfterFrame);
    dispatch::drain();
    again
}

/// The part of a `width` x `height` frame that changed, as x, y, width and height in whole pixels;
/// all of it when the rasterizer does not say.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn changed_pixels(damage: Option<Rect>, width: u32, height: u32) -> [u32; 4] {
    let Some(r) = damage else {
        return [0, 0, width, height];
    };
    let x0 = (r.x.floor().max(0.0) as u32).min(width);
    let y0 = (r.y.floor().max(0.0) as u32).min(height);
    let x1 = ((r.x + r.width).ceil().max(0.0) as u32).min(width);
    let y1 = ((r.y + r.height).ceil().max(0.0) as u32).min(height);
    [x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)]
}
