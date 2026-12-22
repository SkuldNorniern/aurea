//! [`ask`]: a message box that does not hold the caller. The answer comes to a callback on the UI
//! thread, and the loop wakes itself for it.

use super::{MessageButtons, MessageChoice};
use crate::{AureaError, AureaResult};
use std::cell::RefCell;
use std::collections::HashMap;

type Answered = Box<dyn FnOnce(Option<MessageChoice>)>;

thread_local! {
    static WAITING: RefCell<(u64, HashMap<u64, Answered>)> = RefCell::new((0, HashMap::new()));
}

/// Keeps `answered` until [`deliver`] is given the id it returns.
fn stash(answered: Answered) -> u64 {
    WAITING.with_borrow_mut(|(next, waiting)| {
        *next += 1;
        waiting.insert(*next, answered);
        *next
    })
}

/// Hands `answer` to the callback kept as `id`, once. Call on the thread that stashed it.
fn deliver(id: u64, answer: Option<MessageChoice>) {
    let answered = WAITING.with_borrow_mut(|(_, waiting)| waiting.remove(&id));
    if let Some(answered) = answered {
        answered(answer);
    }
}

/// Drops the callback kept as `id` without calling it.
#[cfg(any(windows, test))]
fn forget(id: u64) {
    WAITING.with_borrow_mut(|(_, waiting)| waiting.remove(&id));
}

/// Asks `title` and `message` with `buttons` and returns at once. `answered` runs later on the UI
/// thread with the button picked, or `None` when the box could not show or ended without one.
/// Needs the `dialog` feature on a desktop; on iOS and Android it is the system alert. Call on the
/// UI thread.
///
/// Where the platform allows, the box runs beside the loop, which keeps drawing. On macOS and
/// Linux it runs on the loop's next turn and holds the loop while it is up, as the blocking
/// [`MessageDialog`](super::MessageDialog) does.
///
/// # Errors
///
/// [`AureaError::InvalidTitle`](AureaError::InvalidTitle) or
/// [`AureaError::InvalidText`](AureaError::InvalidText) for a NUL in the text, and an
/// unsupported or platform error when it cannot show; `answered` is then not called.
///
/// ```rust,no_run
/// use aurea::dialog::{MessageButtons, MessageChoice, ask};
///
/// # fn main() -> aurea::AureaResult<()> {
/// ask("Quit", "Save changes first?", MessageButtons::SaveDiscardCancel, |answer| {
///     if answer == Some(MessageChoice::Save) {
///         println!("saving");
///     }
/// })
/// # }
/// ```
pub fn ask(
    title: &str,
    message: &str,
    buttons: MessageButtons,
    answered: impl FnOnce(Option<MessageChoice>) + 'static,
) -> AureaResult<()> {
    show(title, message, buttons, Box::new(answered))
}

#[cfg(target_os = "ios")]
fn show(
    title: &str,
    message: &str,
    buttons: MessageButtons,
    answered: Answered,
) -> AureaResult<()> {
    crate::ios::alert(title, message, buttons, move |c| answered(Some(c)))
}

#[cfg(target_os = "android")]
fn show(
    title: &str,
    message: &str,
    buttons: MessageButtons,
    answered: Answered,
) -> AureaResult<()> {
    crate::android::alert(title, message, buttons, move |c| answered(Some(c)))
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn show(
    title: &str,
    message: &str,
    buttons: MessageButtons,
    answered: Answered,
) -> AureaResult<()> {
    use super::{MessageDialog, built};
    #[cfg(not(windows))]
    use crate::after_frame;
    use crate::ffi::{c_text, c_title};
    #[cfg(windows)]
    use crate::on_ui_thread;
    use crate::window::{acquire_platform, release_platform};
    use std::ptr::null_mut;
    #[cfg(windows)]
    use std::thread;

    if !built() {
        return Err(AureaError::unsupported("ask"));
    }
    c_title(title)?;
    c_text(message)?;
    let dialog = MessageDialog::new(title).message(message).buttons(buttons);
    // also checks that this is the UI thread
    acquire_platform()?;
    let id = stash(answered);
    #[cfg(windows)]
    {
        // a thread of its own: the loop keeps going while the box is up
        let shown = thread::Builder::new()
            .name("aurea-ask".into())
            .spawn(move || {
                let answer = dialog.ask(null_mut()).ok();
                on_ui_thread(move || {
                    release_platform();
                    deliver(id, answer);
                });
            });
        if shown.is_err() {
            forget(id);
            release_platform();
            return Err(AureaError::ElementOperationFailed);
        }
    }
    #[cfg(not(windows))]
    after_frame(move || {
        let answer = dialog.ask(null_mut()).ok();
        release_platform();
        deliver(id, answer);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn an_answer_reaches_its_callback_once() {
        let heard = Rc::new(Cell::new(0));
        let seen = Rc::clone(&heard);
        let id = stash(Box::new(move |answer| {
            assert_eq!(answer, Some(MessageChoice::Yes));
            seen.set(seen.get() + 1);
        }));
        deliver(id, Some(MessageChoice::Yes));
        deliver(id, Some(MessageChoice::No));
        assert_eq!(heard.get(), 1);
    }

    #[test]
    fn answers_go_to_their_own_callbacks() {
        let heard = Rc::new(RefCell::new(Vec::new()));
        let ids: Vec<u64> = (0..3)
            .map(|n| {
                let heard = Rc::clone(&heard);
                stash(Box::new(move |answer| heard.borrow_mut().push((n, answer))))
            })
            .collect();
        deliver(ids[2], None);
        deliver(ids[0], Some(MessageChoice::Ok));
        assert_eq!(*heard.borrow(), [(2, None), (0, Some(MessageChoice::Ok))]);
        forget(ids[1]);
        deliver(ids[1], None);
        assert_eq!(heard.borrow().len(), 2);
    }

    /// Shows the box and closes it from outside, as a person closing it would. Needs a desktop.
    #[cfg(all(windows, feature = "dialog"))]
    #[test]
    #[ignore = "needs a desktop session"]
    fn a_closed_box_answers_through_the_loop() {
        use crate::dispatch::drain;
        use std::ffi::c_void;
        use std::ptr::null;
        use std::thread::sleep;
        use std::time::{Duration, Instant};

        unsafe extern "system" {
            fn FindWindowW(class: *const u16, title: *const u16) -> *mut c_void;
            fn PostMessageW(window: *mut c_void, msg: u32, w: usize, l: isize) -> i32;
        }
        const WM_CLOSE: u32 = 0x0010;
        let title = "aurea ask test";
        let heard = Rc::new(Cell::new(None));
        let seen = Rc::clone(&heard);
        ask(title, "closing", MessageButtons::OkCancel, move |answer| {
            seen.set(Some(answer));
        })
        .expect("ask");
        let wide: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let end = Instant::now() + Duration::from_secs(10);
        while heard.get().is_none() && Instant::now() < end {
            let found = unsafe { FindWindowW(null(), wide.as_ptr()) };
            if !found.is_null() {
                unsafe { PostMessageW(found, WM_CLOSE, 0, 0) };
            }
            drain();
            sleep(Duration::from_millis(20));
        }
        assert_eq!(heard.get(), Some(Some(MessageChoice::Cancel)));
    }
}
