//! `aurea run` on the desktop: build, run, and on a change build and restart.

use crate::cargo;
use crate::watch::Watch;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::thread::sleep;
use std::time::Duration;

/// How often the files are looked at.
const POLL: Duration = Duration::from_millis(250);
/// How long a burst of saves gets to finish before the build.
const SETTLE: Duration = Duration::from_millis(150);

/// A running app: a copy of the built executable, so the next build can replace the original
/// while it runs, which Windows refuses for a running file.
struct App {
    child: Child,
}

impl App {
    fn start(built: &Path, args: &[String]) -> Result<Self, String> {
        let copy = run_copy(built);
        fs::copy(built, &copy).map_err(|e| format!("{}: {e}", copy.display()))?;
        let child = Command::new(&copy)
            .args(args)
            .env("AUREA_RUN_STATE", copy.with_extension("state"))
            .spawn()
            .map_err(|e| format!("{}: {e}", copy.display()))?;
        Ok(Self { child })
    }

    fn stop(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn exited(&mut self) -> Option<ExitStatus> {
        self.child.try_wait().ok().flatten()
    }
}

/// Where the copy of `built` runs from: a folder of its own beside it.
fn run_copy(built: &Path) -> PathBuf {
    let dir = built.parent().unwrap_or(Path::new(".")).join("aurea-run");
    let _ = fs::create_dir_all(&dir);
    dir.join(built.file_name().unwrap_or_default())
}

pub(crate) fn run(cargo_args: &[String], app_args: &[String]) -> Result<(), String> {
    let root = cargo::workspace_root()?;
    let mut watch = Watch::new(&root);
    let mut app: Option<App> = None;
    loop {
        match cargo::build(cargo_args)? {
            Some(built) => {
                if let Some(old) = app.take() {
                    old.stop();
                    eprintln!("aurea: restarting");
                }
                app = Some(App::start(&built, app_args)?);
            }
            None if app.is_some() => eprintln!("aurea: the build failed; the app keeps running"),
            None => eprintln!("aurea: the build failed; waiting for a change"),
        }
        loop {
            sleep(POLL);
            if let Some(status) = app.as_mut().and_then(App::exited) {
                // closing the app ends the run, as with cargo run; a crash waits for a fix
                if status.success() {
                    return Ok(());
                }
                eprintln!("aurea: the app stopped ({status}); waiting for a change");
                app = None;
            }
            if watch.changed() {
                sleep(SETTLE);
                watch.changed();
                break;
            }
        }
    }
}
