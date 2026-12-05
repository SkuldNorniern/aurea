//! `aurea run --android`: builds the app for the one device it runs on, installs it, starts it and
//! shows its log, then does it again on a change. With no device connected it boots the first
//! emulator.

use crate::cargo;
use crate::watch::Watch;
use aurea_build::Identity;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// How often the files are looked at, and the app checked on every tenth look.
const POLL: Duration = Duration::from_millis(250);
/// How long an emulator gets to boot.
const BOOT: Duration = Duration::from_secs(300);

/// What `aurea run --android` was asked for.
pub(crate) struct Options {
    /// The device's serial, when more than one is connected.
    pub(crate) device: Option<String>,
    /// The Gradle project; found next to the crate when not given.
    pub(crate) project: Option<PathBuf>,
    pub(crate) release: bool,
}

/// A device and the tools that talk to it.
struct Device {
    sdk: PathBuf,
    adb: PathBuf,
    serial: String,
}

impl Device {
    fn adb(&self) -> Command {
        let mut command = Command::new(&self.adb);
        command.args(["-s", &self.serial]);
        command
    }

    /// `adb shell` output, trimmed; empty when the command fails.
    fn shell(&self, args: &[&str]) -> String {
        self.adb()
            .arg("shell")
            .args(args)
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
            .unwrap_or_default()
    }

    /// The app's process id, once it runs.
    fn pid(&self, id: &str) -> Option<String> {
        let pid = self.shell(&["pidof", id]);
        (!pid.is_empty()).then_some(pid)
    }
}

pub(crate) fn run(options: &Options) -> Result<(), String> {
    let manifest = cargo::package_manifest()?;
    let crate_dir = manifest.parent().unwrap_or(Path::new(".")).to_path_buf();
    let identity =
        Identity::from_manifest(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let project = match &options.project {
        Some(project) => project.clone(),
        None => find_project(&crate_dir)?,
    };
    let sdk = sdk(&project)?;
    let device = device(&sdk, options.device.as_deref())?;
    let abi = device.shell(&["getprop", "ro.product.cpu.abi"]);
    eprintln!("aurea: {} on {} ({abi})", identity.id, device.serial);
    let mut watch = Watch::new(&cargo::workspace_root()?);
    let mut logs: Option<Child> = None;
    loop {
        if install(&project, &device, &abi, options.release)? {
            if let Some(mut old) = logs.take() {
                let _ = old.kill();
            }
            // a crash on start waits for the fix, as a failed build does
            match start(&device, &identity.id) {
                Ok(child) => logs = Some(child),
                Err(message) => eprintln!(
                    "aurea: {message}
aurea: waiting for a change"
                ),
            }
        } else if logs.is_some() {
            eprintln!("aurea: the build failed; the app keeps running");
        } else {
            eprintln!("aurea: the build failed; waiting for a change");
        }
        let mut looks = 0u32;
        loop {
            sleep(POLL);
            looks += 1;
            if logs.is_some() && looks.is_multiple_of(10) && device.pid(&identity.id).is_none() {
                eprintln!("aurea: the app stopped; waiting for a change");
                if let Some(mut old) = logs.take() {
                    let _ = old.kill();
                }
            }
            if watch.changed() {
                sleep(POLL);
                watch.changed();
                break;
            }
        }
    }
}

/// The Gradle project of the crate in `dir`: `android/` or `mobile/android/`.
fn find_project(dir: &Path) -> Result<PathBuf, String> {
    ["android", "mobile/android"]
        .iter()
        .map(|sub| dir.join(sub))
        .find(|p| p.join("settings.gradle.kts").is_file() || p.join("settings.gradle").is_file())
        .ok_or_else(|| {
            format!(
                "no Gradle project in {0}/android or {0}/mobile/android; pass --project",
                dir.display()
            )
        })
}

/// The Android SDK: `ANDROID_HOME`, `ANDROID_SDK_ROOT`, the project's `local.properties`, or
/// where Android Studio puts it.
fn sdk(project: &Path) -> Result<PathBuf, String> {
    let from_env = ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .iter()
        .find_map(|name| env::var_os(name).map(PathBuf::from));
    let from_properties = fs::read_to_string(project.join("local.properties"))
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("sdk.dir="))
                .map(|dir| PathBuf::from(dir.replace("\\\\", "\\").replace("\\:", ":")))
        });
    let home = env::var_os(if cfg!(windows) {
        "LOCALAPPDATA"
    } else {
        "HOME"
    })
    .map(PathBuf::from);
    let default = home.map(|home| {
        if cfg!(windows) {
            home.join("Android/Sdk")
        } else if cfg!(target_os = "macos") {
            home.join("Library/Android/sdk")
        } else {
            home.join("Android/Sdk")
        }
    });
    [from_env, from_properties, default]
        .into_iter()
        .flatten()
        .find(|dir| dir.join("platform-tools").is_dir())
        .ok_or_else(|| "no Android SDK: set ANDROID_HOME".to_owned())
}

fn tool(sdk: &Path, dir: &str, name: &str) -> PathBuf {
    sdk.join(dir).join(if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    })
}

/// Serials of the devices adb sees ready.
fn devices(adb: &Path) -> Vec<String> {
    let out = Command::new(adb).arg("devices").output();
    let text = out
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    text.lines()
        .skip(1)
        .filter_map(|line| line.split_once('\t'))
        .filter(|(_, state)| state.trim() == "device")
        .map(|(serial, _)| serial.to_owned())
        .collect()
}

/// The device to run on: the one asked for, the only one connected, or a freshly booted emulator.
fn device(sdk: &Path, wanted: Option<&str>) -> Result<Device, String> {
    let adb = tool(sdk, "platform-tools", "adb");
    let mut serials = devices(&adb);
    if serials.is_empty() {
        boot_emulator(sdk, &adb)?;
        serials = devices(&adb);
    }
    let serial = match wanted {
        Some(wanted) => serials
            .into_iter()
            .find(|s| s == wanted)
            .ok_or_else(|| format!("no device {wanted}"))?,
        None => match serials.as_slice() {
            [only] => only.clone(),
            [] => return Err("no device".to_owned()),
            more => {
                return Err(format!(
                    "{} devices; pick one with --device: {}",
                    more.len(),
                    more.join(", ")
                ));
            }
        },
    };
    Ok(Device {
        sdk: sdk.to_path_buf(),
        adb,
        serial,
    })
}

/// Starts the first emulator and waits for it to boot.
fn boot_emulator(sdk: &Path, adb: &Path) -> Result<(), String> {
    let emulator = tool(sdk, "emulator", "emulator");
    let list = Command::new(&emulator)
        .arg("-list-avds")
        .output()
        .map_err(|e| format!("{}: {e}", emulator.display()))?;
    let avds = String::from_utf8_lossy(&list.stdout);
    let avd = avds
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("INFO"))
        .ok_or_else(|| {
            "no device connected and no emulator made; make one in Android Studio".to_owned()
        })?;
    eprintln!("aurea: starting the emulator {avd}");
    Command::new(&emulator)
        .args(["-avd", avd])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{}: {e}", emulator.display()))?;
    let started = Instant::now();
    while started.elapsed() < BOOT {
        if let [serial] = devices(adb).as_slice() {
            let booted = Device {
                sdk: sdk.to_path_buf(),
                adb: adb.to_path_buf(),
                serial: serial.clone(),
            }
            .shell(&["getprop", "sys.boot_completed"]);
            if booted == "1" {
                return Ok(());
            }
        }
        sleep(Duration::from_secs(1));
    }
    Err(format!(
        "the emulator {avd} did not boot in {} s",
        BOOT.as_secs()
    ))
}

/// Builds and installs the debug app for `abi` with Gradle. False when the build failed.
fn install(project: &Path, device: &Device, abi: &str, release: bool) -> Result<bool, String> {
    let gradlew = project.join(if cfg!(windows) {
        "gradlew.bat"
    } else {
        "gradlew"
    });
    let status = Command::new(&gradlew)
        .current_dir(project)
        .args(["--quiet", ":app:installDebug"])
        .arg(format!("-Paurea.run.abi={abi}"))
        .arg(format!(
            "-Paurea.run.profile={}",
            if release { "release" } else { "debug" }
        ))
        // the SDK found here, so a project without local.properties builds
        .env("ANDROID_HOME", &device.sdk)
        .env("ANDROID_SERIAL", &device.serial)
        .status()
        .map_err(|e| format!("{}: {e}", gradlew.display()))?;
    Ok(status.success())
}

/// Restarts the app and follows its log. When it does not start, says why from the crash log.
fn start(device: &Device, id: &str) -> Result<Child, String> {
    device.shell(&["am", "force-stop", id]);
    let _ = device.adb().args(["logcat", "-b", "crash", "-c"]).status();
    device.shell(&[
        "monkey",
        "-p",
        id,
        "-c",
        "android.intent.category.LAUNCHER",
        "1",
    ]);
    let started = Instant::now();
    let pid = loop {
        if let Some(pid) = device.pid(id) {
            break pid;
        }
        if started.elapsed() > Duration::from_secs(10) {
            let crash = device
                .adb()
                .args(["logcat", "-b", "crash", "-d"])
                .output()
                .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
                .unwrap_or_default();
            return Err(format!(
                "{id} did not start
{crash}"
            ));
        }
        sleep(Duration::from_millis(200));
    };
    device
        .adb()
        .args(["logcat", "-v", "brief", "--pid", &pid])
        .spawn()
        .map_err(|e| format!("adb logcat: {e}"))
}
