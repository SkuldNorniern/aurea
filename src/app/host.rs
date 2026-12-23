//! The [`App`] trait and what a platform needs to drive one.

use std::fmt;
use std::marker::PhantomData;
use std::time::Instant;
#[cfg(any(target_os = "ios", target_os = "android", test))]
use std::{cell::RefCell, collections::VecDeque};

use crate::input::keymap::Scope;
use crate::menu::MenuBar;
use crate::render::{Canvas, DrawingContext, Image};
use crate::ui::{FrameAsk, Theme, Ui, UiState, WidgetId};
use crate::window::{CloseAnswer, TitleBar};
use crate::{AureaError, AureaResult, Rect, Size, Window, WindowEvent};

#[cfg(target_os = "android")]
use crate::android;
#[cfg(target_os = "ios")]
use crate::ios;
#[cfg(all(
    any(target_os = "ios", target_os = "android"),
    feature = "accessibility"
))]
use crate::render::CanvasId;

#[cfg(not(any(target_os = "ios", target_os = "android")))]
use std::rc::Rc;

/// An app: a struct that draws its UI each frame and hears what happens. [`run`](super::run) runs
/// it on the desktop, iOS and Android.
///
/// Only [`draw`](Self::draw) has to be written. `Id` names the widgets; the default `u32` will do
/// for a small app, and an enum of your own reads better in a larger one.
///
#[cfg_attr(feature = "test-harness", doc = "```")]
#[cfg_attr(not(feature = "test-harness"), doc = "```ignore")]
/// use aurea::Rect;
/// use aurea::app::App;
/// use aurea::ui::harness::Harness;
/// use aurea::ui::{Button, Ui};
///
/// struct Counter {
///     count: u32,
/// }
///
/// impl App for Counter {
///     fn draw(&mut self, ui: &mut Ui<'_>, area: Rect) -> aurea::AureaResult<()> {
///         if Button::new("Add").show(ui, 1, Rect::new(10.0, 10.0, 80.0, 32.0))?.clicked {
///             self.count += 1;
///         }
///         Ok(())
///     }
/// }
///
/// // a test drives the app without a window
/// let mut app = Counter { count: 0 };
/// let mut screen = Harness::<u32>::new(200, 100);
/// let area = Rect::new(0.0, 0.0, 200.0, 100.0);
/// screen.frame(|ui| app.draw(ui, area))?;
/// screen.click(20.0, 20.0);
/// screen.frame(|ui| app.draw(ui, area))?;
/// assert_eq!(app.count, 1);
/// # Ok::<(), aurea::AureaError>(())
/// ```
pub trait App<Id: WidgetId = u32>: 'static {
    /// Draws a frame into `area`, in logical pixels: the window's content, or a phone's safe area.
    /// The theme's background is already there. Ask `ui` for more frames with
    /// [`Ui::keep_animating`] or [`Ui::wake_at`].
    fn draw(&mut self, ui: &mut Ui<'_, Id>, area: Rect) -> AureaResult<()>;

    /// The window to open, read once before it does.
    fn options(&self) -> WindowOptions {
        WindowOptions::new()
    }

    /// Called once, when the window is made and before its first frame: menus and other setup.
    /// On the desktop an error here ends [`run`](super::run), or keeps a window of
    /// [`open`](super::open) from opening. On a phone it is logged and the app goes on.
    fn start(&mut self, cx: &mut Context<'_>) -> AureaResult<()> {
        let _ = cx;
        Ok(())
    }

    /// Hears each window event, after the UI took it. Call [`Context::redraw`] if it changes what
    /// is drawn. An error is logged.
    ///
    /// Shortcuts go through a [`Keymap`](crate::input::keymap::Keymap). Tell it whether a text
    /// field has the keyboard, so typing does not set one off:
    ///
    /// ```
    /// use aurea::app::{App, Context};
    /// use aurea::input::keymap::{Chord, Dispatch, Keymap};
    /// use aurea::ui::Ui;
    /// use aurea::{AureaResult, KeyCode, Rect, WindowEvent};
    ///
    /// #[derive(Clone, PartialEq)]
    /// enum Command {
    ///     Save,
    /// }
    ///
    /// struct Editor {
    ///     keys: Keymap<Command>,
    ///     saved: bool,
    /// }
    ///
    /// impl App for Editor {
    ///     fn draw(&mut self, _: &mut Ui<'_>, _: Rect) -> AureaResult<()> {
    ///         Ok(())
    ///     }
    ///
    ///     fn event(&mut self, event: &WindowEvent, cx: &mut Context<'_>) -> AureaResult<()> {
    ///         let typing = cx.is_text_focused();
    ///         if let Dispatch::Action(Command::Save) =
    ///             self.keys.dispatch(event, cx.focus_scopes(), typing)
    ///         {
    ///             self.saved = true;
    ///             cx.redraw();
    ///         }
    ///         Ok(())
    ///     }
    /// }
    ///
    /// let mut keys = Keymap::new();
    /// keys.bind(Chord::command(KeyCode::S), Command::Save);
    /// let editor = Editor { keys, saved: false };
    /// ```
    fn event(&mut self, event: &WindowEvent, cx: &mut Context<'_>) -> AureaResult<()> {
        let _ = (event, cx);
        Ok(())
    }

    /// Hears the command of a [`MenuEntry`](crate::menu::MenuEntry) picked from this window's
    /// menu bar. A tray's picks, and any without a window, come to the oldest app window still
    /// open. A frame follows. An error is logged.
    fn command(&mut self, command: u32, cx: &mut Context<'_>) -> AureaResult<()> {
        let _ = (command, cx);
        Ok(())
    }

    /// Called after each frame, outside it: the place for a call that cannot be made while
    /// drawing. An error is logged.
    fn after_frame(&mut self, cx: &mut Context<'_>) -> AureaResult<()> {
        let _ = cx;
        Ok(())
    }

    /// Answers the person closing the window, when
    /// [`WindowOptions::ask_before_close`] is set. With [`CloseAnswer::Wait`], finish with
    /// [`Window::answer_close`].
    fn close_requested(&mut self, cx: &mut Context<'_>) -> CloseAnswer {
        let _ = cx;
        CloseAnswer::Close
    }
}

/// The window an [`App`] runs in. A phone uses the theme and ignores the rest.
///
/// ```
/// use aurea::app::WindowOptions;
///
/// let options = WindowOptions::new().title("Notes").size((900, 600)).min_size((320, 240));
/// ```
#[derive(Clone, Debug)]
#[must_use]
#[non_exhaustive]
pub struct WindowOptions {
    pub(crate) title: Option<String>,
    pub(crate) size: Size<u32>,
    pub(crate) min_size: Option<Size<u32>>,
    pub(crate) icon: Option<Image>,
    pub(crate) theme: Theme,
    pub(crate) cpu_only: bool,
    pub(crate) title_bar: TitleBar,
    pub(crate) ask_before_close: bool,
}

impl Default for WindowOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowOptions {
    /// 1280 by 800, named from [`identity`](super::identity), in the dark theme, on the GPU when
    /// one opens.
    pub fn new() -> Self {
        Self {
            title: None,
            size: Size::new(1280, 800),
            min_size: None,
            icon: None,
            theme: Theme::dark(),
            cpu_only: false,
            title_bar: TitleBar::System,
            ask_before_close: false,
        }
    }

    /// The title bar's text.
    pub fn title(mut self, title: &str) -> Self {
        self.title = Some(title.to_owned());
        self
    }

    /// The first size, in logical pixels.
    pub fn size(mut self, size: impl Into<Size<u32>>) -> Self {
        self.size = size.into();
        self
    }

    /// The smallest the person can make it, in logical pixels.
    pub fn min_size(mut self, size: impl Into<Size<u32>>) -> Self {
        self.min_size = Some(size.into());
        self
    }

    /// The window's icon.
    pub fn icon(mut self, icon: Image) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The first theme; [`Context::set_theme`] changes it.
    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = theme;
        self
    }

    /// Who draws the title bar: with [`TitleBar::Custom`], show a
    /// [`WindowBar`](crate::ui::WindowBar) at the top. Phones have none.
    pub fn title_bar(mut self, bar: TitleBar) -> Self {
        self.title_bar = bar;
        self
    }

    /// Draws on the CPU, without trying a GPU.
    pub fn cpu_only(mut self) -> Self {
        self.cpu_only = true;
        self
    }

    /// Has [`App::close_requested`] answer a close. It is not the default, since a window that
    /// asks makes Windows hold up a log-off.
    pub fn ask_before_close(mut self) -> Self {
        self.ask_before_close = true;
        self
    }
}

/// What an [`App`] can reach from its hooks: the window, its canvas, where the keyboard is, and
/// the next frame.
pub struct Context<'a> {
    pub(crate) window: WindowRef<'a>,
    pub(crate) canvas: Option<&'a Canvas>,
    text_focused: bool,
    scopes: &'a [Scope],
    consumed: bool,
    #[cfg(target_os = "ios")]
    pub(crate) menu: Option<MenuBar>,
    pub(crate) theme: Option<Theme>,
    pub(crate) redraw: bool,
}

/// The window of a [`Context`]; phones have none.
pub(crate) enum WindowRef<'a> {
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    Setup(&'a mut Window),
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    Running(&'a Rc<Window>),
    None(PhantomData<&'a ()>),
}

impl fmt::Debug for Context<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Context")
            .field("window", &self.window().map(Window::id))
            .field("redraw", &self.redraw)
            .finish_non_exhaustive()
    }
}

impl<'a> Context<'a> {
    pub(crate) fn new(window: WindowRef<'a>, canvas: Option<&'a Canvas>) -> Self {
        Self {
            window,
            canvas,
            text_focused: false,
            scopes: &[],
            consumed: false,
            #[cfg(target_os = "ios")]
            menu: None,
            theme: None,
            redraw: false,
        }
    }

    /// A context with no window, for a test that calls a hook itself.
    ///
    /// ```
    /// use aurea::app::Context;
    ///
    /// let cx = Context::detached();
    /// assert!(cx.window().is_none());
    /// ```
    pub fn detached() -> Context<'static> {
        Context::new(WindowRef::None(PhantomData), None)
    }

    /// The app's window; `None` on a phone.
    pub fn window(&self) -> Option<&Window> {
        match &self.window {
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            WindowRef::Setup(window) => Some(window),
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            WindowRef::Running(window) => Some(window),
            WindowRef::None(_) => None,
        }
    }

    /// The canvas the app draws to; `None` on a phone.
    pub fn canvas(&self) -> Option<&Canvas> {
        self.canvas
    }

    /// Whether a text field has the keyboard.
    pub fn is_text_focused(&self) -> bool {
        self.text_focused
    }

    /// The shortcut scopes of the focused widget, for
    /// [`Keymap::dispatch`](crate::input::keymap::Keymap::dispatch).
    pub fn focus_scopes(&self) -> &[Scope] {
        self.scopes
    }

    /// In [`App::event`], whether the UI used this event, so the app should not act on it too:
    /// a click or scroll on a widget or an open popup. A key counts as used whenever any widget
    /// has focus, so shortcuts are better judged by [`Self::is_text_focused`].
    pub fn is_consumed(&self) -> bool {
        self.consumed
    }

    /// Makes the menu bar, in [`App::start`]: the window's on the desktop, the app's on iOS. Call
    /// it once and add the menus to what it returns. Picks come to [`App::command`].
    ///
    /// # Errors
    ///
    /// [`AureaError::Unsupported`] on Android, without the `menu` feature, and outside `start`.
    pub fn menu_bar(&mut self) -> AureaResult<&mut MenuBar> {
        match &mut self.window {
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            WindowRef::Setup(window) => window.create_menu_bar(),
            #[cfg(target_os = "ios")]
            WindowRef::None(_) => {
                let bar = ios::create_menu_bar()?;
                Ok(self.menu.insert(bar))
            }
            #[cfg(not(target_os = "ios"))]
            _ => Err(AureaError::unsupported("Context::menu_bar")),
        }
    }

    /// Closes the window, even while it asks before closing.
    ///
    /// # Errors
    ///
    /// [`AureaError::Unsupported`] on a phone and in a detached context.
    pub fn close(&mut self) -> AureaResult<()> {
        let window = self
            .window()
            .ok_or_else(|| AureaError::unsupported("Context::close"))?;
        window.close();
        Ok(())
    }

    /// Switches the theme from the next frame.
    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = Some(theme);
        self.redraw = true;
    }

    /// Draws another frame.
    pub fn redraw(&mut self) {
        self.redraw = true;
    }
}

/// The parts of a [`UiState`] a platform uses, whatever the app's id is.
pub(crate) trait HostState {
    fn wants_frame(&self) -> bool;
    fn next_frame_at(&self) -> Option<Instant>;
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    fn sync_window(&mut self, window: &Window);
    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn keyboard_wanted(&self) -> (bool, Option<Rect>);
    #[cfg(target_os = "ios")]
    fn ime_secure(&self) -> bool;
    #[cfg(target_os = "android")]
    fn popup_open(&self) -> bool;
    #[cfg(all(
        any(target_os = "ios", target_os = "android"),
        feature = "accessibility"
    ))]
    fn bind_accessibility(&mut self, canvas: CanvasId) -> AureaResult<()>;
}

impl<Id: WidgetId> HostState for UiState<Id> {
    fn wants_frame(&self) -> bool {
        UiState::wants_frame(self)
    }

    fn next_frame_at(&self) -> Option<Instant> {
        UiState::next_frame_at(self)
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    fn sync_window(&mut self, window: &Window) {
        UiState::sync_window(self, window);
    }

    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn keyboard_wanted(&self) -> (bool, Option<Rect>) {
        (self.wants_keyboard(), self.ime_area())
    }

    #[cfg(target_os = "ios")]
    fn ime_secure(&self) -> bool {
        self.ime_secure
    }

    #[cfg(target_os = "android")]
    fn popup_open(&self) -> bool {
        UiState::is_popup_open(self)
    }

    #[cfg(all(
        any(target_os = "ios", target_os = "android"),
        feature = "accessibility"
    ))]
    fn bind_accessibility(&mut self, canvas: CanvasId) -> AureaResult<()> {
        // TalkBack's view can be made again, so an old bridge goes first
        self.disable_accessibility();
        self.enable_host_accessibility(canvas, "")
    }
}

/// Which hook of an app to run.
#[derive(Clone, Copy)]
pub(crate) enum Call<'e> {
    Start,
    /// The UI takes the event, then the app hears it.
    Event(&'e WindowEvent),
    /// Android has no menu or tray to pick from.
    #[cfg_attr(target_os = "android", allow(dead_code))]
    Command(u32),
    AfterFrame,
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    CloseRequested,
}

/// A hook kept for later, as the app was busy when it came up.
pub(crate) enum Pending {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    Start,
    Event(WindowEvent),
    #[cfg_attr(target_os = "android", allow(dead_code))]
    Command(u32),
    AfterFrame,
}

impl Pending {
    pub(crate) fn call(&self) -> Call<'_> {
        match self {
            #[cfg(any(target_os = "ios", target_os = "android"))]
            Self::Start => Call::Start,
            Self::Event(event) => Call::Event(event),
            Self::Command(command) => Call::Command(*command),
            Self::AfterFrame => Call::AfterFrame,
        }
    }
}

/// A phone's hooks that wait, in the order they came up. `run` runs one now, or gives false while
/// the app is busy.
#[cfg(any(target_os = "ios", target_os = "android", test))]
pub(crate) struct Waiting(RefCell<VecDeque<Pending>>);

#[cfg(any(target_os = "ios", target_os = "android", test))]
impl Waiting {
    pub(crate) const fn new() -> Self {
        Self(RefCell::new(VecDeque::new()))
    }

    /// Runs the event hook, copying the event only when it has to wait.
    pub(crate) fn event(&self, event: &WindowEvent, run: impl Fn(Call<'_>) -> bool) {
        if !self.0.borrow().is_empty() || !run(Call::Event(event)) {
            self.0.borrow_mut().push_back(Pending::Event(event.clone()));
        }
        self.flush(run);
    }

    /// Runs `hook` after what waits already.
    pub(crate) fn send(&self, hook: Pending, run: impl Fn(Call<'_>) -> bool) {
        self.0.borrow_mut().push_back(hook);
        self.flush(run);
    }

    fn flush(&self, run: impl Fn(Call<'_>) -> bool) {
        loop {
            // let go of the queue first: a hook may add to it
            let next = self.0.borrow_mut().pop_front();
            let Some(next) = next else {
                return;
            };
            if !run(next.call()) {
                self.0.borrow_mut().push_front(next);
                return;
            }
        }
    }
}

/// What a hook did and asked of its [`Context`].
pub(crate) struct Reply {
    pub(crate) result: AureaResult<()>,
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    pub(crate) close: CloseAnswer,
    pub(crate) theme: Option<Theme>,
    pub(crate) redraw: bool,
    #[cfg(target_os = "ios")]
    pub(crate) menu: Option<MenuBar>,
}

/// An app with its widget state, its id type erased.
pub(crate) trait Hosted {
    fn state(&mut self) -> &mut dyn HostState;
    fn draw(&mut self, ctx: &mut dyn DrawingContext, theme: &Theme, area: Rect) -> AureaResult<()>;
    /// Runs one hook. `cx` brings the window; the keyboard is filled in here.
    fn hook(&mut self, call: Call<'_>, cx: Context<'_>) -> Reply;
}

pub(crate) struct Runner<Id: WidgetId, A> {
    pub(crate) app: A,
    pub(crate) state: UiState<Id>,
}

impl<Id: WidgetId, A: App<Id>> Runner<Id, A> {
    pub(crate) fn new(app: A) -> Self {
        Self {
            app,
            state: UiState::new(),
        }
    }
}

impl<Id: WidgetId + 'static, A: App<Id>> Hosted for Runner<Id, A> {
    fn state(&mut self) -> &mut dyn HostState {
        &mut self.state
    }

    fn draw(&mut self, ctx: &mut dyn DrawingContext, theme: &Theme, area: Rect) -> AureaResult<()> {
        let mut ui = self.state.frame(ctx, theme);
        self.app.draw(&mut ui, area)
    }

    fn hook(&mut self, call: Call<'_>, cx: Context<'_>) -> Reply {
        let input = match call {
            Call::Event(event) => Some(self.state.handle_input(event)),
            _ => None,
        };
        let mut cx = cx;
        cx.text_focused = self.state.is_text_focused();
        cx.scopes = self.state.focus_scopes();
        cx.consumed = input.is_some_and(|input| input.consumed);
        cx.redraw |= input.is_some_and(|input| input.redraw);
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        let mut close = CloseAnswer::Keep;
        let result = match call {
            Call::Start => self.app.start(&mut cx),
            Call::Event(event) => self.app.event(event, &mut cx),
            Call::Command(command) => {
                cx.redraw = true;
                self.app.command(command, &mut cx)
            }
            Call::AfterFrame => self.app.after_frame(&mut cx),
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            Call::CloseRequested => {
                close = self.app.close_requested(&mut cx);
                Ok(())
            }
        };
        Reply {
            result,
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            close,
            theme: cx.theme.take(),
            redraw: cx.redraw,
            #[cfg(target_os = "ios")]
            menu: cx.menu.take(),
        }
    }
}

/// The closure form of an app.
type DrawFn = Box<dyn FnMut(&mut Ui<'_, u64>, f32, f32) -> AureaResult<()>>;

/// [`App`] over a draw closure, for `run_with` and the phones' `run`.
pub(crate) struct FromFn {
    draw: DrawFn,
    theme: Theme,
}

impl FromFn {
    pub(crate) fn new<R: Into<FrameAsk>>(
        theme: Theme,
        mut app: impl FnMut(&mut Ui<'_, u64>, f32, f32) -> AureaResult<R> + 'static,
    ) -> Self {
        Self {
            draw: Box::new(move |ui, width, height| {
                let ask = app(ui, width, height)?.into();
                ui.ask(ask);
                Ok(())
            }),
            theme,
        }
    }
}

impl App<u64> for FromFn {
    fn draw(&mut self, ui: &mut Ui<'_, u64>, area: Rect) -> AureaResult<()> {
        (self.draw)(ui, area.width, area.height)
    }

    fn options(&self) -> WindowOptions {
        WindowOptions::new().theme(self.theme.clone())
    }
}

/// Applies on a phone what a hook asked of its [`Context`].
#[cfg(any(target_os = "ios", target_os = "android"))]
pub(crate) fn apply_on_phone(theme: Option<Theme>, redraw: bool) {
    if let Some(theme) = theme {
        #[cfg(target_os = "ios")]
        ios::set_theme(theme);
        #[cfg(target_os = "android")]
        android::set_theme(theme);
    }
    if redraw {
        super::redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::keymap::{Chord, Dispatch, Keymap};
    use crate::render::{CpuRasterizer, Renderer};
    use crate::task::{Task, later};
    use crate::ui::rig::{Rig, key_down, left_button};
    use crate::ui::{Button, TextField};
    use crate::{KeyCode, Modifiers};
    use std::cell::Cell;

    const BUTTON: Rect = Rect::new(10.0, 10.0, 80.0, 32.0);
    const AREA: Rect = Rect::new(0.0, 0.0, 200.0, 100.0);

    #[derive(Default)]
    struct Counter {
        count: u32,
        asked: Option<Task<u32>>,
    }

    impl App for Counter {
        fn draw(&mut self, ui: &mut Ui<'_>, _: Rect) -> AureaResult<()> {
            if let Some(answer) = self.asked.as_ref().and_then(|task| task.try_take()) {
                self.count = answer;
            }
            if Button::new("Add").show(ui, 1, BUTTON)?.clicked {
                self.count += 1;
            }
            Ok(())
        }
    }

    fn frame(app: &mut dyn Hosted, raster: &mut CpuRasterizer) -> AureaResult<()> {
        let mut ctx = raster.begin_frame()?;
        app.draw(&mut *ctx, &Theme::dark(), AREA)?;
        drop(ctx);
        raster.end_frame().map(drop)
    }

    #[test]
    fn a_hosted_app_hears_clicks_and_reads_answers() -> AureaResult<()> {
        let mut app = Runner::new(Counter::default());
        let mut raster = CpuRasterizer::with_size((200, 100));
        frame(&mut app, &mut raster)?;
        for pressed in [true, false] {
            let click = left_button(20.0, 20.0, pressed);
            app.hook(Call::Event(&click), Context::detached()).result?;
        }
        frame(&mut app, &mut raster)?;
        assert_eq!(app.app.count, 1);
        // a label drawn before the click was read is drawn again
        assert!(app.state().wants_frame());

        let (answer, task) = later();
        app.app.asked = Some(task);
        frame(&mut app, &mut raster)?;
        assert_eq!(app.app.count, 1, "unanswered");
        answer.give(9);
        frame(&mut app, &mut raster)?;
        assert_eq!(app.app.count, 9);
        Ok(())
    }

    #[derive(Default)]
    struct Editor {
        keys: Keymap<u32>,
        text: String,
        saved: u32,
        consumed: bool,
    }

    impl App for Editor {
        fn draw(&mut self, ui: &mut Ui<'_>, _: Rect) -> AureaResult<()> {
            TextField::new(&mut self.text).show(ui, 1, BUTTON)?;
            Ok(())
        }

        fn event(&mut self, event: &WindowEvent, cx: &mut Context<'_>) -> AureaResult<()> {
            self.consumed = cx.is_consumed();
            let typing = cx.is_text_focused();
            if let Dispatch::Action(_) = self.keys.dispatch(event, cx.focus_scopes(), typing) {
                self.saved += 1;
            }
            Ok(())
        }
    }

    #[test]
    fn typing_in_a_field_does_not_set_off_a_shortcut() -> AureaResult<()> {
        let mut app = Runner::new(Editor::default());
        app.app.keys.bind(Chord::key(KeyCode::S), 1);
        let mut raster = CpuRasterizer::with_size((200, 100));
        let press = key_down(KeyCode::S, Modifiers::default());
        frame(&mut app, &mut raster)?;
        app.hook(Call::Event(&press), Context::detached()).result?;
        assert_eq!(app.app.saved, 1, "no field has the keyboard");

        for pressed in [true, false] {
            let click = left_button(20.0, 20.0, pressed);
            app.hook(Call::Event(&click), Context::detached()).result?;
            assert!(app.app.consumed, "the field took the click");
        }
        frame(&mut app, &mut raster)?;
        app.hook(Call::Event(&press), Context::detached()).result?;
        assert_eq!(app.app.saved, 1, "the key was typing");
        Ok(())
    }

    #[test]
    fn a_phone_keeps_what_comes_while_the_app_is_busy() {
        let waiting = Waiting::new();
        let ran = RefCell::new(Vec::new());
        let busy = Cell::new(true);
        let run = |call: Call<'_>| {
            if !busy.get() {
                ran.borrow_mut().push(match call {
                    Call::Command(command) => command,
                    _ => 0,
                });
            }
            !busy.get()
        };
        waiting.send(Pending::Command(1), run);
        waiting.event(&WindowEvent::Focused, run);
        assert!(ran.borrow().is_empty());
        busy.set(false);
        waiting.send(Pending::Command(2), run);
        assert_eq!(*ran.borrow(), [1, 0, 2]);
    }

    #[test]
    fn the_runner_adds_no_allocation_to_a_steady_frame() -> AureaResult<()> {
        let theme = Theme::dark();
        let mut counter = Rig::<u32>::new(1, 1);
        let mut raster = CpuRasterizer::with_size((200, 100));
        let mut bare = Counter::default();
        let mut state = UiState::<u32>::new();
        state.set_accessibility_snapshots(false);
        let mut hosted = Runner::new(Counter::default());
        hosted.state.set_accessibility_snapshots(false);
        let (mut alone, mut run) = (0, 0);
        for _ in 0..4 {
            let mut ctx = raster.begin_frame()?;
            alone = counter
                .counted(|_| bare.draw(&mut state.frame(&mut *ctx, &theme), AREA))
                .1;
            drop(ctx);
            raster.end_frame()?;
            let mut ctx = raster.begin_frame()?;
            run = counter
                .counted(|_| Hosted::draw(&mut hosted, &mut *ctx, &theme, AREA))
                .1;
            drop(ctx);
            raster.end_frame()?;
        }
        assert_eq!(run, alone);
        Ok(())
    }

    #[test]
    fn a_context_without_a_window_says_so() {
        let mut cx = Context::detached();
        assert!(cx.window().is_none() && cx.canvas().is_none());
        assert!(cx.menu_bar().is_err());
        assert!(cx.close().is_err());
    }
}
