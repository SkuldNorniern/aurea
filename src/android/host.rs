//! One Aurea UI on an Android `SurfaceView`: frames drawn on the GPU when built with `zengpu`,
//! otherwise on the CPU and posted to its window; fingers and the pen fed in as the pointer.

use crate::appearance;
use crate::locale::{self};
use log::Level;
use std::cell::RefCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::rc::Rc;
#[cfg(feature = "zengpu")]
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use super::window::NativeWindow;
use crate::app::{Call, Context, HostState, Hosted, Pending, Waiting, apply_on_phone};
use crate::ffi::callbacks::event_time;
#[cfg(feature = "zengpu")]
use crate::gpu_ready;
use crate::input::keyboard::{KeyboardFocus, set_keyboard_connected};
use crate::input::touch::Touches;
use crate::input::{drop, gamepad, ime, pen, text};
use crate::platform::{trim_memory, wheel_line_pixels};
use crate::render::{CpuRasterizer, Renderer, SurfaceInfo};
use crate::screen::{self, Screen};
use crate::ui::Theme;
use crate::wake::wake_at;
use crate::window::{MouseButtons, PointerKind, ScrollEvent};
use crate::window::{PenPhase, PenSample, PenTapAction, PenTool};
use crate::{AureaResult, KeyCode, Modifiers, MouseButton, Point, Rect, WindowEvent};
use aurea_render::FrameOutcome;
#[cfg(feature = "zengpu")]
use aurea_render::{ZenGpuContext, ZenGpuRenderer};

#[cfg(feature = "zengpu")]
use crate::platform::{handles::NativeWindowHandle, zengpu::window_handles};

/// The app and its widget state.
type App = Rc<RefCell<dyn Hosted>>;

struct Host {
    app: Option<App>,
    /// Whether [`App::start`](crate::app::App::start) ran.
    started: bool,
    theme: Theme,
    window: Option<NativeWindow>,
    raster: CpuRasterizer,
    #[cfg(feature = "zengpu")]
    gpu: Gpu,
    scale: f32,
    logical: (u32, u32),
    /// System bar insets in buffer pixels; they can arrive before the surface and its scale.
    insets: [f32; 4],
    shape: Shape,
    touches: Touches,
    keyboard: KeyboardFocus,
    /// The pen stroke `PenPredicted` points are made from.
    pen_predictor: pen::Predictor,
}

/// The screen past its insets, in buffer pixels, as the Activity last said.
#[derive(Default)]
struct Shape {
    gestures: [f32; 4],
    corners: [f32; 4],
    cutouts: Vec<f32>,
}

/// Hears every event the host feeds the UI.
pub(super) type Listener = Box<dyn FnMut(&WindowEvent)>;

/// The scale, then the logical insets left, top, right and bottom, as f32 bits, for any thread.
static SCREEN: [AtomicU32; 5] = [
    AtomicU32::new(0x3F80_0000),
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
];
/// A theme to switch to from the next frame, from any thread.
static NEXT_THEME: Mutex<Option<Theme>> = Mutex::new(None);
/// Whether the app wants the GPU, when built with `zengpu`.
pub(super) static GPU_WANTED: AtomicBool = AtomicBool::new(true);
/// Whether the last pointer reading came from a pen.
pub(super) static POINTER_PENCIL: AtomicBool = AtomicBool::new(false);

/// The GPU renderer for the current window, and the device it shares across windows.
#[cfg(feature = "zengpu")]
#[derive(Default)]
struct Gpu {
    context: Option<Arc<ZenGpuContext>>,
    renderer: Option<ZenGpuRenderer>,
    /// A GPU step failed; frames stay on the CPU from then on.
    failed: bool,
}

#[cfg(feature = "zengpu")]
impl Gpu {
    /// A renderer on `window`, or `None` to draw on the CPU.
    fn attach(&mut self, window: &NativeWindow, info: &SurfaceInfo) -> Option<ZenGpuRenderer> {
        if self.failed || !GPU_WANTED.load(Ordering::Relaxed) {
            return None;
        }
        let native = NativeWindowHandle::Android {
            native_window: window.raw(),
        };
        let made = (|| {
            let handles = window_handles(&native)?;
            let context = match &self.context {
                Some(context) => Arc::clone(context),
                None => {
                    let made = Arc::new(ZenGpuContext::new()?);
                    gpu_ready::made(&made);
                    Arc::clone(self.context.insert(made))
                }
            };
            let mut renderer = ZenGpuRenderer::with_context(
                &handles,
                context,
                (info.width, info.height),
                info.scale_factor,
            )?;
            renderer.configure(info.clone())?;
            log::info!("android: drawing with the gpu");
            AureaResult::Ok(renderer)
        })();
        made.inspect_err(|e| {
            log::warn!("android gpu, drawing on the cpu: {e}");
            self.failed = true;
        })
        .ok()
    }
}

impl Host {
    /// Left, top, right, bottom insets in logical pixels.
    fn logical_insets(&self) -> [f32; 4] {
        self.insets.map(|v| v / self.scale)
    }

    /// Publishes the scale and insets for [`scale`] and [`safe_area`], and the screen's shape.
    fn publish(&self) {
        let [left, top, right, bottom] = self.logical_insets();
        for (slot, v) in SCREEN.iter().zip([self.scale, left, top, right, bottom]) {
            slot.store(v.to_bits(), Ordering::Relaxed);
        }
        screen::set(Screen::from_pixels(
            self.scale,
            self.insets,
            self.shape.gestures,
            self.shape.corners,
            &self.shape.cutouts,
        ));
    }

    /// A point in buffer pixels as logical pixels from the safe area's top left.
    fn logical(&self, x: f32, y: f32) -> Point {
        let [left, top, ..] = self.logical_insets();
        Point::new(x / self.scale - left, y / self.scale - top)
    }
}

/// The screen's pixels per logical pixel.
pub(super) fn scale() -> f32 {
    f32::from_bits(SCREEN[0].load(Ordering::Relaxed))
}

/// The safe area's insets in logical pixels.
pub(super) fn safe_area() -> [f32; 4] {
    [1, 2, 3, 4].map(|i| f32::from_bits(SCREEN[i].load(Ordering::Relaxed)))
}

/// The GPU the host draws with, once it has one.
#[cfg(feature = "zengpu")]
pub(super) fn gpu_context() -> Option<Arc<ZenGpuContext>> {
    gpu_ready::current()
}

thread_local! {
    static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
    static WAITING: Waiting = const { Waiting::new() };
    static BACK: RefCell<Option<Box<dyn FnMut() -> bool>>> = const { RefCell::new(None) };
    static LAST_FRAME: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    static HOST: RefCell<Host> = RefCell::new(Host {
        app: None,
        started: false,
        theme: Theme::dark(),
        window: None,
        raster: CpuRasterizer::with_size((1, 1)),
        #[cfg(feature = "zengpu")]
        gpu: Gpu::default(),
        scale: 1.0,
        logical: (1, 1),
        insets: [0.0; 4],
        shape: Shape::default(),
        touches: Touches::new(),
        keyboard: KeyboardFocus::default(),
        pen_predictor: pen::Predictor::default(),
    });
}

pub(super) fn add_listener(listener: Listener) {
    LISTENERS.with_borrow_mut(|all| all.push(listener));
}

/// Feeds `events` to the UI and the app, then to the app's listeners.
fn feed(events: &[WindowEvent]) {
    if events.is_empty() {
        return;
    }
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
        log::warn!("android app: {e}");
    }
    apply_on_phone(reply.theme, reply.redraw);
    true
}

/// Runs `hook` after what waits already.
fn send(hook: Pending) {
    WAITING.with(|waiting| waiting.send(hook, run_hook));
}

/// The app's lifecycle: focus and the background.
pub(super) fn lifecycle(state: i32) {
    if state == 4 {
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
        _ => return,
    };
    feed(&[event]);
    if state == 2 {
        feed(&[WindowEvent::Suspending { time_left: None }]);
    }
    if state == 0 && locale::changed() {
        feed(&[WindowEvent::LocaleChanged]);
    }
    if state == 0 {
        appearance_moved();
    }
}

/// Tells the app when the system went dark or light since it last looked.
fn appearance_moved() {
    if let Some(dark) = appearance::dark_changed() {
        feed(&[WindowEvent::ThemeChanged { dark }]);
        super::request_frame();
    }
}

/// Heat or battery saving moved.
pub(super) fn device_changed() {
    feed(&[WindowEvent::DeviceChanged]);
    super::request_frame();
}

/// A pen's side button clicked while it hovers.
pub(super) fn pen_tap() {
    if let Some(event) = pen::tap(false, PenTapAction::default()) {
        feed(&[event]);
    }
}

/// Android's `TRIM_MEMORY_RUNNING_LOW`, the first level that asks for trimming. Lower ones are
/// ignored.
const TRIM_MEMORY_RUNNING_LOW: i32 = 10;

/// Frees caches and tells the app, as [`WindowEvent::MemoryWarning`], once Android reports memory
/// low or the app in the background.
pub(super) fn memory_low(level: i32) {
    if level < TRIM_MEMORY_RUNNING_LOW {
        return;
    }
    HOST.with_borrow_mut(|host| {
        host.raster.trim_memory();
        #[cfg(feature = "zengpu")]
        if let Some(gpu) = &mut host.gpu.renderer {
            gpu.trim_memory();
        }
    });
    trim_memory();
    feed(&[WindowEvent::MemoryWarning]);
}

/// Binds TalkBack to the surface view the Activity made, replacing any bridge for an old one.
#[cfg(feature = "accessibility")]
pub(super) fn accessibility_view_changed() {
    let canvas = super::canvas_id();
    if let Some(app) = app()
        && let Ok(mut app) = app.try_borrow_mut()
        && let Err(e) = app.state().bind_accessibility(canvas)
    {
        log::warn!("android accessibility: {e}");
    }
}

pub(super) fn set_app(app: App, theme: Theme) {
    HOST.with_borrow_mut(|host| {
        host.app = Some(app);
        host.started = false;
        host.theme = theme;
    });
    #[cfg(feature = "accessibility")]
    accessibility_view_changed();
}

pub(super) fn set_theme(theme: Theme) {
    if let Ok(mut next) = NEXT_THEME.lock() {
        *next = Some(theme);
    }
    super::request_frame();
}

/// `surface` is the raw JNI env and `Surface`.
pub(super) fn surface_changed(
    surface: (*mut c_void, *mut c_void),
    width: u32,
    height: u32,
    scale: f32,
) {
    HOST.with_borrow_mut(|host| {
        #[cfg(feature = "zengpu")]
        {
            host.gpu.renderer = None;
        }
        host.window = None;
        host.window = NativeWindow::from_surface(surface, width, height);
        host.scale = scale.max(1.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let logical = |px: u32| (f64::from(px) / f64::from(host.scale)).ceil() as u32;
        host.logical = (logical(width).max(1), logical(height).max(1));
        host.publish();
        let info = SurfaceInfo::with_size((host.logical.0, host.logical.1), host.scale)
            .pixels((width, height));
        #[cfg(feature = "zengpu")]
        if let Some(window) = &host.window {
            host.gpu.renderer = host.gpu.attach(window, &info);
            if host.gpu.renderer.is_some() {
                return;
            }
        }
        if let Err(e) = host.raster.configure(info) {
            log::warn!("android surface: {e}");
        }
    });
}

pub(super) fn set_insets(left: f32, top: f32, right: f32, bottom: f32) {
    HOST.with_borrow_mut(|host| {
        host.insets = [left, top, right, bottom].map(|v| v.max(0.0));
        host.publish();
    });
}

/// The screen's shape in device pixels: four gesture insets, four corner radii, then the cutouts
/// as x, y, width and height.
pub(super) fn set_shape(values: &[f32]) {
    let Some((head, cutouts)) = values.split_at_checked(8) else {
        return;
    };
    HOST.with_borrow_mut(|host| {
        host.shape.gestures.copy_from_slice(&head[..4]);
        host.shape.corners.copy_from_slice(&head[4..]);
        host.shape.cutouts.clear();
        host.shape.cutouts.extend_from_slice(cutouts);
        host.publish();
    });
}

pub(super) fn light_theme() -> bool {
    HOST.with_borrow(|host| {
        let c = host.theme.palette.background;
        u32::from(c.r) * 299 + u32::from(c.g) * 587 + u32::from(c.b) * 114 > 128_000
    })
}

pub(super) fn surface_destroyed() {
    HOST.with_borrow_mut(|host| {
        #[cfg(feature = "zengpu")]
        {
            host.gpu.renderer = None;
        }
        host.window = None;
        // drop the CPU frame too; surface_changed re-sizes it.
        host.raster = CpuRasterizer::with_size((1, 1));
    });
}

/// Feeds [`WindowEvent::OpenRequested`] to the UI and the app's listeners.
pub(super) fn open_requested() {
    feed(&[WindowEvent::OpenRequested]);
    super::request_frame();
}

/// A hardware keyboard came or went.
pub(super) fn hard_keyboard(connected: bool) {
    if set_keyboard_connected(connected) {
        feed(&[WindowEvent::KeyboardConnected { connected }]);
        super::request_frame();
    }
}

/// The back gesture or button. An open popup closes first, as Escape does, then the app's handler
/// from `on_back` gets it; true when something took it.
pub(super) fn back() -> bool {
    let popup = app().is_some_and(|app| {
        app.try_borrow_mut()
            .is_ok_and(|mut app| app.state().popup_open())
    });
    if popup {
        for pressed in [true, false] {
            feed(&[WindowEvent::KeyInput {
                key: KeyCode::Escape,
                pressed,
                modifiers: Modifiers::default(),
            }]);
        }
        super::request_frame();
        return true;
    }
    // taken out while it runs, so it can set another.
    let Some(mut handler) = BACK.take() else {
        return false;
    };
    let taken = handler();
    BACK.with_borrow_mut(|slot| {
        slot.get_or_insert(handler);
    });
    super::request_frame();
    taken
}

pub(super) fn set_back(handler: Box<dyn FnMut() -> bool>) {
    BACK.set(Some(handler));
}

/// A key from the keyboard, as Android's key code and meta state.
pub(super) fn key(code: i32, pressed: bool, meta: i32) {
    let key = key_code(code);
    if matches!(key, KeyCode::Unknown(_)) {
        return;
    }
    feed(&[WindowEvent::KeyInput {
        key,
        pressed,
        modifiers: modifiers(meta),
    }]);
}

/// Text the keyboard typed.
pub(super) fn text(text: String) {
    if let Some(event) = text::typed(text) {
        feed(&[event]);
    }
}

/// What an input method is still composing; empty when it is done or called off.
pub(super) fn preedit(text: String, cursor: i32) {
    if let Some(event) = ime::composing(text, cursor) {
        feed(&[event]);
    }
}

/// Android's `KeyEvent` meta state as modifiers.
fn modifiers(meta: i32) -> Modifiers {
    Modifiers {
        shift: meta & 0x1 != 0,
        alt: meta & 0x2 != 0,
        ctrl: meta & 0x1000 != 0,
        meta: meta & 0x1_0000 != 0,
    }
}

/// Android's `KeyEvent` key codes as Aurea's.
fn key_code(code: i32) -> KeyCode {
    let raw = match code {
        // letters, then digits, as Aurea's raw codes number them
        29..=54 => code - 29,
        7..=16 => code - 7 + 26,
        62 => 36,
        66 | 160 => 37,
        111 => 38,
        61 => 39,
        67 => 40,
        112 => 41,
        124 => 42,
        122 => 43,
        123 => 44,
        92 => 45,
        93 => 46,
        19 => 47,
        20 => 48,
        21 => 49,
        22 => 50,
        131..=142 => code - 131 + 51,
        59 | 60 => 63,
        113 | 114 => 64,
        57 | 58 => 65,
        117 | 118 => 66,
        69 => 67,
        70 => 68,
        71 => 69,
        72 => 70,
        73 => 71,
        74 => 72,
        75 => 73,
        68 => 74,
        55 => 75,
        56 => 76,
        76 => 77,
        115 => 78,
        _ => return KeyCode::Unknown(u32::try_from(code).unwrap_or(u32::MAX)),
    };
    KeyCode::from_raw(u32::try_from(raw).unwrap_or(u32::MAX))
}

/// Android's `MotionEvent` tool types.
const TOOL_STYLUS: i32 = 2;
const TOOL_ERASER: i32 = 4;

/// Where a reading falls, as `AureaActivity` sends it.
const HOVER: i32 = 4;
const EXIT: i32 = 5;

/// One pointer reading from `AureaActivity`, at `x`, `y` buffer pixels. Fingers go through
/// [`Touches`], so two fingers scroll, pinch and twist; a pen is also a [`WindowEvent::Pen`]
/// with its pressure and lean, and presses at once.
#[allow(clippy::too_many_arguments)]
pub(super) fn pointer(
    phase: i32,
    id: i32,
    tool: i32,
    (x, y): (f32, f32),
    pressure: f32,
    (tilt, orientation): (f32, f32),
    barrel: bool,
    age: f64,
) {
    let pen = tool == TOOL_STYLUS || tool == TOOL_ERASER;
    POINTER_PENCIL.store(pen, Ordering::Relaxed);
    let at = HOST.with_borrow_mut(|host| host.logical(x, y));
    let mut events = Vec::new();
    if pen {
        let lean = (tilt, orientation);
        let sample = pen_sample(phase, tool, at, pressure, lean, barrel, age);
        events.extend(pen::sample(sample));
        HOST.with_borrow_mut(|host| pen::predict(&mut host.pen_predictor, &mut events));
    }
    match phase {
        // a pen above the screen moves the pointer without pressing.
        HOVER => events.extend(pen::hover(at, age)),
        EXIT => events.push(WindowEvent::MouseExited),
        _ => {}
    }
    events.extend(touch_events(phase, id, at, pen));
    feed(&events);
}

/// Files dropped at `x`, `y` buffer pixels.
pub(super) fn dropped(paths: Vec<PathBuf>, (x, y): (f32, f32)) {
    let at = HOST.with_borrow_mut(|host| host.logical(x, y));
    if let Some(event) = drop::files_dropped(paths, f64::from(at.x), f64::from(at.y)) {
        feed(&[event]);
        super::request_frame();
    }
}

/// What a mouse did, as `AureaActivity` sends it.
const MOUSE_MOVE: i32 = 0;
const MOUSE_PRESS: i32 = 1;
const MOUSE_RELEASE: i32 = 2;

/// A mouse, apart from fingers: `action` is one of the `MOUSE_*` codes, at `x`, `y` buffer
/// pixels, with `button` the `MotionEvent.BUTTON_*` bit pressed or released, `held` the bits down
/// and `meta` the `KeyEvent` meta state. Anything else is the pointer leaving.
pub(super) fn mouse(action: i32, (x, y): (f32, f32), button: i32, held: i32, meta: i32) {
    POINTER_PENCIL.store(false, Ordering::Relaxed);
    let at = HOST.with_borrow_mut(|host| host.logical(x, y));
    let (x, y) = (f64::from(at.x), f64::from(at.y));
    let modifiers = modifiers(meta);
    let event = match action {
        MOUSE_MOVE => WindowEvent::MouseMove {
            x,
            y,
            buttons: mouse_buttons(held),
            modifiers,
            time: Duration::default(),
            pointer: PointerKind::Mouse,
        },
        MOUSE_PRESS | MOUSE_RELEASE => WindowEvent::MouseButton {
            button: mouse_button(button),
            pressed: action == MOUSE_PRESS,
            modifiers,
            x,
            y,
            click_count: 1,
            pointer: PointerKind::Mouse,
            time: Duration::default(),
        },
        _ => WindowEvent::MouseExited,
    };
    feed(&[event]);
}

/// A mouse wheel turned by `h` and `v` detents, right and up positive, as Android's scroll axes
/// are, with the pointer at `x`, `y` buffer pixels.
pub(super) fn wheel(h: f32, v: f32, (x, y): (f32, f32), meta: i32) {
    let at = HOST.with_borrow_mut(|host| host.logical(x, y));
    let line = f64::from(wheel_line_pixels());
    let scroll = ScrollEvent::wheel(f64::from(h), f64::from(v), line, modifiers(meta))
        .at(f64::from(at.x), f64::from(at.y));
    feed(&[WindowEvent::Scroll(scroll)]);
}

/// Android's `MotionEvent.BUTTON_*` bits in Aurea's button order: primary, secondary, tertiary,
/// back, forward.
const BUTTON_BITS: [i32; 5] = [0x1, 0x2, 0x4, 0x8, 0x10];

fn mouse_button(bit: i32) -> MouseButton {
    let index = BUTTON_BITS.iter().position(|&b| b == bit).unwrap_or(0);
    MouseButton::from_raw(u8::try_from(index).unwrap_or(0))
}

fn mouse_buttons(held: i32) -> MouseButtons {
    let bits = BUTTON_BITS
        .iter()
        .enumerate()
        .filter(|&(_, &bit)| held & bit != 0)
        .fold(0u32, |all, (i, _)| all | 1 << i);
    MouseButtons::from_bits(bits)
}

/// The events of a finger, or a pen at once, landing or moving at `at`.
fn touch_events(phase: i32, id: i32, at: Point, at_once: bool) -> Vec<WindowEvent> {
    let id = usize::try_from(id).unwrap_or(0);
    HOST.with_borrow_mut(|host| host.touches.native(phase, id, at, at_once, Instant::now()))
        .unwrap_or_default()
}

/// A pen reading as a [`PenSample`]: Android gives the tilt from upright and the direction the pen
/// leans, which become the lean toward the right and toward the user.
fn pen_sample(
    phase: i32,
    tool: i32,
    at: Point,
    pressure: f32,
    (tilt, orientation): (f32, f32),
    barrel: bool,
    age: f64,
) -> PenSample {
    let lean = tilt.clamp(0.0, 1.5).tan();
    PenSample::at(f64::from(at.x), f64::from(at.y))
        .pressure(if phase >= HOVER {
            0.0
        } else {
            pressure.clamp(0.0, 1.0)
        })
        .tilt(
            (lean * orientation.sin()).atan().to_degrees(),
            (-lean * orientation.cos()).atan().to_degrees(),
        )
        .phase(match phase {
            0 => PenPhase::Down,
            1 => PenPhase::Up,
            3 => PenPhase::Cancel,
            2 => PenPhase::Move,
            _ => PenPhase::Hover,
        })
        .tool(if tool == TOOL_ERASER {
            PenTool::Eraser
        } else {
            PenTool::Tip
        })
        .barrel(barrel)
        .time(event_time(age))
}

pub(super) fn frame() -> bool {
    let started = log::log_enabled!(Level::Debug).then(Instant::now);
    if HOST
        .with_borrow_mut(|host| host.app.is_some() && !std::mem::replace(&mut host.started, true))
    {
        send(Pending::Start);
    }
    let more = draw_frame();
    follow_focus();
    send(Pending::AfterFrame);
    if let Some(started) = started {
        // the gap from the last frame's start is the vsync interval while frames keep coming; a
        // work time near or over half of it at 120 Hz means the next frame lands a vsync late.
        let since = LAST_FRAME.replace(Some(started)).map(|last| started - last);
        log::debug!(
            "android frame: work {:.2} ms, since last {} ms",
            started.elapsed().as_secs_f64() * 1e3,
            since.map_or_else(
                || "-".to_owned(),
                |gap| format!("{:.2}", gap.as_secs_f64() * 1e3)
            )
        );
    }
    more
}

/// Raises or lowers the keyboard for what this frame left focused, outside the host's borrow, as
/// the activity may call back.
fn follow_focus() {
    let Some((wanted, caret)) = app().and_then(|app| {
        let mut app = app.try_borrow_mut().ok()?;
        Some(app.state().keyboard_wanted())
    }) else {
        return;
    };
    let ask = HOST.with_borrow_mut(|host| host.keyboard.sync(wanted, caret));
    // frames only run with the Activity up, where neither fails
    if let Some(area) = ask.area {
        let _ = super::set_text_area(area);
    }
    if let Some(show) = ask.show {
        let _ = super::show_keyboard(show);
    }
}

/// A finger held still long enough becomes the mouse.
fn settle_touches() {
    let settled = HOST.with_borrow_mut(|host| host.touches.tick(Instant::now()));
    feed(&settled);
}

/// Whether a finger is waiting to become the mouse, so a frame is wanted soon.
fn touch_waiting(host: &Host) -> bool {
    host.touches.waiting()
}

fn draw_frame() -> bool {
    settle_touches();
    HOST.with_borrow_mut(|host| {
        let insets = host.logical_insets();
        let waiting = touch_waiting(host);
        let Host {
            app: Some(app),
            theme,
            window: Some(window),
            raster,
            logical,
            ..
        } = host
        else {
            return false;
        };
        let Ok(mut app) = app.try_borrow_mut() else {
            return false;
        };
        let app = &mut *app;
        let size = (logical.0 as f32, logical.1 as f32);
        #[cfg(feature = "zengpu")]
        if let Some(gpu) = &mut host.gpu.renderer {
            if let Err(e) = draw(gpu, app, theme, size, insets) {
                log::warn!("android frame: {e}");
                return false;
            }
            return next_frame(theme, app.state(), waiting);
        }
        match draw(raster, app, theme, size, insets) {
            Err(e) => {
                log::warn!("android frame: {e}");
                return false;
            }
            Ok(FrameOutcome::Unchanged) => {}
            Ok(_) => {
                let damage = raster.last_frame_damage();
                let posted = raster
                    .frame_output()
                    .is_some_and(|out| window.post(out.words(), out.width, out.height, damage));
                // the window kept its old picture: paint all of it next time.
                if !posted {
                    raster.set_damage(Some(Rect::new(0.0, 0.0, size.0, size.1)));
                }
            }
        }
        next_frame(theme, app.state(), waiting)
    })
}

/// One frame of the app's UI inside the insets, `size` logical pixels in all.
fn draw(
    renderer: &mut dyn Renderer,
    app: &mut dyn Hosted,
    theme: &Theme,
    (width, height): (f32, f32),
    [left, top, right, bottom]: [f32; 4],
) -> AureaResult<FrameOutcome> {
    let mut ctx = renderer.begin_frame()?;
    ctx.clear(theme.palette.background)?;
    ctx.translate(left, top)?;
    let (width, height) = (
        (width - left - right).max(1.0),
        (height - top - bottom).max(1.0),
    );
    // the UI only has the safe area, and the theme's background fills the rest.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    ctx.set_size(width.floor() as u32, height.floor() as u32);
    app.draw(&mut *ctx, theme, Rect::new(0.0, 0.0, width, height))?;
    drop(ctx);
    renderer.end_frame()
}

/// Takes a pending theme; whether another frame is wanted, as for a finger still `waiting` to
/// become the mouse.
fn next_frame(theme: &mut Theme, state: &dyn HostState, waiting: bool) -> bool {
    if let Some(next) = NEXT_THEME.lock().ok().and_then(|mut next| next.take()) {
        *theme = next;
        return true;
    }
    let more = state.wants_frame() || waiting;
    if !more && let Some(at) = state.next_frame_at() {
        wake_at(at, super::request_frame);
    }
    more
}
