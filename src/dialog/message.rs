//! The message box: its icon, buttons and the answer.

use super::{NG_ERROR_UNSUPPORTED, ng_platform_message_box};
use crate::ffi::{c_text, c_title};
use crate::window::{acquire_platform, release_platform};
use crate::{AureaError, AureaResult, Window};
use std::ffi::{c_int, c_void};
use std::ptr::null_mut;

/// How a message box looks: its icon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum MessageKind {
    /// The information icon.
    #[default]
    Info,
    /// The warning icon.
    Warning,
    /// The error icon.
    Error,
}

impl MessageKind {
    fn code(self) -> c_int {
        match self {
            Self::Info => 0,
            Self::Warning => 1,
            Self::Error => 2,
        }
    }
}

/// The buttons a message box has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum MessageButtons {
    /// A single OK button.
    #[default]
    Ok,
    /// OK and Cancel buttons.
    OkCancel,
    /// Yes and No buttons.
    YesNo,
    /// Save, Discard and Cancel buttons.
    SaveDiscardCancel,
}

impl MessageButtons {
    pub(crate) fn code(self) -> c_int {
        match self {
            Self::Ok => 0,
            Self::OkCancel => 1,
            Self::YesNo => 2,
            Self::SaveDiscardCancel => 3,
        }
    }
}

/// The button the person answered with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MessageChoice {
    /// The OK button.
    Ok,
    /// The Cancel button.
    Cancel,
    /// The Yes button.
    Yes,
    /// The No button.
    No,
    /// The Save button.
    Save,
    /// The Discard button.
    Discard,
}

impl MessageChoice {
    pub(crate) fn from_code(code: c_int) -> Option<Self> {
        Some(match code {
            0 => Self::Ok,
            1 => Self::Cancel,
            2 => Self::Yes,
            3 => Self::No,
            4 => Self::Save,
            5 => Self::Discard,
            _ => return None,
        })
    }
}

/// A message box to set up, then show with [`show`](Self::show), which waits for the answer, or
/// [`ask`](Self::ask), which does not. Both take the box by value; a
/// [`FileDialog`](super::FileDialog) is borrowed and can be shown again.
#[must_use = "a message box shows only when asked to"]
#[derive(Clone, Debug)]
pub struct MessageDialog {
    pub(super) title: String,
    pub(super) message: String,
    kind: MessageKind,
    pub(super) buttons: MessageButtons,
}

impl MessageDialog {
    /// Starts a message box with the given title.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            message: String::new(),
            kind: MessageKind::default(),
            buttons: MessageButtons::default(),
        }
    }

    /// The body text.
    pub fn message(mut self, text: impl Into<String>) -> Self {
        self.message = text.into();
        self
    }

    /// The icon: information when not set.
    pub fn kind(mut self, kind: MessageKind) -> Self {
        self.kind = kind;
        self
    }

    /// The buttons: OK when not set.
    pub fn buttons(mut self, buttons: MessageButtons) -> Self {
        self.buttons = buttons;
        self
    }

    /// Asks a yes or no question over `window`, with Yes and No buttons. True for Yes.
    pub fn confirm(self, window: &Window) -> AureaResult<bool> {
        let choice = self.buttons(MessageButtons::YesNo).show(window)?;
        Ok(choice == MessageChoice::Yes)
    }

    /// Shows the box over `window` and waits for the person to answer.
    ///
    /// ```rust,no_run
    /// use aurea::dialog::{MessageButtons, MessageChoice, MessageDialog, MessageKind};
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = aurea::Window::new("Notes", (640, 480))?;
    /// let answer = MessageDialog::new("Save")
    ///     .message("Save changes before closing?")
    ///     .kind(MessageKind::Warning)
    ///     .buttons(MessageButtons::SaveDiscardCancel)
    ///     .show(&window)?;
    /// if answer == MessageChoice::Save {
    ///     println!("saving");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn show(self, window: &Window) -> AureaResult<MessageChoice> {
        self.run(window.handle())
    }

    /// Shows an information box with one OK button over `window`, and waits for it to close.
    ///
    /// ```rust,no_run
    /// use aurea::dialog::MessageDialog;
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = aurea::Window::new("Notes", (640, 480))?;
    /// MessageDialog::alert(&window, "Notes", "Saved.")?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn alert(
        window: &Window,
        title: impl Into<String>,
        message: impl Into<String>,
    ) -> AureaResult<()> {
        Self::new(title).message(message).show(window).map(|_| ())
    }

    /// Waits for the person to answer, with no window to belong to: for a program that has none
    /// yet, or whose window is gone, such as one telling why it could not start.
    pub fn show_alone(self) -> AureaResult<MessageChoice> {
        acquire_platform()?;
        let answer = self.run(null_mut());
        release_platform();
        answer
    }

    /// Shows the box over `owner`, a native window handle or null, and waits.
    pub(crate) fn run(self, owner: *mut c_void) -> AureaResult<MessageChoice> {
        let text = |s: &str| c_text(s);
        let title = c_title(self.title.as_str())?;
        let message = text(&self.message)?;
        let answer = unsafe {
            ng_platform_message_box(
                owner,
                self.kind.code(),
                title.as_ptr(),
                message.as_ptr(),
                self.buttons.code(),
            )
        };
        if answer == NG_ERROR_UNSUPPORTED {
            return Err(AureaError::unsupported("message_box"));
        }
        MessageChoice::from_code(answer).ok_or(AureaError::PlatformError(answer))
    }
}
