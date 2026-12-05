//! The `aurea` command.
//!
//! ```text
//! aurea run [cargo build options] [-- app arguments]
//! aurea run --android [--device <serial>] [--project <dir>] [--release]
//! ```
//!
//! `run` builds the app, runs it, and when a file of the workspace changes builds it again and
//! restarts it, on the desktop where its window was. A failed build leaves the running app alone.
//! On Android it builds for the device's ABI only, installs, starts the app and shows its log.

mod android;
mod cargo;
mod desktop;
mod watch;

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: aurea run [cargo build options] [-- app arguments]
       aurea run --android [--device <serial>] [--project <dir>] [--release]";

/// The options of `aurea run --android`.
fn android_options(args: &[String]) -> Result<android::Options, String> {
    let mut options = android::Options {
        device: None,
        project: None,
        release: false,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--android" => {}
            "--release" => options.release = true,
            "--device" => options.device = args.next().cloned(),
            "--project" => options.project = args.next().map(PathBuf::from),
            other => {
                return Err(format!(
                    "unknown option {other}
{USAGE}"
                ));
            }
        }
    }
    Ok(options)
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("run") if args.iter().any(|a| a == "--android") => {
            android_options(&args[1..]).and_then(|options| android::run(&options))
        }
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
