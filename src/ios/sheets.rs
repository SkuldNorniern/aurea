//! Alerts, the share sheet, Quick Look and handing things to other apps. None of them blocks, as a
//! desktop message box does: the app keeps drawing, and `done` gets any answer on the main thread.

use crate::sheets::in_turn;
use std::ffi::CStr;
use std::ffi::c_void;
use std::os::raw::{c_char, c_int};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use std::path::Path;

use super::request_frame;
use aurea_ffi::{
    ng_ios_alert, ng_ios_open_url, ng_ios_pick_color, ng_ios_preview_path, ng_ios_reveal_path,
    ng_ios_share_files,
};

use super::documents::nul_list;
use crate::dialog::{MessageButtons, MessageChoice};
use crate::ffi::c_text;
use crate::platform::ui_thread;
use crate::render::Color;
use crate::task::{Task, later};
use crate::{AureaError, AureaResult, Rect};

type Answered = Box<dyn FnOnce(c_int)>;

/// The plain form is [`crate::dialog::ask`].
///
/// Asks `title` and `message` with `buttons`, worded in the user's language where iOS has the
/// words; `done` gets which was tapped.
///
/// # Errors
///
/// [`AureaError::InvalidText`] when the title or message holds a NUL, and
/// [`AureaError::ElementOperationFailed`] when it cannot show, before the app has a window; `done`
/// is then not called.
pub fn alert(
    title: &str,
    message: &str,
    buttons: MessageButtons,
    done: impl FnOnce(MessageChoice) + 'static,
) -> AureaResult<()> {
    ui_thread::require()?;
    let (title, message) = (c_text(title)?, c_text(message)?);
    in_turn(MessageChoice::Cancel, done, move |done| {
        show_alert(&title, &message, buttons, done)
    })
}

fn show_alert(
    title: &CStr,
    message: &CStr,
    buttons: MessageButtons,
    done: impl FnOnce(MessageChoice) + 'static,
) -> AureaResult<()> {
    let ctx = into_ctx(move |answer| {
        done(MessageChoice::from_code(answer).unwrap_or(MessageChoice::Cancel));
    });
    // SAFETY: the strings live for the call; `ctx` is ours until `answered` takes it back.
    let shown = unsafe {
        ng_ios_alert(
            title.as_ptr(),
            message.as_ptr(),
            buttons.code(),
            answered,
            ctx,
        )
    };
    shown_or_drop(shown, ctx)
}

/// The plain form is [`crate::files::share_paths`].
///
/// The share sheet for `paths`: to other apps, AirDrop, Photos and the like. On an iPad it points
/// at `from`, in points from the safe area's top left, such as the button that opened it. `done`
/// gets whether the files went somewhere.
///
/// # Errors
///
/// [`AureaError::ElementOperationFailed`] when `paths` is empty or the sheet cannot show; `done`
/// is then not called.
pub fn share_files(
    paths: &[PathBuf],
    from: Option<Rect>,
    done: impl FnOnce(bool) + 'static,
) -> AureaResult<()> {
    ui_thread::require()?;
    let paths = paths.to_vec();
    in_turn(false, done, move |done| {
        show_share_files(&paths, from, done)
    })
}

fn show_share_files(
    paths: &[PathBuf],
    from: Option<Rect>,
    done: impl FnOnce(bool) + 'static,
) -> AureaResult<()> {
    let list: Vec<c_char> = nul_list(paths.iter().map(|p| p.as_os_str().as_bytes()));
    let at = from.unwrap_or_default();
    let ctx = into_ctx(move |answer| done(answer != 0));
    // SAFETY: `list` is a NUL-separated list ending in an empty entry; `ctx` as in `alert`.
    let shown = unsafe {
        ng_ios_share_files(
            list.as_ptr(),
            at.x,
            at.y,
            at.width,
            at.height,
            answered,
            ctx,
        )
    };
    shown_or_drop(shown, ctx)
}

/// Whether [`ask_color`] offers opacity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opacity {
    /// The colour alone.
    Fixed,
    /// With an opacity control.
    Adjustable,
}

/// The system colour picker, starting at `start`. The task gives the colour when it closes, and
/// `start` if nothing was picked.
///
/// # Errors
///
/// As [`pick_color`].
pub fn ask_color(start: Color, opacity: Opacity) -> AureaResult<Task<Color>> {
    let (answer, task) = later();
    let alpha = opacity == Opacity::Adjustable;
    pick_color(start, alpha, move |color| answer.give(color))?;
    Ok(task)
}

/// The closure form of [`ask_color`], with an opacity control if `alpha`.
///
/// # Errors
///
/// [`AureaError::ElementOperationFailed`] when it cannot show, before iOS 14 or before the app has
/// a window; `done` is then not called.
pub fn pick_color(
    start: Color,
    alpha: bool,
    done: impl FnOnce(Color) + 'static,
) -> AureaResult<()> {
    ui_thread::require()?;
    in_turn(start, done, move |done| show_pick_color(start, alpha, done))
}

fn show_pick_color(
    start: Color,
    alpha: bool,
    done: impl FnOnce(Color) + 'static,
) -> AureaResult<()> {
    let argb = u32::from_be_bytes([start.a, start.r, start.g, start.b]);
    let ctx = into_ctx(move |answer| {
        let [a, r, g, b] = answer.to_be_bytes();
        done(Color::rgba(r, g, b, a));
    });
    // SAFETY: `ctx` as in `alert`.
    let shown = unsafe { ng_ios_pick_color(argb, c_int::from(alpha), answered, ctx) };
    shown_or_drop(shown, ctx)
}

fn into_ctx(done: impl FnOnce(c_int) + 'static) -> *mut c_void {
    Box::into_raw(Box::new(Box::new(done) as Answered)).cast()
}

fn shown_or_drop(shown: c_int, ctx: *mut c_void) -> AureaResult<()> {
    if shown != 0 {
        return Ok(());
    }
    // SAFETY: nothing showed, so nothing took `ctx`, made by `into_ctx`.
    drop(unsafe { Box::from_raw(ctx.cast::<Answered>()) });
    Err(AureaError::ElementOperationFailed)
}

unsafe extern "C" fn answered(ctx: *mut c_void, answer: c_int) {
    // SAFETY: `ctx` came from `into_ctx`, and each sheet answers once.
    let done = unsafe { Box::from_raw(ctx.cast::<Answered>()) };
    done(answer);
    request_frame();
}

/// Opens `url`, such as a web page in Safari or a `mailto:` link in Mail.
///
/// # Errors
///
/// [`AureaError::InvalidText`] when it holds a NUL, and [`AureaError::ElementOperationFailed`]
/// when it is not a URL.
pub fn open_url(url: &str) -> AureaResult<()> {
    ui_thread::require()?;
    let url = c_text(url)?;
    // SAFETY: the string lives for the call.
    ok_or_failed(unsafe { ng_ios_open_url(url.as_ptr()) })
}

/// [`crate::files::open_path`] on iOS: Quick Look shows the file over the app.
pub(crate) fn preview_path(path: &Path) -> AureaResult<()> {
    let path = c_text(path.as_os_str().as_bytes())?;
    // SAFETY: the string lives for the call.
    if unsafe { ng_ios_preview_path(path.as_ptr()) } == 0 {
        return Err(AureaError::unsupported("open_path"));
    }
    Ok(())
}

/// [`crate::files::reveal_path`] on iOS: the Files app opens at the folder, which it can only do for the
/// app's own Documents.
pub(crate) fn reveal_path(path: &Path) -> AureaResult<()> {
    let path = c_text(path.as_os_str().as_bytes())?;
    // SAFETY: the string lives for the call.
    if unsafe { ng_ios_reveal_path(path.as_ptr()) } == 0 {
        return Err(AureaError::unsupported("reveal_path"));
    }
    Ok(())
}

fn ok_or_failed(done: c_int) -> AureaResult<()> {
    if done == 0 {
        return Err(AureaError::ElementOperationFailed);
    }
    Ok(())
}
