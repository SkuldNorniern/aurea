//! The `aurea` command.
//!
//! ```text
//! aurea run [cargo build options] [-- app arguments]
//! ```
//!
//! `run` builds the app, runs it, and when a file of the workspace changes builds it again and
//! restarts it where its window was. A failed build leaves the running app alone.

mod cargo;
mod desktop;
mod watch;

use std::env;
use std::process::ExitCode;

const USAGE: &str = "usage: aurea run [cargo build options] [-- app arguments]";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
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
