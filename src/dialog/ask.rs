//! [`ask`]: a message box that does not hold the caller. The answer is a [`Task`], read on the UI
//! thread.

use super::{MessageButtons, MessageChoice, MessageDialog};
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use crate::AureaError;
use crate::AureaResult;
use crate::task::{Task, later};
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use std::cell::RefCell;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use std::collections::HashMap;

type Answered = Box<dyn FnOnce(AureaResult<MessageChoice>)>;

#[cfg(not(any(target_os = "ios", target_os = "android")))]
thread_local! {
    static WAITING: RefCell<(u64, HashMap<u64, Answered>)> = RefCell::new((0, HashMap::new()));
}

/// Keeps `answered` until [`deliver`] is given the id it returns.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn stash(answered: Answered) -> u64 {
    WAITING.with_borrow_mut(|(next, waiting)| {
        *next += 1;
        waiting.insert(*next, answered);
        *next
    })
}

/// Hands `answer` to the callback kept as `id`, once. Call on the thread that stashed it.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn deliver(id: u64, answer: AureaResult<MessageChoice>) {
    let answered = WAITING.with_borrow_mut(|(_, waiting)| waiting.remove(&id));
    if let Some(answered) = answered {
        answered(answer);
    }
}

/// Drops the callback kept as `id` without calling it.
#[cfg(all(any(windows, test), not(any(target_os = "ios", target_os = "android"))))]
fn forget(id: u64) {
    WAITING.with_borrow_mut(|(_, waiting)| waiting.remove(&id));
}

/// Asks `title` and `message` with `buttons` and returns at once: the short form of
/// [`MessageDialog::ask`], for a box with no other setting.
///
/// ```rust,no_run
/// use aurea::dialog::{MessageButtons, MessageChoice, ask};
///
/// # fn main() -> aurea::AureaResult<()> {
/// let quitting = ask("Quit", "Save changes first?", MessageButtons::SaveDiscardCancel)?;
/// // each frame after
/// if let Some(Ok(MessageChoice::Save)) = quitting.try_take() {
///     println!("saving");
/// }
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// As [`MessageDialog::ask`].
pub fn ask(
    title: &str,
    message: &str,
    buttons: MessageButtons,
) -> AureaResult<Task<AureaResult<MessageChoice>>> {
    MessageDialog::new(title)
        .message(message)
        .buttons(buttons)
        .ask()
}

impl MessageDialog {
    /// Shows the box and returns at once. The task gives the button picked, or the error when the
    /// box could not show or ended without an answer. Dropping the task leaves the box up and
    /// loses the answer. Needs the `dialog` feature on a desktop; on iOS and Android it is the system alert, which takes the
    /// buttons but not the icon. Call on the UI thread.
    ///
    /// Where the platform allows, the box runs beside the loop, which keeps drawing. On macOS and
    /// Linux it runs on the loop's next turn and holds the loop while it is up, as
    /// [`show`](Self::show) does.
    ///
    /// # Errors
    ///
    /// [`AureaError::InvalidTitle`] or [`AureaError::InvalidText`] for a NUL in the text, and an
    /// unsupported or platform error when it cannot start.
    ///
    /// ```rust,no_run
    /// use aurea::dialog::{MessageButtons, MessageChoice, MessageDialog, MessageKind};
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let quitting = MessageDialog::new("Quit")
    ///     .message("Save changes first?")
    ///     .kind(MessageKind::Warning)
    ///     .buttons(MessageButtons::SaveDiscardCancel)
    ///     .ask()?;
    /// // each frame after
    /// if let Some(Ok(MessageChoice::Save)) = quitting.try_take() {
    ///     println!("saving");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn ask(self) -> AureaResult<Task<AureaResult<MessageChoice>>> {
        let (answer, task) = later();
        show(self, Box::new(move |choice| answer.give(choice)))?;
        Ok(task)
    }
}

#[cfg(target_os = "ios")]
fn show(dialog: MessageDialog, answered: Answered) -> AureaResult<()> {
    crate::ios::alert(&dialog.title, &dialog.message, dialog.buttons, move |c| {
        answered(Ok(c))
    })
}

#[cfg(target_os = "android")]
fn show(dialog: MessageDialog, answered: Answered) -> AureaResult<()> {
    crate::android::alert(&dialog.title, &dialog.message, dialog.buttons, move |c| {
        answered(Ok(c))
    })
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn show(dialog: MessageDialog, answered: Answered) -> AureaResult<()> {
    use super::built;
    use crate::ffi::{c_text, c_title};
    #[cfg(not(windows))]
    use crate::task::after_frame;
    #[cfg(windows)]
    use crate::task::on_ui_thread;
    use crate::window::{acquire_platform, release_platform};
    use std::ptr::null_mut;
    #[cfg(windows)]
    use std::thread;

    if !built() {
        return Err(AureaError::unsupported("ask"));
    }
    c_title(dialog.title.as_str())?;
    c_text(dialog.message.as_str())?;
    // also checks that this is the UI thread
    acquire_platform()?;
    let id = stash(answered);
    #[cfg(windows)]
    {
        // a thread of its own: the loop keeps going while the box is up
        let shown = thread::Builder::new()
            .name("aurea-ask".into())
            .spawn(move || {
                let answer = dialog.run(null_mut());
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
        let answer = dialog.run(null_mut());
        release_platform();
        deliver(id, answer);
    });
    Ok(())
}

#[cfg(all(test, not(any(target_os = "ios", target_os = "android"))))]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn an_answer_reaches_its_callback_once() {
        let heard = Rc::new(Cell::new(0));
        let seen = Rc::clone(&heard);
        let id = stash(Box::new(move |answer| {
            assert_eq!(answer.ok(), Some(MessageChoice::Yes));
            seen.set(seen.get() + 1);
        }));
        deliver(id, Ok(MessageChoice::Yes));
        deliver(id, Ok(MessageChoice::No));
        assert_eq!(heard.get(), 1);
    }

    #[test]
    fn answers_go_to_their_own_callbacks() {
        let heard = Rc::new(RefCell::new(Vec::new()));
        let ids: Vec<u64> = (0..3)
            .map(|n| {
                let heard = Rc::clone(&heard);
                stash(Box::new(move |answer| {
                    heard.borrow_mut().push((n, answer.ok()));
                }))
            })
            .collect();
        deliver(ids[2], Err(AureaError::ElementOperationFailed));
        deliver(ids[0], Ok(MessageChoice::Ok));
        assert_eq!(*heard.borrow(), [(2, None), (0, Some(MessageChoice::Ok))]);
        forget(ids[1]);
        deliver(ids[1], Err(AureaError::ElementOperationFailed));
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
        let asked = ask(title, "closing", MessageButtons::OkCancel).expect("ask");
        let mut heard = None;
        let wide: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let end = Instant::now() + Duration::from_secs(10);
        while heard.is_none() && Instant::now() < end {
            let found = unsafe { FindWindowW(null(), wide.as_ptr()) };
            if !found.is_null() {
                unsafe { PostMessageW(found, WM_CLOSE, 0, 0) };
            }
            drain();
            heard = asked.try_take().map(Result::ok);
            sleep(Duration::from_millis(20));
        }
        assert_eq!(heard, Some(Some(MessageChoice::Cancel)));
    }
}
