//! The file dialogs: open, save and pick a folder.

use super::{built, ng_platform_file_dialog, ng_platform_free_dialog_paths};
use crate::ffi::{c_text, c_title};
use crate::window::require_ui;
use crate::{AureaError, AureaResult, Window};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

/// A file dialog to set up, then show with [`open`](Self::open), [`save`](Self::save) or
/// [`pick_folder`](Self::pick_folder). Each shows over the window it is given.
#[must_use = "a dialog shows only when asked to"]
#[derive(Clone, Debug, Default)]
pub struct FileDialog {
    title: String,
    filters: String,
    file_name: String,
    directory: Option<PathBuf>,
    multiple: bool,
}

impl FileDialog {
    /// The native code of an open dialog.
    pub(crate) const OPEN: c_int = 0;
    /// The native code of a save dialog.
    pub(crate) const SAVE: c_int = 1;
    /// The native code of a folder picker.
    pub(crate) const FOLDER: c_int = 2;

    /// Starts a dialog with no title, filters or folder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the dialog title.
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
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
    pub fn file_name(mut self, name: impl Into<String>) -> Self {
        self.file_name = name.into();
        self
    }

    /// The folder it opens in.
    pub fn directory(mut self, directory: impl AsRef<Path>) -> Self {
        self.directory = Some(directory.as_ref().to_path_buf());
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
    /// let window = aurea::Window::new("Notes", (640, 480))?;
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
        self.run(Some(parent), Self::OPEN)
    }

    /// The one file chosen to open; `None` when cancelled. For a dialog that takes a single file.
    pub fn open_one(&self, parent: &Window) -> AureaResult<Option<PathBuf>> {
        Ok(self.run(Some(parent), Self::OPEN)?.into_iter().next())
    }

    /// Where to save; `None` when cancelled.
    ///
    /// ```rust,no_run
    /// use aurea::dialog::FileDialog;
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = aurea::Window::new("Notes", (640, 480))?;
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
        Ok(self.run(Some(parent), Self::SAVE)?.into_iter().next())
    }

    /// The folder chosen; `None` when cancelled.
    ///
    /// ```rust,no_run
    /// use aurea::dialog::FileDialog;
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = aurea::Window::new("Notes", (640, 480))?;
    /// let folder = FileDialog::new().title("Pick a folder").pick_folder(&window)?;
    /// # let _ = folder;
    /// # Ok(())
    /// # }
    /// ```
    pub fn pick_folder(&self, parent: &Window) -> AureaResult<Option<PathBuf>> {
        Ok(self.run(Some(parent), Self::FOLDER)?.into_iter().next())
    }

    /// Shows the dialog as `kind`, over `parent` when there is one. Empty when cancelled.
    pub(crate) fn run(&self, parent: Option<&Window>, kind: c_int) -> AureaResult<Vec<PathBuf>> {
        self.check()?;
        self.run_over(parent.map_or(null_mut(), Window::handle), kind)
    }

    /// Whether a dialog can show from here, with these texts.
    pub(crate) fn check(&self) -> AureaResult<()> {
        // Phones use document pickers in `files`. An empty list here would read as a cancel.
        if !built() || cfg!(any(target_os = "ios", target_os = "android")) {
            return Err(AureaError::unsupported("file_dialog"));
        }
        // a window cannot leave the UI thread, but `files::open` may name none
        require_ui()?;
        self.texts().map(drop)
    }

    /// The strings the native dialog takes; an error for a NUL in one.
    fn texts(&self) -> AureaResult<Texts> {
        Ok(Texts {
            title: c_title(self.title.as_str())?,
            filters: c_text(self.filters.as_str())?,
            name: c_text(self.file_name.as_str())?,
            directory: directory_text(self.directory.as_deref())?,
        })
    }

    /// [`Self::run`] over the window with this handle, or none when null.
    pub(crate) fn run_over(&self, window: *mut c_void, kind: c_int) -> AureaResult<Vec<PathBuf>> {
        let Texts {
            title,
            filters,
            name,
            directory,
        } = self.texts()?;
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

/// What a native dialog takes, as C strings.
struct Texts {
    title: CString,
    filters: CString,
    name: CString,
    directory: CString,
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

#[cfg(test)]
#[cfg(feature = "dialog")]
mod tests {
    use super::*;

    #[test]
    fn a_nul_is_an_error_rather_than_a_dialog() {
        assert!(FileDialog::new().file_name("a\0b").texts().is_err());
        assert!(
            FileDialog::new()
                .filter("Files", &["p\0ng"])
                .texts()
                .is_err()
        );
        assert!(FileDialog::new().title("a\0b").texts().is_err());
        assert!(FileDialog::new().file_name("a.png").texts().is_ok());
    }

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
    fn separators_in_names_cannot_break_the_list() {
        let d = FileDialog::new().filter("A|B\nC", &["x;y"]);
        assert_eq!(d.filters, "A B C|x y");
    }
}
