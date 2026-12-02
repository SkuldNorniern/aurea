//! The platform's dialogs: open, save and pick a folder, message boxes, and the colour chooser.
//! Each one blocks until the person answers. Needs the `dialog` feature. On iOS and Android they
//! return an unsupported error; use `files` there.
//!
//! ```rust,no_run
//! use aurea::dialog::{FileDialog, MessageButtons, MessageDialog};
//!
//! # fn main() -> aurea::AureaResult<()> {
//! let window = aurea::Window::new("Notes", 640, 480)?;
//! let picked = FileDialog::new()
//!     .title("Open note")
//!     .filter("Text", &["txt", "md"])
//!     .open(&window)?;
//! if let Some(path) = picked.first() {
//!     let answer = MessageDialog::new("Notes")
//!         .message(format!("Open {}?", path.display()))
//!         .buttons(MessageButtons::YesNo)
//!         .show(&window)?;
//!     println!("{answer:?}");
//! }
//! # Ok(())
//! # }
//! ```

use crate::ffi::{c_text, c_title};
use crate::window::{acquire_platform, release_platform};
use std::ffi::c_void;
use std::ffi::{CStr, CString, c_char, c_int, c_uint};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use crate::ffi::NG_ERROR_UNSUPPORTED;

#[cfg(not(feature = "dialog"))]
mod off;
#[cfg(feature = "dialog")]
mod on;
#[cfg(not(feature = "dialog"))]
use off::*;
#[cfg(feature = "dialog")]
use on::*;

/// Whether the native dialogs are built in.
pub(crate) const fn built() -> bool {
    cfg!(feature = "dialog")
}
use crate::render::Color;
use crate::{AureaError, AureaResult, Platform, Window};

const OPEN: c_int = 0;
const SAVE: c_int = 1;
const FOLDER: c_int = 2;

/// A file dialog to set up, then show with [`open`](Self::open), [`save`](Self::save) or
/// [`pick_folder`](Self::pick_folder). Each shows over the window it is given.
#[derive(Clone, Debug, Default)]
pub struct FileDialog {
    title: String,
    filters: String,
    file_name: String,
    directory: Option<PathBuf>,
    multiple: bool,
}

impl FileDialog {
    /// Starts a dialog with no title, filters or folder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the dialog title.
    pub fn title(mut self, title: &str) -> Self {
        self.title = title.to_string();
        self
    }

    /// Adds a filter called `name` that shows files with one of `extensions`, such as `"md"`.
    /// Leading dots are dropped. Filters stack in the order added; `|`, `;` and newlines in
    /// `name` or an extension become spaces.
    pub fn filter(mut self, name: &str, extensions: &[&str]) -> Self {
        let clean = |s: &str| s.replace(['|', '\n', ';'], " ");
        if !self.filters.is_empty() {
            self.filters.push('\n');
        }
        self.filters.push_str(&clean(name));
        self.filters.push('|');
        let exts: Vec<String> = extensions
            .iter()
            .map(|e| clean(e.trim_start_matches('.')))
            .collect();
        self.filters.push_str(&exts.join(";"));
        self
    }

    /// The name a save dialog starts with, such as `"untitled.txt"`.
    pub fn file_name(mut self, name: &str) -> Self {
        self.file_name = name.to_string();
        self
    }

    /// The folder it opens in.
    pub fn directory(mut self, directory: &Path) -> Self {
        self.directory = Some(directory.to_path_buf());
        self
    }

    /// Lets an open dialog take several files.
    pub fn multiple(mut self, multiple: bool) -> Self {
        self.multiple = multiple;
        self
    }

    /// The files chosen to open; empty when cancelled. Several only with [`Self::multiple`]. An
    /// error for a platform with no such dialog says so with [`AureaError::is_unsupported`].
    ///
    /// ```rust,no_run
    /// use aurea::dialog::FileDialog;
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = aurea::Window::new("Notes", 640, 480)?;
    /// let files = FileDialog::new()
    ///     .title("Open")
    ///     .filter("Images", &["png", "jpg"])
    ///     .multiple(true)
    ///     .open(&window)?;
    /// for file in files {
    ///     println!("{}", file.display());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn open(&self, parent: &Window) -> AureaResult<Vec<PathBuf>> {
        self.run(Some(parent), OPEN)
    }

    /// [`Self::open`] over `parent` if there is one.
    #[cfg_attr(
        any(target_os = "ios", target_os = "android", not(feature = "files")),
        allow(dead_code)
    )]
    pub(crate) fn open_over(&self, parent: Option<&Window>) -> AureaResult<Vec<PathBuf>> {
        self.run(parent, OPEN)
    }

    /// [`Self::save`] over `parent` if there is one.
    #[cfg_attr(
        any(target_os = "ios", target_os = "android", not(feature = "files")),
        allow(dead_code)
    )]
    pub(crate) fn save_over(&self, parent: Option<&Window>) -> AureaResult<Option<PathBuf>> {
        Ok(self.run(parent, SAVE)?.into_iter().next())
    }

    /// Where to save; `None` when cancelled.
    ///
    /// ```rust,no_run
    /// use aurea::dialog::FileDialog;
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = aurea::Window::new("Notes", 640, 480)?;
    /// let target = FileDialog::new()
    ///     .file_name("untitled.txt")
    ///     .save(&window)?;
    /// if let Some(path) = target {
    ///     println!("save to {}", path.display());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn save(&self, parent: &Window) -> AureaResult<Option<PathBuf>> {
        Ok(self.run(Some(parent), SAVE)?.into_iter().next())
    }

    /// The folder chosen; `None` when cancelled.
    ///
    /// ```rust,no_run
    /// use aurea::dialog::FileDialog;
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = aurea::Window::new("Notes", 640, 480)?;
    /// let folder = FileDialog::new().title("Pick a folder").pick_folder(&window)?;
    /// # let _ = folder;
    /// # Ok(())
    /// # }
    /// ```
    pub fn pick_folder(&self, parent: &Window) -> AureaResult<Option<PathBuf>> {
        Ok(self.run(Some(parent), FOLDER)?.into_iter().next())
    }

    fn run(&self, parent: Option<&Window>, kind: c_int) -> AureaResult<Vec<PathBuf>> {
        // Phones use document pickers in `files`. An empty list here would read as a cancel.
        if !built() || cfg!(any(target_os = "ios", target_os = "android")) {
            return Err(AureaError::unsupported("file_dialog"));
        }
        let text = |s: &str| c_text(s);
        let title = c_title(self.title.as_str())?;
        let filters = text(&self.filters)?;
        let name = text(&self.file_name)?;
        let directory = directory_text(self.directory.as_deref())?;
        let window = parent.map_or(null_mut(), Window::handle);
        let raw = unsafe {
            ng_platform_file_dialog(
                window,
                kind,
                title.as_ptr(),
                filters.as_ptr(),
                name.as_ptr(),
                directory.as_ptr(),
                c_int::from(self.multiple),
            )
        };
        if raw.is_null() {
            return Ok(Vec::new());
        }
        let paths = unsafe { path_list(raw) };
        unsafe { ng_platform_free_dialog_paths(raw) };
        Ok(paths)
    }
}

/// How a message box looks: its icon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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

/// A message box to set up, then show with [`show`](Self::show).
#[derive(Clone, Debug)]
pub struct MessageDialog {
    title: String,
    message: String,
    kind: MessageKind,
    buttons: MessageButtons,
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
    /// let window = aurea::Window::new("Notes", 640, 480)?;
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
        self.ask(window.handle())
    }

    /// Waits for the person to answer, with no window to belong to: for a program that has none
    /// yet, or whose window is gone, such as one telling why it could not start.
    pub fn show_alone(self) -> AureaResult<MessageChoice> {
        acquire_platform()?;
        let answer = self.ask(null_mut());
        release_platform();
        answer
    }

    fn ask(self, owner: *mut c_void) -> AureaResult<MessageChoice> {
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
            return Err(AureaError::Unsupported {
                operation: "message_box",
                platform: Platform::current(),
            });
        }
        MessageChoice::from_code(answer).ok_or(AureaError::PlatformError(answer))
    }
}

/// A colour chooser to set up, then show with [`show`](Self::show).
#[derive(Clone, Debug)]
pub struct ColorDialog {
    title: String,
    start: Color,
    alpha: bool,
}

impl Default for ColorDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl ColorDialog {
    /// Starts at opaque black, with the alpha option off.
    pub fn new() -> Self {
        Self {
            title: String::new(),
            start: Color::rgb(0, 0, 0),
            alpha: false,
        }
    }

    /// The window title.
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    /// The colour shown first.
    pub fn color(mut self, start: Color) -> Self {
        self.start = start;
        self
    }

    /// Lets the person pick opacity where the platform can. Windows has no opacity in its
    /// chooser, so it ignores this and returns the starting colour's alpha.
    pub fn alpha(mut self, alpha: bool) -> Self {
        self.alpha = alpha;
        self
    }

    /// Shows the chooser over `window`, and waits for the person to pick. `None` when they cancel,
    /// including by closing the chooser.
    ///
    /// ```rust,no_run
    /// use aurea::{Color, dialog::ColorDialog};
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = aurea::Window::new("Paint", 640, 480)?;
    /// if let Some(color) = ColorDialog::new()
    ///     .title("Brush colour")
    ///     .color(Color::rgb(255, 0, 0))
    ///     .show(&window)?
    /// {
    ///     println!("{color:?}");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn show(self, window: &Window) -> AureaResult<Option<Color>> {
        let title = c_title(self.title)?;
        let mut picked: c_uint = 0;
        let answer = unsafe {
            ng_platform_color_dialog(
                window.handle(),
                title.as_ptr(),
                argb_of(self.start),
                c_int::from(self.alpha),
                &mut picked,
            )
        };
        match answer {
            1 => Ok(Some(color_of(picked))),
            0 => Ok(None),
            NG_ERROR_UNSUPPORTED => Err(AureaError::unsupported("color_dialog")),
            code => Err(AureaError::PlatformError(code)),
        }
    }
}

/// Reads the paths a native dialog returns: each ends in a NUL and an empty one ends the list, so
/// a file name with a line break in it survives.
///
/// # Safety
///
/// `raw` must point at such a list.
pub(crate) unsafe fn path_list(raw: *const c_char) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut at = raw;
    loop {
        let bytes = unsafe { CStr::from_ptr(at) }.to_bytes();
        if bytes.is_empty() {
            return paths;
        }
        paths.push(path_from_bytes(bytes));
        at = unsafe { at.add(bytes.len() + 1) };
    }
}

/// The folder for the native side: its file-system bytes, which on Unix need not be UTF-8.
fn directory_text(directory: Option<&Path>) -> AureaResult<CString> {
    c_text(directory.map(path_bytes).unwrap_or_default())
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn path_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().into_owned().into_bytes()
}

/// A Unix file name is bytes, not necessarily UTF-8; elsewhere the platform hands over UTF-8.
#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

fn argb_of(color: Color) -> c_uint {
    u32::from_be_bytes([color.a, color.r, color.g, color.b])
}

fn color_of(argb: c_uint) -> Color {
    let [a, r, g, b] = argb.to_be_bytes();
    Color::rgba(r, g, b, a)
}

#[cfg(test)]
#[cfg(feature = "dialog")]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_folder_that_is_not_utf8_reaches_the_native_side_as_it_is() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let folder = Path::new(OsStr::from_bytes(b"/tmp/caf\xe9"));
        let text = directory_text(Some(folder)).expect("text");
        assert_eq!(text.as_bytes(), b"/tmp/caf\xe9");
        assert_eq!(directory_text(None).expect("none").as_bytes(), b"");
    }

    #[test]
    fn a_line_break_in_a_file_name_survives() {
        let list = b"/tmp/a\nb.txt\0/tmp/c.txt\0\0";
        let paths = unsafe { path_list(list.as_ptr().cast()) };
        assert_eq!(
            paths,
            vec![PathBuf::from("/tmp/a\nb.txt"), PathBuf::from("/tmp/c.txt")]
        );
    }

    #[cfg(all(windows, feature = "dialog"))]
    #[test]
    fn old_windows_dialog_results_become_path_lists() {
        unsafe extern "C" {
            fn ng_windows_legacy_dialog_paths(buffer: *const u16) -> *mut c_char;
        }
        let read = |buffer: &str| {
            let wide: Vec<u16> = buffer.encode_utf16().collect();
            let raw = unsafe { ng_windows_legacy_dialog_paths(wide.as_ptr()) };
            if raw.is_null() {
                return Vec::new();
            }
            let paths = unsafe { path_list(raw) };
            unsafe { ng_platform_free_dialog_paths(raw) };
            paths
        };
        assert_eq!(
            read("C:\\a 한.txt\0\0"),
            vec![PathBuf::from("C:\\a 한.txt")]
        );
        assert_eq!(
            read("C:\\dir\0a.txt\0b.txt\0\0"),
            vec![
                PathBuf::from("C:\\dir\\a.txt"),
                PathBuf::from("C:\\dir\\b.txt")
            ]
        );
        assert_eq!(
            read("C:\\\0a\0b\0\0"),
            vec![PathBuf::from("C:\\a"), PathBuf::from("C:\\b")]
        );
        assert!(read("\0\0").is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn gtk_filters_ignore_case_and_saves_take_the_filter_extension() {
        unsafe extern "C" {
            fn ng_linux_filter_pattern(ext: *const c_char) -> *mut c_char;
            fn ng_linux_with_extension(path: *const c_char, ext: *const c_char) -> *mut c_char;
        }
        let take = |raw: *mut c_char| {
            let out = unsafe { CStr::from_ptr(raw) }
                .to_string_lossy()
                .into_owned();
            unsafe { ng_platform_free_dialog_paths(raw) };
            out
        };
        let pattern = |ext: &CStr| take(unsafe { ng_linux_filter_pattern(ext.as_ptr()) });
        assert_eq!(pattern(c"png"), "*.[pP][nN][gG]");
        assert_eq!(pattern(c"mp3"), "*.[mM][pP]3");
        assert_eq!(pattern(c"*"), "*");
        let named = |path: &CStr, ext: &CStr| {
            take(unsafe { ng_linux_with_extension(path.as_ptr(), ext.as_ptr()) })
        };
        assert_eq!(named(c"/tmp/a", c"png"), "/tmp/a.png");
        assert_eq!(named(c"/tmp/a.jpg", c"png"), "/tmp/a.jpg");
        assert_eq!(named(c"/tmp.d/a", c"png"), "/tmp.d/a.png");
        assert_eq!(named(c"/tmp/a", c"*"), "/tmp/a");
        assert_eq!(named(c"/tmp/a", c""), "/tmp/a");
    }

    #[test]
    fn filters_are_written_one_per_line() {
        let d = FileDialog::new()
            .filter("Images", &["png", ".jpg"])
            .filter("All files", &["*"]);
        assert_eq!(d.filters, "Images|png;jpg\nAll files|*");
    }

    #[test]
    fn separators_in_names_cannot_break_the_list() {
        let d = FileDialog::new().filter("A|B\nC", &["x;y"]);
        assert_eq!(d.filters, "A B C|x y");
    }

    #[test]
    fn message_kinds_and_buttons_are_numbered_as_native() {
        assert_eq!(
            [MessageKind::Info, MessageKind::Warning, MessageKind::Error].map(MessageKind::code),
            [0, 1, 2]
        );
        assert_eq!(
            [
                MessageButtons::Ok,
                MessageButtons::OkCancel,
                MessageButtons::YesNo,
                MessageButtons::SaveDiscardCancel,
            ]
            .map(MessageButtons::code),
            [0, 1, 2, 3]
        );
    }

    #[test]
    fn message_choices_come_back_as_native_numbers() {
        assert_eq!(
            [0, 1, 2, 3, 4, 5, 6, -1].map(MessageChoice::from_code),
            [
                Some(MessageChoice::Ok),
                Some(MessageChoice::Cancel),
                Some(MessageChoice::Yes),
                Some(MessageChoice::No),
                Some(MessageChoice::Save),
                Some(MessageChoice::Discard),
                None,
                None,
            ]
        );
    }

    #[test]
    fn colours_are_packed_as_argb_words() {
        assert_eq!(argb_of(Color::rgba(0x11, 0x22, 0x33, 0x44)), 0x4411_2233);
        assert_eq!(argb_of(Color::rgb(0, 0, 0)), 0xFF00_0000);
    }

    #[test]
    fn argb_words_come_back_as_colours() {
        assert_eq!(color_of(0x4411_2233), Color::rgba(0x11, 0x22, 0x33, 0x44));
        assert_eq!(color_of(0x00FF_8000), Color::rgba(0xFF, 0x80, 0x00, 0x00));
        let c = Color::rgba(9, 8, 7, 6);
        assert_eq!(color_of(argb_of(c)), c);
    }

    #[test]
    fn colour_dialog_starts_at_black_without_alpha() {
        let d = ColorDialog::new();
        assert_eq!(d.start, Color::rgb(0, 0, 0));
        assert!(!d.alpha);
        let d = d.color(Color::rgba(1, 2, 3, 4)).alpha(true).title("Pick");
        assert_eq!(
            (d.start, d.alpha, d.title.as_str()),
            (Color::rgba(1, 2, 3, 4), true, "Pick")
        );
    }
}
