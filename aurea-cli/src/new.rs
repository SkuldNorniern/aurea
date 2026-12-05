//! `aurea new <name>`: an app that runs on the desktop, Android and iOS, ready for `aurea run`.
//! The projects are the ones the aurea repo's own samples use, renamed.

use std::fs;
use std::path::{Path, PathBuf};
use std::str;

/// What `aurea new` was asked for.
pub(crate) struct Options {
    pub(crate) name: String,
    /// The app id; made from the name when not given.
    pub(crate) id: Option<String>,
    /// A local aurea to depend on, instead of the published one.
    pub(crate) aurea_path: Option<PathBuf>,
}

/// Each file of a new app: where it goes, with placeholders, and what it holds.
const FILES: &[(&str, &[u8])] = &[
    (
        "Cargo.toml",
        include_bytes!("../templates/app/Cargo.toml.in"),
    ),
    (".gitignore", include_bytes!("../templates/app/gitignore")),
    ("build.rs", include_bytes!("../templates/app/build.rs")),
    ("src/lib.rs", include_bytes!("../templates/app/src/lib.rs")),
    (
        "src/main.rs",
        include_bytes!("../templates/app/src/main.rs"),
    ),
    (
        "examples/android.rs",
        include_bytes!("../templates/app/examples/android.rs"),
    ),
    (
        "examples/ios.rs",
        include_bytes!("../templates/app/examples/ios.rs"),
    ),
    (
        "android/settings.gradle.kts",
        include_bytes!("../templates/android/settings.gradle.kts"),
    ),
    (
        "android/build.gradle.kts",
        include_bytes!("../templates/android/build.gradle.kts"),
    ),
    (
        "android/gradle.properties",
        include_bytes!("../templates/android/gradle.properties"),
    ),
    (
        "android/gradlew",
        include_bytes!("../templates/android/gradlew"),
    ),
    (
        "android/gradlew.bat",
        include_bytes!("../templates/android/gradlew.bat"),
    ),
    (
        "android/gradle/wrapper/gradle-wrapper.jar",
        include_bytes!("../templates/android/gradle/wrapper/gradle-wrapper.jar"),
    ),
    (
        "android/gradle/wrapper/gradle-wrapper.properties",
        include_bytes!("../templates/android/gradle/wrapper/gradle-wrapper.properties"),
    ),
    (
        "android/app/build.gradle.kts",
        include_bytes!("../templates/android/app/build.gradle.kts"),
    ),
    (
        "android/app/src/main/AndroidManifest.xml",
        include_bytes!("../templates/android/app/src/main/AndroidManifest.xml"),
    ),
    (
        "android/app/src/main/java/__PACKAGE_DIR__/MainActivity.kt",
        include_bytes!("../templates/android/app/src/main/java/__PACKAGE_DIR__/MainActivity.kt"),
    ),
    (
        "android/app/src/main/res/drawable/ic_launcher.xml",
        include_bytes!("../templates/android/app/src/main/res/drawable/ic_launcher.xml"),
    ),
    (
        "android/app/src/main/res/values/strings.xml",
        include_bytes!("../templates/android/app/src/main/res/values/strings.xml"),
    ),
    (
        "ios/build-rust.sh",
        include_bytes!("../templates/ios/build-rust.sh"),
    ),
    (
        "ios/Identity.xcconfig",
        include_bytes!("../templates/ios/Identity.xcconfig"),
    ),
    (
        "ios/__PROJECT__.xcodeproj/project.pbxproj",
        include_bytes!("../templates/ios/__PROJECT__.xcodeproj/project.pbxproj"),
    ),
    (
        "ios/__PROJECT__.xcodeproj/xcshareddata/xcschemes/__PROJECT__.xcscheme",
        include_bytes!(
            "../templates/ios/__PROJECT__.xcodeproj/xcshareddata/xcschemes/__PROJECT__.xcscheme"
        ),
    ),
    (
        "ios/__PROJECT__/Info.plist",
        include_bytes!("../templates/ios/__PROJECT__/Info.plist"),
    ),
    (
        "ios/__PROJECT__/main.m",
        include_bytes!("../templates/ios/__PROJECT__/main.m"),
    ),
    (
        "ios/__PROJECT__/Assets.xcassets/Contents.json",
        include_bytes!("../templates/ios/__PROJECT__/Assets.xcassets/Contents.json"),
    ),
    (
        "ios/__PROJECT__/Assets.xcassets/AppIcon.appiconset/Contents.json",
        include_bytes!(
            "../templates/ios/__PROJECT__/Assets.xcassets/AppIcon.appiconset/Contents.json"
        ),
    ),
];

/// Files the build runs directly.
const EXECUTABLE: [&str; 2] = ["android/gradlew", "ios/build-rust.sh"];

/// The names an app goes by in its files.
struct Names {
    /// The package name, as given.
    package: String,
    /// The library: the name as a Rust identifier.
    lib: String,
    /// What people see.
    title: String,
    /// The Xcode project and target.
    project: String,
    /// The application and bundle id.
    id: String,
    /// The aurea dependency, as Cargo.toml writes it.
    aurea: String,
    /// The aurea-build dependency, the same way.
    aurea_build: String,
}

impl Names {
    fn new(options: &Options) -> Result<Self, String> {
        let name = &options.name;
        let valid = name.starts_with(|c: char| c.is_ascii_lowercase())
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
        if !valid {
            return Err(format!(
                "{name}: a name starts with a lowercase letter and holds lowercase letters, digits, - and _"
            ));
        }
        let words: Vec<&str> = name.split(['-', '_']).filter(|w| !w.is_empty()).collect();
        let capital = |word: &str| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|first| first.to_ascii_uppercase().to_string() + chars.as_str())
                .unwrap_or_default()
        };
        let id = match &options.id {
            Some(id) => checked_id(id)?,
            // iOS ids take no underscores, Android's no dashes: letters and digits suit both
            None => format!("com.example.{}", words.concat()),
        };
        let (aurea, aurea_build) = match &options.aurea_path {
            Some(path) => {
                let path = path
                    .canonicalize()
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                let path = path.to_string_lossy().replace('\\', "/");
                let path = path.trim_start_matches("//?/");
                // literal strings, for Windows paths
                (
                    format!("{{ path = '{path}' }}"),
                    format!("{{ path = '{path}/aurea-build' }}"),
                )
            }
            None => {
                let version = format!("\"{}\"", env!("CARGO_PKG_VERSION"));
                (version.clone(), version)
            }
        };
        Ok(Self {
            package: name.clone(),
            lib: name.replace('-', "_"),
            title: words
                .iter()
                .map(|w| capital(w))
                .collect::<Vec<_>>()
                .join(" "),
            project: words.iter().map(|w| capital(w)).collect(),
            id,
            aurea,
            aurea_build,
        })
    }

    fn fill(&self, text: &str) -> String {
        text.replace("__CRATE__", &self.package)
            .replace("__LIB__", &self.lib)
            .replace("__TITLE__", &self.title)
            .replace("__PROJECT__", &self.project)
            .replace("__PACKAGE_DIR__", &self.id.replace('.', "/"))
            .replace("__ID__", &self.id)
            .replace("__AUREA_BUILD__", &self.aurea_build)
            .replace("__AUREA__", &self.aurea)
    }
}

/// An app id both stores take: dot-separated words of lowercase letters and digits, each
/// starting with a letter.
fn checked_id(id: &str) -> Result<String, String> {
    let words: Vec<&str> = id.split('.').collect();
    let valid = words.len() >= 2
        && words.iter().all(|w| {
            w.starts_with(|c: char| c.is_ascii_lowercase())
                && w.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        });
    if valid {
        Ok(id.to_owned())
    } else {
        Err(format!(
            "{id}: an app id is words of lowercase letters and digits joined by dots, like com.example.app"
        ))
    }
}

pub(crate) fn new(options: &Options) -> Result<(), String> {
    let names = Names::new(options)?;
    let root = Path::new(&options.name);
    if root.exists() {
        return Err(format!("{} already exists", root.display()));
    }
    for (path, contents) in FILES {
        let path = root.join(names.fill(path));
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let contents = match str::from_utf8(contents) {
            Ok(text) if !path.extension().is_some_and(|e| e == "jar") => {
                names.fill(text).into_bytes()
            }
            _ => contents.to_vec(),
        };
        fs::write(&path, contents).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    for path in EXECUTABLE {
        executable(&root.join(path))?;
    }
    eprintln!(
        "aurea: made {0}\n\n  cd {0}\n  aurea run              on this computer\n  aurea run --android    on an Android device or emulator\n  aurea run --ios        on an iPhone or iPad simulator, on a Mac\n\n  ios/{1}.xcodeproj opens in Xcode.",
        names.package, names.project
    );
    Ok(())
}

#[cfg(unix)]
fn executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Windows has no executable bit; git and the Mac set it from the file on checkout.
#[cfg(not(unix))]
fn executable(_path: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Names, Options, checked_id};

    fn names(name: &str) -> Result<Names, String> {
        Names::new(&Options {
            name: name.to_owned(),
            id: None,
            aurea_path: None,
        })
    }

    #[test]
    fn a_name_gives_every_name_the_platforms_take() {
        let names = names("my-app_2").expect("a valid name");
        assert_eq!(names.lib, "my_app_2");
        assert_eq!(names.title, "My App 2");
        assert_eq!(names.project, "MyApp2");
        assert_eq!(names.id, "com.example.myapp2");
    }

    #[test]
    fn bad_names_and_ids_are_refused() {
        assert!(names("My App").is_err());
        assert!(names("2fast").is_err());
        assert!(checked_id("com.example").is_ok());
        assert!(checked_id("com.my_app").is_err(), "iOS takes no underscore");
        assert!(checked_id("com.my-app").is_err(), "Android takes no dash");
        assert!(checked_id("app").is_err());
    }
}
