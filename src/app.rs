//! An app that draws its own UI: a struct with [`App`], started by [`run`].
//!
//! # Identity
//!
//! The app's name, id, organization and version come from its `[package.metadata.aurea]` table. Its `build.rs` calls `aurea_build::identity()`, and
//! its `main` hands [`identity!`](crate::identity) to [`set_identity`] before anything reads it:
//!
//! ```rust,no_run
//! aurea::app::set_identity(aurea::identity!());
//! let folder = aurea::files::app_data_dir();
//! ```
//!
//! Documents the app is asked to open, from any platform, come through [`take_opened`].

use std::env;
use std::ffi::OsString;
use std::mem;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

#[cfg(feature = "ui-core")]
mod host;
#[cfg(all(
    not(any(target_os = "ios", target_os = "android")),
    feature = "single-instance"
))]
mod instance;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod quit;
#[cfg(feature = "ui-core")]
mod run;

#[cfg(all(
    not(any(target_os = "ios", target_os = "android")),
    feature = "single-instance"
))]
pub use instance::single_instance;

/// Whether this is the one running copy of the app: always, as Android and iOS run one copy of an
/// app themselves.
#[cfg(all(
    any(target_os = "ios", target_os = "android"),
    feature = "single-instance"
))]
pub fn single_instance() -> bool {
    true
}
#[cfg(all(target_os = "android", feature = "ui-core"))]
pub(crate) use host::HostState;
#[cfg(feature = "ui-core")]
pub use host::{App, Context, WindowOptions};
#[cfg(all(any(target_os = "ios", target_os = "android"), feature = "ui-core"))]
pub(crate) use host::{Call, Hosted, Pending, Waiting, apply_on_phone};
#[cfg(all(target_os = "ios", feature = "ui-core"))]
pub(crate) use host::{FromFn, Runner};
#[cfg(all(target_os = "ios", feature = "ui-core"))]
pub(crate) use ios::command;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub use quit::{QuitReason, answer_quit, on_quit_request, set_quit_hold_text};
#[cfg(all(
    not(any(target_os = "ios", target_os = "android")),
    feature = "ui-core"
))]
pub(crate) use run::command;
#[cfg(all(not(any(target_os = "ios", target_os = "android")), feature = "files"))]
#[cfg(feature = "ui-core")]
pub(crate) use run::current_window;
#[cfg(all(
    not(any(target_os = "ios", target_os = "android")),
    feature = "ui-core"
))]
pub(crate) use run::redraw_here;
#[cfg(feature = "ui-core")]
pub use run::{close, open, run, run_with};

#[cfg(target_os = "android")]
use crate::android::{self, open_requested};
#[cfg(target_os = "ios")]
use crate::ios::{self, open_requested};
#[cfg(all(
    not(any(target_os = "ios", target_os = "android")),
    feature = "ui-core"
))]
use crate::platform::ui_thread::is_ui_thread;
#[cfg(all(
    not(any(target_os = "ios", target_os = "android")),
    feature = "ui-core"
))]
use crate::task::on_ui_thread;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use crate::{WindowEvent, registry::window::push_event_to_all_windows};

/// Who the app is, on every platform: the same name, id and version the iOS and Android
/// projects are built with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Identity {
    /// Display name, such as "Lunia Paint".
    pub name: &'static str,
    /// Reverse-DNS id, such as "dev.skuld.lunia.paint": bundle id, application id, and the name
    /// of the app's folders.
    pub id: &'static str,
    /// The organization's reverse-DNS id, shared by a suite of apps, if given.
    pub organization: Option<&'static str>,
    /// Version shown to people, such as "0.1.0"; `None` when unknown.
    pub version: Option<&'static str>,
}

impl Identity {
    /// An identity from its parts; [`identity!`](crate::identity) reads them from the build. An
    /// empty `organization` or `version` counts as `None`.
    pub const fn new(
        name: &'static str,
        id: &'static str,
        organization: Option<&'static str>,
        version: Option<&'static str>,
    ) -> Self {
        Self {
            name,
            id,
            organization: non_empty(organization),
            version: non_empty(version),
        }
    }
}

const fn non_empty(text: Option<&'static str>) -> Option<&'static str> {
    match text {
        Some(text) if !text.is_empty() => Some(text),
        _ => None,
    }
}

/// Has every [`App`] window draw another frame, from any thread, as when a worker changed what one
/// shows.
#[cfg(feature = "ui-core")]
pub fn redraw() {
    #[cfg(target_os = "ios")]
    ios::request_frame();
    #[cfg(target_os = "android")]
    android::request_frame();
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        if is_ui_thread() {
            redraw_here();
        } else {
            on_ui_thread(redraw_here);
        }
    }
}

/// Tells the system the work for [`crate::WindowEvent::Suspending`] is done, so an iOS app does not
/// use up its background time. Does nothing elsewhere.
pub fn suspend_done() {
    #[cfg(target_os = "ios")]
    ios::end_background();
}

/// The identity `aurea_build::identity()` read from the calling crate's `Cargo.toml`, or that
/// crate's own name and version when its build script did not run it.
#[macro_export]
macro_rules! identity {
    () => {
        $crate::app::Identity::new(
            match option_env!("AUREA_APP_NAME") {
                Some(name) => name,
                None => env!("CARGO_PKG_NAME"),
            },
            match option_env!("AUREA_APP_ID") {
                Some(id) => id,
                None => env!("CARGO_PKG_NAME"),
            },
            option_env!("AUREA_APP_ORGANIZATION"),
            match option_env!("AUREA_APP_VERSION") {
                Some(version) => Some(version),
                None => Some(env!("CARGO_PKG_VERSION")),
            },
        )
    };
}

static IDENTITY: OnceLock<Identity> = OnceLock::new();

/// Sets the app's identity, once, early in `main`. False when it was set already, or when
/// [`identity`](fn@identity) was read first, which fixes the default.
///
/// ```
/// use aurea::app::{identity, set_identity};
///
/// assert!(set_identity(aurea::identity!()));
/// assert!(!set_identity(aurea::identity!()));
/// assert!(!identity().name.is_empty());
/// ```
pub fn set_identity(identity: Identity) -> bool {
    IDENTITY.set(identity).is_ok()
}

/// The app's identity: what [`set_identity`] was given, else the executable's name for both name
/// and id.
pub fn identity() -> Identity {
    *IDENTITY.get_or_init(|| {
        let exe = env::current_exe().ok();
        let stem = exe
            .as_deref()
            .and_then(Path::file_stem)
            .and_then(|stem| stem.to_str())
            .unwrap_or("app");
        let stem: &'static str = Box::leak(stem.to_owned().into_boxed_str());
        Identity {
            name: stem,
            id: stem,
            organization: None,
            version: None,
        }
    })
}

/// What the app was asked to open and has not taken yet; `None` until the arguments are read.
static OPENED: Mutex<Option<Vec<PathBuf>>> = Mutex::new(None);

/// The files the app was asked to open since the last call, whichever way they came: the command
/// line, a double click in Finder, or an iOS or Android open or share. Those two copy each file in
/// first, so the path is the app's own. Call it at start and on
/// [`crate::WindowEvent::OpenRequested`].
pub fn take_opened() -> Vec<PathBuf> {
    let mut opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
    match opened.as_mut() {
        Some(paths) => mem::take(paths),
        None => {
            *opened = Some(Vec::new());
            files_in(env::args_os().skip(1))
        }
    }
}

/// The arguments that name files; anything else, such as a flag, is the app's to read.
fn files_in(args: impl Iterator<Item = OsString>) -> Vec<PathBuf> {
    args.map(PathBuf::from)
        .filter(|path| path.is_file())
        .collect()
}

/// Queues `paths` for [`take_opened`] and says so.
pub(crate) fn opened(paths: Vec<PathBuf>) {
    OPENED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(|| files_in(env::args_os().skip(1)))
        .extend(paths);
    #[cfg(target_os = "android")]
    open_requested();
    #[cfg(target_os = "ios")]
    open_requested();
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    push_event_to_all_windows(WindowEvent::OpenRequested);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_arguments_naming_files_are_opened() {
        let here = env::current_exe().expect("this test");
        let args = [
            "--flag".into(),
            here.clone().into_os_string(),
            "no such file".into(),
        ];
        assert_eq!(files_in(args.into_iter()), [here]);
    }
}
