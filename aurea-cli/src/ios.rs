//! `aurea run --ios`: builds the app for an iPhone or iPad simulator with Xcode, installs it, starts
//! it with its output in the terminal, and does it again on a change. With no simulator booted it
//! boots an iPhone. Needs a Mac.

use crate::cargo;
use crate::watch::Watch;
use aurea_build::Identity;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread::sleep;
use std::time::Duration;

const POLL: Duration = Duration::from_millis(250);

/// What `aurea run --ios` was asked for.
pub(crate) struct Options {
    /// The simulator's name or UDID; a booted one, or an iPhone, when not given.
    pub(crate) device: Option<String>,
    /// The folder with the Xcode project; found next to the crate when not given.
    pub(crate) project: Option<PathBuf>,
    pub(crate) release: bool,
}

/// One simulator `simctl list devices` shows.
struct Simulator {
    name: String,
    udid: String,
    booted: bool,
}

pub(crate) fn run(options: &Options) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("aurea run --ios needs a Mac with Xcode".to_owned());
    }
    let manifest = cargo::package_manifest()?;
    let crate_dir = manifest.parent().unwrap_or(Path::new(".")).to_path_buf();
    let identity =
        Identity::from_manifest(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let dir = match &options.project {
        Some(dir) => dir.clone(),
        None => find_dir(&crate_dir)?,
    };
    let project = xcode_project(&dir)?;
    let scheme = project
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let simulator = simulator(options.device.as_deref())?;
    eprintln!("aurea: {} on {}", identity.id, simulator.name);
    let derived = crate_dir.join("target/ios/xcode");
    let configuration = if options.release { "Release" } else { "Debug" };
    let app = derived
        .join(format!("Build/Products/{configuration}-iphonesimulator"))
        .join(format!("{scheme}.app"));
    let mut watch = Watch::new(&cargo::workspace_root()?);
    let mut console: Option<Child> = None;
    loop {
        let built = Command::new("xcodebuild")
            .args(["-quiet", "-project"])
            .arg(&project)
            .args(["-scheme", &scheme, "-configuration", configuration])
            .args(["-sdk", "iphonesimulator"])
            .arg("-destination")
            .arg(format!("id={}", simulator.udid))
            .arg("-derivedDataPath")
            .arg(&derived)
            .arg("build")
            .status()
            .map_err(|e| format!("xcodebuild: {e}"))?;
        if built.success() {
            if let Some(mut old) = console.take() {
                let _ = old.kill();
            }
            simctl(&["install", &simulator.udid])
                .arg(&app)
                .status()
                .map_err(|e| format!("simctl install: {e}"))?;
            // the app's output comes with it, until it ends
            console = Some(
                simctl(&["launch", "--console-pty", "--terminate-running-process"])
                    .args([&simulator.udid, &identity.id])
                    .spawn()
                    .map_err(|e| format!("simctl launch: {e}"))?,
            );
        } else if console.is_some() {
            eprintln!("aurea: the build failed; the app keeps running");
        } else {
            eprintln!("aurea: the build failed; waiting for a change");
        }
        loop {
            sleep(POLL);
            if let Some(status) = console.as_mut().and_then(|c| c.try_wait().ok().flatten()) {
                eprintln!("aurea: the app stopped ({status}); waiting for a change");
                console = None;
            }
            if watch.changed() {
                sleep(POLL);
                watch.changed();
                break;
            }
        }
    }
}

fn simctl(args: &[&str]) -> Command {
    let mut command = Command::new("xcrun");
    command.arg("simctl").args(args);
    command
}

/// The folder with the crate's Xcode project: `ios/` or `mobile/ios/`.
fn find_dir(dir: &Path) -> Result<PathBuf, String> {
    ["ios", "mobile/ios"]
        .iter()
        .map(|sub| dir.join(sub))
        .find(|p| xcode_project(p).is_ok())
        .ok_or_else(|| {
            format!(
                "no Xcode project in {0}/ios or {0}/mobile/ios; pass --project",
                dir.display()
            )
        })
}

/// The `.xcodeproj` in `dir`.
fn xcode_project(dir: &Path) -> Result<PathBuf, String> {
    fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|e| e == "xcodeproj"))
        .ok_or_else(|| format!("no .xcodeproj in {}", dir.display()))
}

/// The simulators `simctl` knows, newest runtime last as it lists them.
fn simulators() -> Result<Vec<Simulator>, String> {
    let out = simctl(&["list", "devices", "available"])
        .output()
        .map_err(|e| format!("simctl: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(parse_simulator)
        .collect())
}

/// One line of `simctl list devices`: `    iPhone 16 (UDID) (Booted)`.
fn parse_simulator(line: &str) -> Option<Simulator> {
    let line = line.trim();
    let (rest, state) = line.rsplit_once(" (")?;
    let (name, udid) = rest.rsplit_once(" (")?;
    let udid = udid.strip_suffix(')')?;
    (udid.len() == 36).then(|| Simulator {
        name: name.to_owned(),
        udid: udid.to_owned(),
        booted: state.starts_with("Booted"),
    })
}

/// The simulator to run on: the one asked for, a booted one, or the newest iPhone, booted here.
fn simulator(wanted: Option<&str>) -> Result<Simulator, String> {
    let all = simulators()?;
    let found = match wanted {
        Some(wanted) => all
            .into_iter()
            .find(|s| s.udid == wanted || s.name == wanted)
            .ok_or_else(|| format!("no simulator {wanted}"))?,
        None => match all.iter().position(|s| s.booted) {
            Some(at) => all.into_iter().nth(at).ok_or("no simulator")?,
            None => all
                .into_iter()
                .rev()
                .find(|s| s.name.starts_with("iPhone"))
                .ok_or("no iPhone simulator; add one in Xcode's Devices and Simulators")?,
        },
    };
    if !found.booted {
        eprintln!("aurea: starting the simulator {}", found.name);
        let _ = simctl(&["boot", &found.udid]).status();
        let _ = Command::new("open").args(["-a", "Simulator"]).status();
        let _ = simctl(&["bootstatus", &found.udid]).status();
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::parse_simulator;

    #[test]
    fn simulator_lines_give_name_udid_and_state() {
        let line = "    iPhone 16 Pro (5A1C2B3D-1111-2222-3333-444455556666) (Booted) ";
        let simulator = parse_simulator(line).expect("a simulator line");
        assert_eq!(simulator.name, "iPhone 16 Pro");
        assert_eq!(simulator.udid, "5A1C2B3D-1111-2222-3333-444455556666");
        assert!(simulator.booted);
        assert!(parse_simulator("-- iOS 18.2 --").is_none());
    }
}
