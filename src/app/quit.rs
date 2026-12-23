//! The whole app asked to quit: by the person, as with Cmd+Q or the Dock's Quit, or by the system
//! ending the session. Heard on macOS, Windows and Linux.

use crate::platform::ui_thread;
use crate::window::CloseAnswer;
use crate::window::close_all;
use log::error;
use std::cell::{Cell, RefCell};
use std::mem;
use std::os::raw::c_int;
use std::panic::{AssertUnwindSafe, catch_unwind};

/// Why the app is asked to quit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum QuitReason {
    /// The person quit the app, as with Cmd+Q, the Quit item or the Dock.
    Person,
    /// The person is logging out.
    LogOut,
    /// The system is restarting.
    Restart,
    /// The system is shutting down.
    ShutDown,
    /// The session is ending, and the system does not say why: Windows does not tell a shutdown
    /// from a restart, and on Linux it is `SIGTERM` or `SIGHUP`, which systemd also sends at
    /// log-out and shutdown.
    SessionEnd,
}

impl QuitReason {
    /// The system's own ending, where asking the person holds the system up.
    pub fn is_session_end(self) -> bool {
        self != Self::Person
    }

    fn from_raw(raw: c_int) -> Self {
        match raw {
            1 => Self::LogOut,
            2 => Self::Restart,
            3 => Self::ShutDown,
            4 => Self::SessionEnd,
            _ => Self::Person,
        }
    }
}

type Hook = Box<dyn FnMut(QuitReason) -> CloseAnswer>;

/// The hook, left undropped when the thread ends: what it holds, such as a `Window`, would reach
/// for thread-locals already gone. The process is ending then anyway.
struct Kept(Option<Hook>);

impl Drop for Kept {
    fn drop(&mut self) {
        mem::forget(self.0.take());
    }
}

thread_local! {
    static HOOK: RefCell<Kept> = const { RefCell::new(Kept(None)) };
    static WAITING: Cell<bool> = const { Cell::new(false) };
}

/// Asks `answer` once for the whole app when it is asked to quit, before any window closes.
/// [`CloseAnswer::Close`] closes every window past its guard and quits, [`CloseAnswer::Keep`]
/// goes on, and [`CloseAnswer::Wait`] holds the quit, and a session end, until [`answer_quit`].
/// Save quickly when [`QuitReason::is_session_end`]: a question then holds the system up. On
/// macOS a session end answered Close ends the process before `Window::run` returns, so save
/// before answering. Without a hook, a quit or session end asks each window, as its close button
/// does. Call on the UI thread.
///
/// ```no_run
/// use aurea::window::CloseAnswer;
/// use aurea::app::{QuitReason, on_quit_request};
///
/// on_quit_request(|reason| match reason {
///     // show "save changes?", then answer_quit(true or false)
///     QuitReason::Person => CloseAnswer::Wait,
///     _ => CloseAnswer::Close,
/// });
/// ```
pub fn on_quit_request<A: Into<CloseAnswer>>(mut answer: impl FnMut(QuitReason) -> A + 'static) {
    if !ui_thread::allowed("on_quit_request") {
        return;
    }
    let hook: Hook = Box::new(move |reason| answer(reason).into());
    // the old hook drops here, while the thread still runs
    HOOK.with_borrow_mut(|kept| kept.0 = Some(hook));
}

/// The text Windows shows while the app holds a log-off or shutdown, as with
/// [`CloseAnswer::Wait`] or a window's close guard. "Saving your work" until set. Elsewhere it does
/// nothing.
pub fn set_quit_hold_text(text: &str) {
    if ui_thread::allowed("set_quit_hold_text") {
        native::hold_text(text);
    }
}

/// Answers a quit that is waiting. [`CloseAnswer::Close`], or true, closes every window and
/// quits. [`CloseAnswer::Keep`], or false, goes on, and the next quit asks again.
/// [`CloseAnswer::Wait`] leaves it waiting, as does doing nothing. On Windows a held log-off or
/// shutdown does not go on by itself after a yes: the person starts it again. Call on the UI
/// thread.
pub fn answer_quit(answer: impl Into<CloseAnswer>) {
    let answer = answer.into();
    if !ui_thread::allowed("answer_quit") || answer == CloseAnswer::Wait || !WAITING.replace(false)
    {
        return;
    }
    let quit = answer == CloseAnswer::Close;
    if quit {
        close_all();
    }
    native::answered(quit);
}

/// The answer to a quit request from the platform: -1 with no hook, then 0 quit, 1 keep, 2 wait.
/// On quit the windows are closed before it returns.
#[unsafe(no_mangle)]
pub extern "C" fn ng_invoke_quit_request(reason: c_int) -> c_int {
    // a question is open: further requests wait with it, the hook is not asked again
    if WAITING.get() {
        return 2;
    }
    let reason = QuitReason::from_raw(reason);
    // taken out while it runs, so a hook that quits again is not asked inside itself
    let Some(mut hook) = HOOK.with_borrow_mut(|kept| kept.0.take()) else {
        return -1;
    };
    let answer = catch_unwind(AssertUnwindSafe(|| hook(reason)));
    HOOK.with_borrow_mut(|slot| {
        slot.0.get_or_insert(hook);
    });
    let Ok(answer) = answer else {
        error!("aurea: the quit hook panicked; the panic was contained");
        return -1;
    };
    match answer {
        CloseAnswer::Close => {
            close_all();
            0
        }
        CloseAnswer::Keep => 1,
        CloseAnswer::Wait => {
            WAITING.set(true);
            2
        }
    }
}

/// Tells the platform a held quit was answered.
#[cfg(any(target_os = "macos", windows))]
mod native {
    use std::os::raw::c_int;

    unsafe extern "C" {
        #[cfg_attr(target_os = "macos", link_name = "ng_macos_quit_answered")]
        #[cfg_attr(windows, link_name = "ng_windows_quit_answered")]
        fn quit_answered(quit: c_int);
    }

    pub(super) fn answered(quit: bool) {
        unsafe { quit_answered(c_int::from(quit)) }
    }

    #[cfg(windows)]
    pub(super) fn hold_text(text: &str) {
        use std::ffi::{CString, c_char};
        unsafe extern "C" {
            fn ng_windows_set_quit_text(text: *const c_char);
        }
        // a NUL in the text ends it there
        let end = text.find('\0').unwrap_or(text.len());
        let text = CString::new(&text[..end]).unwrap_or_default();
        unsafe { ng_windows_set_quit_text(text.as_ptr()) }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn hold_text(_text: &str) {}
}

/// Nothing holds a quit here.
#[cfg(not(any(target_os = "macos", windows)))]
mod native {
    pub(super) fn answered(_quit: bool) {}

    pub(super) fn hold_text(_text: &str) {}
}

// libtest is off the main thread, which Apple needs
#[cfg(all(test, not(target_vendor = "apple")))]
mod tests {
    use super::*;
    #[cfg(any(windows, target_os = "linux"))]
    use crate::AureaResult;

    #[test]
    fn a_hook_is_asked_with_the_reason_and_its_answer_goes_back() {
        assert_eq!(
            ng_invoke_quit_request(0),
            -1,
            "no hook: the platform's own way"
        );
        on_quit_request(|reason| reason == QuitReason::Person);
        assert_eq!(ng_invoke_quit_request(0), 0, "the person: close");
        assert_eq!(ng_invoke_quit_request(1), 1, "a log out: keep");
        on_quit_request(|_| CloseAnswer::Wait);
        assert_eq!(ng_invoke_quit_request(3), 2);
        assert!(WAITING.get());
        assert_eq!(
            ng_invoke_quit_request(4),
            2,
            "still waiting: not asked again"
        );
        answer_quit(false);
        assert!(!WAITING.get());
        HOOK.with_borrow_mut(|kept| kept.0 = None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn sigterm_asks_the_hook_as_a_session_end() -> AureaResult<()> {
        use crate::Window;
        use std::process::{self, Command};
        use std::rc::Rc;
        use std::thread::sleep;
        use std::time::Duration;

        let window = Window::new("asked", (200, 100))?;
        let asked = Rc::new(RefCell::new(Vec::new()));
        let heard = Rc::clone(&asked);
        on_quit_request(move |reason| {
            heard.borrow_mut().push(reason);
            CloseAnswer::Keep
        });
        let pid = process::id().to_string();
        Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .expect("kill");
        for _ in 0..200 {
            window.poll_events();
            if !asked.borrow().is_empty() {
                break;
            }
            sleep(Duration::from_millis(5));
        }
        assert_eq!(
            *asked.borrow(),
            [QuitReason::SessionEnd],
            "heard, and kept running"
        );
        HOOK.with_borrow_mut(|kept| kept.0 = None);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn sigterm_closes_every_window_without_a_hook_even_under_a_sheet() -> AureaResult<()> {
        use crate::Window;
        use std::process::{self, Command};
        use std::thread::sleep;
        use std::time::Duration;

        HOOK.with_borrow_mut(|kept| kept.0 = None);
        let window = Window::new("owner", (300, 200))?;
        window.show();
        let sheet = Window::sheet(&window, "sheet", (200, 120))?;
        for _ in 0..50 {
            window.poll_events();
            sleep(Duration::from_millis(10));
        }
        Command::new("kill")
            .args(["-TERM", &process::id().to_string()])
            .status()
            .expect("kill");
        for _ in 0..200 {
            window.poll_events();
            if !window.is_visible() && !sheet.is_visible() {
                break;
            }
            sleep(Duration::from_millis(10));
        }
        assert!(!sheet.is_visible(), "the sheet stays");
        assert!(!window.is_visible(), "the window under the sheet stays");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "creates a native window; run with --ignored"]
    fn a_session_end_asks_once_and_a_wait_holds_it_until_answered() -> AureaResult<()> {
        use crate::Window;
        use std::os::raw::c_void;
        use std::rc::Rc;

        unsafe extern "system" {
            fn SendMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
        }
        const WM_QUERYENDSESSION: u32 = 0x11;
        const ENDSESSION_LOGOFF: isize = 0x8000_0000;
        let query = |window: &Window, lparam| unsafe {
            SendMessageW(window.handle(), WM_QUERYENDSESSION, 0, lparam)
        };

        let first = Window::new("asked", (200, 100))?;
        let second = Window::new("also asked", (200, 100))?;
        let asked = Rc::new(RefCell::new(Vec::new()));
        let heard = Rc::clone(&asked);
        on_quit_request(move |reason| {
            heard.borrow_mut().push(reason);
            CloseAnswer::Wait
        });
        assert_eq!(query(&first, ENDSESSION_LOGOFF), 0, "held");
        assert_eq!(query(&second, ENDSESSION_LOGOFF), 0, "the same answer");
        assert_eq!(*asked.borrow(), [QuitReason::LogOut], "asked once");
        answer_quit(false);
        assert_eq!(query(&first, 0), 0);
        assert_eq!(asked.borrow()[1], QuitReason::SessionEnd);
        answer_quit(false);
        HOOK.with_borrow_mut(|kept| kept.0 = None);
        assert_eq!(query(&first, 0), 1, "no hook, no guard: yes");
        first.set_close_guard(true)?;
        set_quit_hold_text("Keeping a drawing");
        assert_eq!(
            query(&first, 0),
            0,
            "no hook: the window is asked, and its guard holds"
        );
        Ok(())
    }
}
