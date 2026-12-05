//! The `aurea` command.
//!
//! ```text
//! aurea run [cargo build options] [-- app arguments]
//! aurea run --android [--device <serial>] [--project <dir>] [--release]
//! aurea run --ios [--device <simulator>] [--project <dir>] [--release]
//! aurea new <name> [--id <app id>] [--aurea-path <dir>]
//! ```
//!
//! `run` builds the app, runs it, and when a file of the workspace changes builds it again and
//! restarts it, on the desktop where its window was. A failed build leaves the running app alone.
//! On Android it builds for the device's ABI only, installs, starts the app and shows its log;
//! on iOS (from a Mac) the same on a simulator.
//!
//! `new` makes an app that runs on the desktop, Android and iOS, with its Gradle and Xcode projects.

mod android;
mod cargo;
mod desktop;
mod ios;
mod new;
mod watch;

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: aurea run [cargo build options] [-- app arguments]
       aurea run --android [--device <serial>] [--project <dir>] [--release]
       aurea run --ios [--device <simulator>] [--project <dir>] [--release]
       aurea new <name> [--id <app id>] [--aurea-path <dir>]";

/// The options of `aurea run --android` and `--ios`: device, project and release.
fn mobile_options(
    args: &[String],
    platform: &str,
) -> Result<(Option<String>, Option<PathBuf>, bool), String> {
    let (mut device, mut project, mut release) = (None, None, false);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--release" => release = true,
            "--device" => device = args.next().cloned(),
            "--project" => project = args.next().map(PathBuf::from),
            other if other == platform => {}
            other => {
                return Err(format!(
                    "unknown option {other}
{USAGE}"
                ));
            }
        }
    }
    Ok((device, project, release))
}

/// The options of `aurea new`.
fn new_options(args: &[String]) -> Result<new::Options, String> {
    let mut name = None;
    let mut options = new::Options {
        name: String::new(),
        id: None,
        aurea_path: None,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--id" => options.id = args.next().cloned(),
            "--aurea-path" => options.aurea_path = args.next().map(PathBuf::from),
            other if !other.starts_with('-') && name.is_none() => name = Some(other.to_owned()),
            other => {
                return Err(format!(
                    "unknown option {other}
{USAGE}"
                ));
            }
        }
    }
    options.name = name.ok_or(USAGE)?;
    Ok(options)
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("run") if args.iter().any(|a| a == "--android") => {
            mobile_options(&args[1..], "--android").and_then(|(device, project, release)| {
                android::run(&android::Options {
                    device,
                    project,
                    release,
                })
            })
        }
        Some("run") if args.iter().any(|a| a == "--ios") => mobile_options(&args[1..], "--ios")
            .and_then(|(device, project, release)| {
                ios::run(&ios::Options {
                    device,
                    project,
                    release,
                })
            }),
        Some("new") => new_options(&args[1..]).and_then(|options| new::new(&options)),
        Some("run") => {
            let rest = &args[1..];
            let (cargo, app) = match rest.iter().position(|a| a == "--") {
                Some(at) => (&rest[..at], &rest[at + 1..]),
                None => (rest, &[][..]),
            };
            desktop::run(cargo, app)
        }
        _ => Err(USAGE.to_owned()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("aurea: {message}");
            ExitCode::FAILURE
        }
    }
}
