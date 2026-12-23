//! Starting an app on every platform.

use super::host::{App, FromFn};
use crate::AureaResult;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use crate::task::after_frame;
use crate::ui::{FrameAsk, Theme, Ui, WidgetId};

#[cfg(any(target_os = "ios", target_os = "android"))]
use super::host::Runner;
#[cfg(any(target_os = "ios", target_os = "android"))]
use std::cell::RefCell;
use std::rc::Rc;

#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(crate) use desktop::current_window;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(crate) use desktop::{command, redraw_here};

#[cfg(target_os = "android")]
use crate::android;
#[cfg(target_os = "ios")]
use crate::ios;

/// Runs `app`, whichever platform this is: a desktop window as [`App::options`] asks, or the iOS
/// or Android host. Call it from `main`, or from `aurea_main` on a phone.
///
/// With the `zengpu` feature it draws on the GPU, and on the CPU when no GPU device opens.
///
/// Returns when the last desktop window closes; Android's returns at once as its Activity drives
/// the frames, and iOS's doesn't return.
///
/// ```no_run
/// use aurea::Rect;
/// use aurea::app::{App, WindowOptions};
/// use aurea::ui::{Align, Ui};
///
/// struct Hello;
///
/// impl App for Hello {
///     fn draw(&mut self, ui: &mut Ui<'_>, area: Rect) -> aurea::AureaResult<()> {
///         let fonts = ui.fonts();
///         let color = ui.theme.palette.text;
///         ui.text("Hello", area, &fonts.text, color, Align::Center)
///     }
///
///     fn options(&self) -> WindowOptions {
///         WindowOptions::new().title("Hello").size((400, 300))
///     }
/// }
///
/// fn main() -> aurea::AureaResult<()> {
///     aurea::app::run(Hello)
/// }
/// ```
///
/// # Errors
///
/// On the desktop, what creating the window or canvas reports and what [`App::start`] returns.
pub fn run<Id: WidgetId + 'static, A: App<Id>>(app: A) -> AureaResult<()> {
    #[cfg(target_os = "ios")]
    {
        let options = app.options();
        if options.cpu_only {
            ios::use_gpu(false);
        }
        ios::run_hosted(Rc::new(RefCell::new(Runner::new(app))), options.theme);
    }
    #[cfg(target_os = "android")]
    {
        let options = app.options();
        if options.cpu_only {
            android::use_gpu(false);
        }
        android::run_hosted(Rc::new(RefCell::new(Runner::new(app))), options.theme);
        Ok(())
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    desktop::run(app)
}

/// Opens a further window for `app`, kept until it closes. Call it on the UI thread, from any
/// hook, [`App::draw`] included: the window opens after the frame in hand. A failure is logged. A
/// phone has one window, so there the call is logged and `app` dropped.
///
/// The new window reaches its own [`WindowProxy`](crate::window::WindowProxy) through
/// [`Context::window`](super::Context::window) in [`App::start`].
///
/// ```no_run
/// use aurea::app::{self, App};
/// use aurea::ui::{Button, Ui};
/// use aurea::{AureaResult, Rect};
///
/// struct About;
///
/// impl App for About {
///     fn draw(&mut self, _: &mut Ui<'_>, _: Rect) -> AureaResult<()> {
///         Ok(())
///     }
/// }
///
/// struct Main;
///
/// impl App for Main {
///     fn draw(&mut self, ui: &mut Ui<'_>, _: Rect) -> AureaResult<()> {
///         if Button::new("About").show(ui, 1, Rect::new(8.0, 8.0, 80.0, 32.0))?.clicked {
///             app::open(About);
///         }
///         Ok(())
///     }
/// }
/// ```
pub fn open<Id: WidgetId + 'static, A: App<Id>>(app: A) {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        drop(app);
        log::warn!("app: a phone has one window, so `open` does nothing");
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    after_frame(move || {
        if let Err(e) = desktop::open(app) {
            log::warn!("app: a window did not open: {e}");
        }
    });
}

/// Closes the window of the app that calls it, from [`App::draw`] or any hook but
/// [`App::start`], once the frame in hand is done. It closes even while it asks before closing. A
/// phone's app stays open, so there the call is logged.
///
/// ```no_run
/// use aurea::app::{self, App};
/// use aurea::ui::{Button, Ui};
/// use aurea::{AureaResult, Rect};
///
/// struct Main;
///
/// impl App for Main {
///     fn draw(&mut self, ui: &mut Ui<'_>, _: Rect) -> AureaResult<()> {
///         if Button::new("Quit").show(ui, 1, Rect::new(8.0, 8.0, 80.0, 32.0))?.clicked {
///             app::close();
///         }
///         Ok(())
///     }
/// }
/// ```
pub fn close() {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    log::warn!("app: a phone's app stays open, so `close` does nothing");
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let Some(window) = current_window().map(|window| Rc::downgrade(&window)) else {
            log::warn!("app: `close` was called outside an app's frame or hook");
            return;
        };
        after_frame(move || {
            if let Some(window) = window.upgrade() {
                window.close();
            }
        });
    }
}

/// [`run`] for a draw closure, given the area's width and height. It ends with `Ok(())`, or with a
/// [`FrameAsk`] such as `Ok(FrameAsk::new().animate(true))` for another frame. An app is usually a
/// struct with [`App`] instead.
///
/// # Errors
///
/// As [`run`].
pub fn run_with<R: Into<FrameAsk>>(
    theme: Theme,
    app: impl FnMut(&mut Ui<'_, u64>, f32, f32) -> AureaResult<R> + 'static,
) -> AureaResult<()> {
    run(FromFn::new(theme, app))
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod desktop {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::{Rc, Weak};

    use super::super::host::{
        App, Call, Context, Hosted, Pending, Reply, Runner, WindowOptions, WindowRef,
    };
    use crate::elements::{Axis, Container, Stack};
    use crate::render::{
        Canvas, CanvasId, DrawingContext, RendererBackend, request_canvas_redraw,
        request_canvas_redraw_at,
    };
    use crate::task::after_frame;
    use crate::ui::{Theme, WidgetId};
    use crate::window::{CloseAnswer, TitleBar, WindowId};
    use crate::{AureaResult, Rect, Window, WindowEvent};

    /// What a window's callbacks share. It holds neither the window nor the canvas, which hold it.
    struct Live {
        app: RefCell<Box<dyn Hosted>>,
        theme: RefCell<Theme>,
        window: RefCell<Weak<Window>>,
        /// A frame was drawn and `after_frame` has not run for it.
        drawn: Cell<bool>,
        /// A frame was asked for while a hook ran.
        missed: Cell<bool>,
        /// Hooks that came up while another ran, as under a modal dialog it opened.
        pending: RefCell<VecDeque<Pending>>,
    }

    thread_local! {
        /// The open windows' apps, oldest first.
        static APPS: RefCell<Vec<(Canvas, Rc<Live>)>> = const { RefCell::new(Vec::new()) };
        static CURRENT: RefCell<Weak<Window>> = const { RefCell::new(Weak::new()) };
    }

    /// The window of the app whose frame or hook is running.
    pub(crate) fn current_window() -> Option<Rc<Window>> {
        CURRENT.with_borrow(Weak::upgrade)
    }

    /// Has every app window draw. UI thread only.
    pub(crate) fn redraw_here() {
        APPS.with_borrow(|apps| {
            for (canvas, _) in apps {
                request_canvas_redraw(canvas.id());
            }
        });
    }

    /// Gives a menu's or tray's pick to the app of the window `from`, or with none to the oldest
    /// one still open. False when no app is to hear it. UI thread only.
    pub(crate) fn command(command: u32, from: Option<WindowId>) -> bool {
        prune();
        let found = APPS.with_borrow(|apps| {
            let windows = apps.iter().map(|(_, live)| {
                let window = live.window.borrow().upgrade()?;
                WindowId::of_handle(window.handle())
            });
            route(windows, from).map(|index| (apps[index].0.clone(), Rc::clone(&apps[index].1)))
        });
        let Some((canvas, live)) = found else {
            return false;
        };
        live.send(&canvas, Pending::Command(command));
        true
    }

    /// Which of `windows`, oldest first and `None` once closed, hears a pick made in `from`.
    fn route<T: PartialEq>(
        windows: impl IntoIterator<Item = Option<T>>,
        from: Option<T>,
    ) -> Option<usize> {
        windows
            .into_iter()
            .position(|window| match (window, &from) {
                (Some(window), Some(from)) => window == *from,
                (window, from) => window.is_some() && from.is_none(),
            })
    }

    /// Drops the apps whose windows are gone.
    fn prune() {
        let dead: Vec<(Canvas, Rc<Live>)> = APPS.with_borrow_mut(|apps| {
            let mut dead = Vec::new();
            apps.retain(|(canvas, live)| {
                let alive = live.window.borrow().strong_count() > 0;
                if !alive {
                    dead.push((canvas.clone(), Rc::clone(live)));
                }
                alive
            });
            dead
        });
        // outside the borrow: an app's `drop` may call back in
        drop(dead);
    }

    fn report(result: AureaResult<()>) {
        if let Err(e) = result {
            log::warn!("app: {e}");
        }
    }

    impl Live {
        /// Runs a hook with a [`Context`], then what it asked for. `None` while another hook or
        /// a frame runs.
        fn hook(&self, canvas: &Canvas, call: Call<'_>) -> Option<CloseAnswer> {
            let window = self.window.borrow().upgrade()?;
            let mut app = self.app.try_borrow_mut().ok()?;
            let outer = CURRENT.replace(Rc::downgrade(&window));
            let cx = Context::new(WindowRef::Running(&window), Some(canvas));
            let Reply {
                result,
                close,
                theme,
                redraw,
            } = app.hook(call, cx);
            drop(app);
            CURRENT.set(outer);
            report(result);
            if let Some(theme) = theme {
                *self.theme.borrow_mut() = theme;
            }
            let resized = matches!(call, Call::Event(WindowEvent::Resized { .. }));
            if self.missed.take() | redraw | resized {
                request_canvas_redraw(canvas.id());
            }
            Some(close)
        }

        /// Gives `event` to the UI state, then to the app. It is copied only when it has to wait.
        fn event(&self, canvas: &Canvas, event: &WindowEvent) {
            let waiting = !self.pending.borrow().is_empty();
            if waiting || self.hook(canvas, Call::Event(event)).is_none() {
                self.pending
                    .borrow_mut()
                    .push_back(Pending::Event(event.clone()));
            }
            self.drain(canvas);
        }

        /// Runs `hook` after what waits already, now if the app is free.
        fn send(&self, canvas: &Canvas, hook: Pending) {
            self.pending.borrow_mut().push_back(hook);
            self.drain(canvas);
        }

        fn drain(&self, canvas: &Canvas) {
            loop {
                if self.app.try_borrow_mut().is_err() || self.window.borrow().strong_count() == 0 {
                    return;
                }
                let Some(next) = self.pending.borrow_mut().pop_front() else {
                    return;
                };
                self.hook(canvas, next.call());
            }
        }

        fn frame(&self, ctx: &mut dyn DrawingContext, canvas: CanvasId) -> AureaResult<()> {
            let Ok(mut app) = self.app.try_borrow_mut() else {
                self.missed.set(true);
                return Ok(());
            };
            let outer = CURRENT.replace(self.window.borrow().clone());
            let drawn = (|| {
                let theme = self.theme.borrow();
                ctx.clear(theme.palette.background)?;
                #[allow(clippy::cast_precision_loss)]
                let area = Rect::new(0.0, 0.0, ctx.width() as f32, ctx.height() as f32);
                app.draw(ctx, &theme, area)
            })();
            CURRENT.set(outer);
            drawn?;
            let state = app.state();
            if let Some(window) = self.window.borrow().upgrade() {
                state.sync_window(&window);
            }
            if state.wants_frame() {
                request_canvas_redraw(canvas);
            } else if let Some(at) = state.next_frame_at() {
                request_canvas_redraw_at(canvas, at);
            }
            if !self.drawn.replace(true) {
                after_frame(after_frames);
            }
            Ok(())
        }
    }

    fn entry(index: usize) -> Option<(Canvas, Rc<Live>)> {
        APPS.with_borrow(|apps| {
            apps.get(index)
                .map(|(canvas, live)| (canvas.clone(), Rc::clone(live)))
        })
    }

    fn after_frames() {
        prune();
        let mut index = 0;
        // by index, as a hook may open a window
        while let Some((canvas, live)) = entry(index) {
            if live.drawn.take() {
                live.send(&canvas, Pending::AfterFrame);
            }
            index += 1;
        }
    }

    /// Makes the window, runs `start` and shows it.
    fn build(
        app: Box<dyn Hosted>,
        options: WindowOptions,
    ) -> AureaResult<(Rc<Window>, Canvas, Rc<Live>)> {
        prune();
        let title = options
            .title
            .unwrap_or_else(|| super::super::identity().name.to_owned());
        let size = options.size;
        let mut window = Window::new(&title, size)?;
        if let Some(min) = options.min_size {
            window.set_min_size(min)?;
        }
        if options.title_bar != TitleBar::System {
            window.set_title_bar(options.title_bar)?;
            // the content got the bar's room on top of the size asked for
            if window.size().height > size.height {
                window.set_size(size);
            }
        }
        if let Some(icon) = &options.icon {
            window.set_icon(icon)?;
        }
        let canvas = if options.cpu_only {
            Canvas::new(size, RendererBackend::Cpu)?
        } else {
            Canvas::new_preferring_gpu(size)?
        };
        let live = Rc::new(Live {
            app: RefCell::new(app),
            theme: RefCell::new(options.theme),
            window: RefCell::default(),
            drawn: Cell::new(false),
            missed: Cell::new(false),
            pending: RefCell::default(),
        });
        let drawn = Rc::clone(&live);
        let id = canvas.id();
        canvas.set_draw_callback(move |ctx| drawn.frame(ctx, id))?;
        let mut layout = Stack::new(Axis::Column)?;
        layout.set_padding(0)?;
        layout.add_weighted(canvas.clone(), 1.0)?;
        window.set_content(layout)?;

        let cx = Context::new(WindowRef::Setup(&mut window), Some(&canvas));
        let reply = live.app.borrow_mut().hook(Call::Start, cx);
        reply.result?;
        if let Some(theme) = reply.theme {
            *live.theme.borrow_mut() = theme;
        }

        let window = Rc::new(window);
        *live.window.borrow_mut() = Rc::downgrade(&window);
        APPS.with_borrow_mut(|apps| apps.push((canvas.clone(), Rc::clone(&live))));
        let heard = Rc::clone(&live);
        let seen = canvas.clone();
        window.on_event(move |event| heard.event(&seen, event));
        if options.ask_before_close {
            let asked = Rc::clone(&live);
            let seen = canvas.clone();
            window.on_close_request(move || {
                let answer = asked.hook(&seen, Call::CloseRequested);
                asked.drain(&seen);
                answer.unwrap_or(CloseAnswer::Keep)
            });
        }
        window.show();
        Ok((window, canvas, live))
    }

    pub(super) fn run<Id: WidgetId + 'static, A: App<Id>>(app: A) -> AureaResult<()> {
        let options = app.options();
        let (window, canvas, live) = build(Box::new(Runner::new(app)), options)?;
        let result = window.run();
        drop((window, canvas, live));
        prune();
        result
    }

    /// A further window, kept until it closes.
    pub(super) fn open<Id: WidgetId + 'static, A: App<Id>>(app: A) -> AureaResult<()> {
        let options = app.options();
        let (window, ..) = build(Box::new(Runner::new(app)), options)?;
        window.keep_open();
        Ok(())
    }

    #[cfg(test)]
    mod routing {
        use super::route;

        #[test]
        fn a_pick_goes_to_its_window_or_the_oldest_open_one() {
            let windows = [None, Some(2), Some(3)];
            assert_eq!(route(windows, Some(3)), Some(2));
            assert_eq!(route(windows, Some(2)), Some(1));
            assert_eq!(route(windows, None), Some(1), "a tray's");
            assert_eq!(route(windows, Some(9)), None, "not an app's window");
            assert_eq!(route([None::<u8>], None), None);
        }
    }

    #[cfg(all(test, windows, feature = "menu"))]
    mod tests {
        use super::super::super::host::{App, Context};
        use super::super::{close, open};
        use crate::menu::{self, MenuEntry};
        use crate::registry::menu::invoke_menu_callback;
        use crate::ui::Ui;
        use crate::{AureaResult, Rect};
        use std::cell::RefCell;
        use std::process;
        use std::rc::Rc;
        use std::sync::mpsc::{self, RecvTimeoutError};
        use std::thread;
        use std::time::Duration;

        /// Both windows' menu items, and what each app heard.
        #[derive(Default)]
        struct Seen {
            items: [Option<u32>; 2],
            heard: [Vec<u32>; 2],
        }

        /// Once both are up, window 0 picks in both, the newer one first.
        struct Picker {
            own: usize,
            seen: Rc<RefCell<Seen>>,
        }

        impl Picker {
            fn is_done(&self) -> bool {
                self.seen
                    .borrow()
                    .heard
                    .iter()
                    .all(|heard| !heard.is_empty())
            }
        }

        impl App for Picker {
            fn start(&mut self, cx: &mut Context<'_>) -> AureaResult<()> {
                let mut file = cx.menu_bar()?.add_submenu("File")?;
                let command = if self.own == 0 { 10 } else { 11 };
                let item = file.add(MenuEntry::new("Go", command))?.id();
                self.seen.borrow_mut().items[self.own] = Some(item);
                Ok(())
            }

            fn draw(&mut self, _: &mut Ui<'_>, _: Rect) -> AureaResult<()> {
                if self.own == 1 && self.is_done() {
                    close();
                }
                Ok(())
            }

            fn command(&mut self, command: u32, _: &mut Context<'_>) -> AureaResult<()> {
                self.seen.borrow_mut().heard[self.own].push(command);
                Ok(())
            }

            fn after_frame(&mut self, cx: &mut Context<'_>) -> AureaResult<()> {
                if self.own == 0 && self.is_done() {
                    return cx.close();
                }
                let items = self.seen.borrow().items;
                if let (0, [Some(first), Some(second)]) = (self.own, items) {
                    self.seen.borrow_mut().items = [None, None];
                    invoke_menu_callback(second);
                    invoke_menu_callback(first);
                    // its own pick waits, as this hook is running
                    assert!(self.seen.borrow().heard[0].is_empty());
                }
                cx.redraw();
                Ok(())
            }
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn each_of_two_windows_hears_its_own_picks() -> AureaResult<()> {
            let (done, watched) = mpsc::channel::<()>();
            thread::spawn(move || {
                if watched.recv_timeout(Duration::from_secs(30)) == Err(RecvTimeoutError::Timeout) {
                    eprintln!("the app never closed");
                    process::exit(1);
                }
            });
            let seen = Rc::<RefCell<Seen>>::default();
            open(Picker {
                own: 1,
                seen: Rc::clone(&seen),
            });
            super::run(Picker {
                own: 0,
                seen: Rc::clone(&seen),
            })?;
            drop(done);
            assert_eq!(seen.borrow().heard, [vec![10], vec![11]]);
            assert_eq!(menu::picked(), None);
            Ok(())
        }
    }
}
