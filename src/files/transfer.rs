//! Open, save and share, one call on every platform. A desktop dialog answers before the call
//! returns; a phone's picker answers later. Either way `done` hears it on the UI thread.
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

#[cfg(not(any(target_os = "ios", target_os = "android")))]
use crate::dialog::FileDialog;
use crate::files::app_cache_dir;
#[cfg(target_os = "ios")]
use crate::ios as host;
use crate::{AureaError, AureaResult, Rect, Window};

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

/// Has the person pick one file of `extensions` (any file when empty). `parent` is the window a
/// desktop dialog sits over. `done` hears `None` when cancelled.
///
/// ```rust,no_run
/// use aurea::{AureaResult, Window};
///
/// fn main() -> AureaResult<()> {
///     let window = Window::new("App", (400, 300))?;
///     aurea::files::open_one(&["png", "jpg"], Some(&window), |path| {
///         if let Some(path) = path {
///             println!("{}", path.display());
///         }
///     })?;
///     Ok(())
/// }
/// ```
///
/// # Errors
///
/// What the dialog or picker reports when it cannot show; `done` is then not called.
pub fn open_one(
    extensions: &[&str],
    parent: Option<&Window>,
    done: impl FnOnce(Option<PathBuf>) + 'static,
) -> AureaResult<()> {
    pick(extensions, false, parent, |paths| {
        done(paths.into_iter().next());
    })
}

/// Like [`open_one`], for any number of files. `done` hears none when cancelled.
///
/// ```rust,no_run
/// # fn main() -> aurea::AureaResult<()> {
/// aurea::files::open_many(&[], None, |paths| println!("{} files", paths.len()))?;
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// As [`open_one`].
pub fn open_many(
    extensions: &[&str],
    parent: Option<&Window>,
    done: impl FnOnce(Vec<PathBuf>) + 'static,
) -> AureaResult<()> {
    pick(extensions, true, parent, done)
}

/// [`open_one`] and [`open_many`] with the choice as an argument.
#[deprecated(note = "use `open_one` or `open_many`")]
pub fn open(
    extensions: &[&str],
    multiple: bool,
    parent: Option<&Window>,
    done: impl FnOnce(Vec<PathBuf>) + 'static,
) -> AureaResult<()> {
    pick(extensions, multiple, parent, done)
}

fn pick(
    extensions: &[&str],
    multiple: bool,
    parent: Option<&Window>,
    done: impl FnOnce(Vec<PathBuf>) + 'static,
) -> AureaResult<()> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = parent;
        host::pick_files(extensions, multiple, done)
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let mut dialog = FileDialog::new().multiple(multiple);
        if !extensions.is_empty() {
            dialog = dialog.filter("Files", extensions);
        }
        done(dialog.run(parent, FileDialog::OPEN)?);
        Ok(())
    }
}

/// Lets the user save `bytes`, suggesting `name`. `done` hears where it went, or `None` when
/// cancelled. On a phone that is a `content:` URI or a file outside the app; the copy made to hand
/// over is cleaned up after `done`.
///
/// ```rust,no_run
/// use aurea::{AureaResult, Window};
///
/// fn main() -> AureaResult<()> {
///     let window = Window::new("App", (400, 300))?;
///     aurea::files::save("notes.txt", b"hello", Some(&window), |path| {
///         if let Some(path) = path {
///             println!("saved to {}", path.display());
///         }
///     })?;
///     Ok(())
/// }
/// ```
///
/// # Errors
///
/// [`AureaError::ElementOperationFailed`] when `name` has no file name or the copy can't be
/// written, and what the dialog or picker reports when it cannot show. `done` is then not called.
pub fn save(
    name: &str,
    bytes: &[u8],
    parent: Option<&Window>,
    done: impl FnOnce(Option<PathBuf>) + 'static,
) -> AureaResult<()> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = parent;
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
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let Some(path) = FileDialog::new()
            .file_name(name)
            .run(parent, FileDialog::SAVE)?
            .into_iter()
            .next()
        else {
            done(None);
            return Ok(());
        };
        fs::write(&path, bytes).map_err(failed)?;
        done(Some(path));
        Ok(())
    }
}

/// The system's share sheet for `bytes` as a file called `name`. `from` is what an iPad's sheet
/// points at. `done` hears whether it went somewhere, as far as the platform says.
///
/// ```rust,no_run
/// # fn main() -> aurea::AureaResult<()> {
/// aurea::files::share("notes.txt", b"hello", None, |went| println!("shared: {went}"))?;
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// [`AureaError::Unsupported`] on the desktop, which has no share sheet here, and what the sheet
/// reports when it cannot show. `done` is then not called.
pub fn share(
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
