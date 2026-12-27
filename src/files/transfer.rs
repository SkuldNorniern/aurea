//! Open, save and share, one call on every platform. The answer is a [`Task`], read on the UI
//! thread once the person has given it.
//!
//! What a phone's picker hands over is a copy the app may keep, so no access has to be held open.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;
#[cfg(any(target_os = "ios", target_os = "android"))]
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

#[cfg(target_os = "android")]
use crate::android as host;

#[cfg(all(
    not(any(target_os = "ios", target_os = "android")),
    feature = "ui-core"
))]
use crate::app::current_window;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use crate::dialog::FileDialog;
use crate::files::app_cache_dir;
#[cfg(target_os = "ios")]
use crate::ios as host;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use crate::task::after_frame;
use crate::task::{Task, later};
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use crate::window::WindowId;
use crate::{AureaError, AureaResult, Rect, Window};
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use std::{
    ffi::{c_int, c_void},
    ptr::null_mut,
};

#[cfg_attr(
    not(any(test, target_os = "ios", target_os = "android")),
    allow(dead_code)
)]
static STAGED: AtomicU64 = AtomicU64::new(0);

/// A folder of its own in the app's cache holding `bytes` as `name`.
#[cfg_attr(
    not(any(test, target_os = "ios", target_os = "android")),
    allow(dead_code)
)]
fn stage(name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    let root = app_cache_dir().unwrap_or_else(env::temp_dir);
    stage_in(&root, name, bytes)
}

/// [`stage`] under `root`. A copy that fails to write leaves no folder behind.
#[cfg_attr(
    not(any(test, target_os = "ios", target_os = "android")),
    allow(dead_code)
)]
fn stage_in(root: &Path, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    let file = Path::new(name)
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let n = STAGED.fetch_add(1, Ordering::Relaxed);
    let folder = root.join(format!("aurea-out-{}-{n}", process::id()));
    fs::create_dir_all(&folder)?;
    let path = folder.join(file);
    if let Err(error) = fs::write(&path, bytes) {
        let _ = fs::remove_dir_all(&folder);
        return Err(error);
    }
    Ok(path)
}

/// Removes what [`stage`] made.
#[cfg_attr(
    not(any(test, target_os = "ios", target_os = "android")),
    allow(dead_code)
)]
fn unstage(path: &Path) {
    if let Some(folder) = path.parent()
        && let Err(error) = fs::remove_dir_all(folder)
    {
        log::warn!("{}: {error}", folder.display());
    }
}

/// The copy the last Android share left for the receiving app. The next share removes it.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
static SHARED: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Keeps `path` as the last shared copy and removes the one before it.
#[cfg_attr(not(any(test, target_os = "android")), allow(dead_code))]
fn keep_shared(slot: &Mutex<Option<PathBuf>>, path: PathBuf) {
    let old = slot
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .replace(path);
    if let Some(old) = old {
        unstage(&old);
    }
}

fn failed(_: io::Error) -> AureaError {
    AureaError::ElementOperationFailed
}

/// Has the person pick one file of `extensions` (any file when empty). The task gives `None` when
/// cancelled. `parent` is the window a desktop dialog sits over; `None` in
/// [`App::draw`](crate::app::App::draw) means the app's window.
///
/// The dialog shows on the event loop's next turn, so this can be called while drawing. An app
/// keeps the task and reads it in a later frame:
///
/// ```rust,no_run
/// # fn main() -> aurea::AureaResult<()> {
/// let picking = aurea::files::open_one(&["png", "jpg"], None)?;
/// // each frame after
/// if let Some(Some(path)) = picking.try_take() {
///     println!("{}", path.display());
/// }
/// # Ok(())
/// # }
/// ```
///
/// Dropping the task leaves the dialog up and loses its answer.
///
/// # Errors
///
/// What the dialog or picker reports when it cannot show.
pub fn open_one(
    extensions: &[&str],
    parent: Option<&Window>,
) -> AureaResult<Task<Option<PathBuf>>> {
    let (answer, task) = later();
    ask_files(extensions, false, parent, |paths| {
        answer.give(paths.into_iter().next());
    })?;
    Ok(task)
}

/// Like [`open_one`], for any number of files. The task gives none when cancelled.
///
/// ```rust,no_run
/// # fn main() -> aurea::AureaResult<()> {
/// let picking = aurea::files::open_many(&[], None)?;
/// // each frame after
/// if let Some(paths) = picking.try_take() {
///     println!("{} files", paths.len());
/// }
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// As [`open_one`].
pub fn open_many(extensions: &[&str], parent: Option<&Window>) -> AureaResult<Task<Vec<PathBuf>>> {
    let (answer, task) = later();
    ask_files(extensions, true, parent, |paths| answer.give(paths))?;
    Ok(task)
}

/// The closure form of [`open_one`] and [`open_many`]. On the desktop `done` runs before this
/// returns.
#[deprecated(since = "0.2.0", note = "use `open_one` or `open_many`")]
pub fn open(
    extensions: &[&str],
    multiple: bool,
    parent: Option<&Window>,
    done: impl FnOnce(Vec<PathBuf>) + 'static,
) -> AureaResult<()> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = parent;
        check_extensions(extensions)?;
        host::pick_files(extensions, multiple, done)
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        done(open_dialog(extensions, multiple).run(parent, FileDialog::OPEN)?);
        Ok(())
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn open_dialog(extensions: &[&str], multiple: bool) -> FileDialog {
    let dialog = FileDialog::new().multiple(multiple);
    if extensions.is_empty() {
        dialog
    } else {
        dialog.filter("Files", extensions)
    }
}

/// A phone's picker would drop a type with a NUL in it without a word.
#[cfg(any(target_os = "ios", target_os = "android"))]
fn check_extensions(extensions: &[&str]) -> AureaResult<()> {
    if extensions.iter().any(|extension| extension.contains('\0')) {
        return Err(AureaError::InvalidText);
    }
    Ok(())
}

/// Answers on a later turn of the loop, everywhere.
fn ask_files(
    extensions: &[&str],
    multiple: bool,
    parent: Option<&Window>,
    done: impl FnOnce(Vec<PathBuf>) + 'static,
) -> AureaResult<()> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = parent;
        check_extensions(extensions)?;
        host::pick_files(extensions, multiple, done)
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let dialog = open_dialog(extensions, multiple);
        later_dialog(dialog, parent, FileDialog::OPEN, |picked| {
            done(picked.unwrap_or_else(|e| {
                log::warn!("file dialog: {e}");
                Vec::new()
            }));
        })
    }
}

/// Shows `dialog` once the caller has returned, so a frame or hook may ask for one.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn later_dialog(
    dialog: FileDialog,
    parent: Option<&Window>,
    kind: c_int,
    done: impl FnOnce(AureaResult<Vec<PathBuf>>) + 'static,
) -> AureaResult<()> {
    dialog.check()?;
    let owner = parent.map(|window| (window.handle() as usize, window.id()));
    #[cfg(feature = "ui-core")]
    let owner =
        owner.or_else(|| current_window().map(|window| (window.handle() as usize, window.id())));
    after_frame(move || {
        let handle = match owner {
            Some((handle, id)) => {
                let handle = handle as *mut c_void;
                // a window closed meanwhile takes its question with it
                if WindowId::of_handle(handle) != Some(id) {
                    return done(Ok(Vec::new()));
                }
                handle
            }
            None => null_mut(),
        };
        done(dialog.run_over(handle, kind));
    });
    Ok(())
}

/// Lets the user save `bytes`, suggesting `name`. The task gives where it went, `None` when
/// cancelled, or why writing there failed. On a phone that is a `content:` URI or a file outside
/// the app. `parent` is as for [`open_one`].
///
/// ```rust,no_run
/// # fn main() -> aurea::AureaResult<()> {
/// let saving = aurea::files::save_as("notes.txt", b"hello", None)?;
/// // each frame after
/// if let Some(Ok(Some(path))) = saving.try_take() {
///     println!("saved to {}", path.display());
/// }
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// [`AureaError::ElementOperationFailed`] when `name` has no file name or a phone's copy can't be
/// written, and what the dialog or picker reports when it cannot show.
pub fn save_as(
    name: &str,
    bytes: &[u8],
    parent: Option<&Window>,
) -> AureaResult<Task<AureaResult<Option<PathBuf>>>> {
    let (answer, task) = later();
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = parent;
        export_bytes(name, bytes, |went| answer.give(Ok(went)))?;
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let bytes = bytes.to_vec();
        let dialog = FileDialog::new().file_name(name);
        later_dialog(dialog, parent, FileDialog::SAVE, move |picked| {
            answer.give(picked.and_then(|paths| write_first(paths, &bytes)));
        })?;
    }
    Ok(task)
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn write_first(paths: Vec<PathBuf>, bytes: &[u8]) -> AureaResult<Option<PathBuf>> {
    let Some(path) = paths.into_iter().next() else {
        return Ok(None);
    };
    fs::write(&path, bytes).map_err(failed)?;
    Ok(Some(path))
}

/// The closure form of [`save_as`]. On the desktop `done` runs before this returns, and a failed
/// write is returned here instead.
#[deprecated(since = "0.2.0", note = "use `save_as`")]
pub fn save(
    name: &str,
    bytes: &[u8],
    parent: Option<&Window>,
    done: impl FnOnce(Option<PathBuf>) + 'static,
) -> AureaResult<()> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = parent;
        export_bytes(name, bytes, done)
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let picked = FileDialog::new()
            .file_name(name)
            .run(parent, FileDialog::SAVE)?;
        done(write_first(picked, bytes)?);
        Ok(())
    }
}

/// Has the person pick where a copy of `bytes` goes.
#[cfg(any(target_os = "ios", target_os = "android"))]
fn export_bytes(
    name: &str,
    bytes: &[u8],
    done: impl FnOnce(Option<PathBuf>) + 'static,
) -> AureaResult<()> {
    let staged = stage(name, bytes).map_err(failed)?;
    let copy = staged.clone();
    let answered = move |went: Vec<PathBuf>| {
        done(went.into_iter().next());
        unstage(&copy);
    };
    let shown = host::export_files(slice::from_ref(&staged), answered);
    if shown.is_err() {
        unstage(&staged);
    }
    shown
}

/// The system's share sheet for `bytes` as a file called `name`. `from` is what an iPad's sheet
/// points at. The task gives whether it went somewhere, as far as the platform says.
///
/// ```rust,no_run
/// # fn main() -> aurea::AureaResult<()> {
/// let sharing = aurea::files::share_file("notes.txt", b"hello", None)?;
/// // each frame after
/// if let Some(went) = sharing.try_take() {
///     println!("shared: {went}");
/// }
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// [`AureaError::Unsupported`] on the desktop, which has no share sheet here, and what the sheet
/// reports when it cannot show.
pub fn share_file(name: &str, bytes: &[u8], from: Option<Rect>) -> AureaResult<Task<bool>> {
    let (answer, task) = later();
    share_bytes(name, bytes, from, |went| answer.give(went))?;
    Ok(task)
}

/// The closure form of [`share_file`].
#[deprecated(since = "0.2.0", note = "use `share_file`")]
pub fn share(
    name: &str,
    bytes: &[u8],
    from: Option<Rect>,
    done: impl FnOnce(bool) + 'static,
) -> AureaResult<()> {
    share_bytes(name, bytes, from, done)
}

fn share_bytes(
    name: &str,
    bytes: &[u8],
    from: Option<Rect>,
    done: impl FnOnce(bool) + 'static,
) -> AureaResult<()> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let staged = stage(name, bytes).map_err(failed)?;
        let copy = staged.clone();
        let answered = move |went: bool| {
            done(went);
            // Android answers as the sheet opens, while another app may still read the file.
            #[cfg(target_os = "ios")]
            unstage(&copy);
            #[cfg(target_os = "android")]
            let _ = &copy; // kept until the next share, by `keep_shared`
        };
        let shown = host::share_files(slice::from_ref(&staged), from, answered);
        if shown.is_err() {
            unstage(&staged);
        }
        #[cfg(target_os = "android")]
        if shown.is_ok() {
            keep_shared(&SHARED, staged);
        }
        shown
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let _ = (name, bytes, from, done);
        Err(AureaError::unsupported("share"))
    }
}

/// Lets the person save copies of `paths` outside the app. The task gives where they went, none
/// when cancelled.
///
/// # Errors
///
/// [`AureaError::ElementOperationFailed`] when `paths` is empty or the picker cannot show.
#[cfg(any(target_os = "ios", target_os = "android"))]
pub fn export(paths: &[PathBuf]) -> AureaResult<Task<Vec<PathBuf>>> {
    let (answer, task) = later();
    host::export_files(paths, |went| answer.give(went))?;
    Ok(task)
}

/// The share sheet for files already on disk, as [`share_file`].
///
/// # Errors
///
/// [`AureaError::ElementOperationFailed`] when `paths` is empty or the sheet cannot show.
#[cfg(any(target_os = "ios", target_os = "android"))]
pub fn share_paths(paths: &[PathBuf], from: Option<Rect>) -> AureaResult<Task<bool>> {
    let (answer, task) = later();
    host::share_files(paths, from, |went| answer.give(went))?;
    Ok(task)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_staged_copy_keeps_only_the_file_name_and_cleans_up() {
        let path = stage("../../not/here/report.lpaint", b"bytes").expect("stage");
        assert_eq!(
            path.file_name().and_then(|n| n.to_str()),
            Some("report.lpaint")
        );
        assert_eq!(fs::read(&path).expect("read"), b"bytes");
        let folder = path.parent().expect("folder").to_path_buf();
        unstage(&path);
        assert!(!folder.exists());
        assert!(stage("..", b"x").is_err(), "no file name");
    }

    #[test]
    fn a_new_share_removes_the_copy_before_it() {
        let slot = Mutex::new(None);
        let first = stage("first.txt", b"1").expect("stage");
        let second = stage("second.txt", b"2").expect("stage");
        keep_shared(&slot, first.clone());
        keep_shared(&slot, second.clone());
        assert!(!first.exists(), "the older copy goes");
        assert!(second.exists(), "the latest stays for the receiving app");
        unstage(&second);
    }

    #[test]
    fn a_copy_that_cannot_be_written_leaves_no_folder() {
        let root = env::temp_dir().join(format!("aurea-stage-{}", process::id()));
        fs::create_dir_all(&root).expect("root");
        let too_long = "x".repeat(400);
        assert!(stage_in(&root, &too_long, b"x").is_err());
        let left = fs::read_dir(&root).expect("read").count();
        let _ = fs::remove_dir_all(&root);
        assert_eq!(left, 0, "an empty folder was left behind");
    }
}
