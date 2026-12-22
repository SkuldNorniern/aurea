//! Reads an Aurea app's identity from its `Cargo.toml` and hands it to the app's code. Call
//! [`identity`] from the app's `build.rs`, and `aurea::identity!()` in the app picks it up.
//!
//! ```toml
//! [package.metadata.aurea]
//! name = "Lunia Paint"           # display name on every platform
//! id = "dev.skuld.lunia.paint"   # bundle id, application id, app data folder
//! organization = "dev.skuld"     # shared folders across a suite of apps
//! icon = "../brand/lunia-paint"  # square master PNG, relative to Cargo.toml
//! version = "auto"               # "auto" or missing: the package version
//!
//! [[package.metadata.aurea.document]]  # one per file type the app opens
//! ext = "lpaint"
//! name = "Lunia Paint Document"
//! mime = "application/vnd.lunia.paint"
//! icon = "../brand/lpaint"             # square master PNG
//! role = "editor"                      # or "viewer"
//! ```
//!
//! Missing keys fall back to the package: its name for `name` and `id`, its version for
//! `version`.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub mod icons;
pub mod linux;
pub mod plist;
mod winres;

use icons::{icns, ico, load_master, master_file};

/// An app's identity, as `[package.metadata.aurea]` gives it, with the package's own name and
/// version standing in for what it leaves out.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Identity {
    /// Display name. The package name when left out.
    pub name: String,
    /// Reverse-DNS id: bundle id, application id, and the app's data folder. The package name
    /// when left out.
    pub id: String,
    /// The organization's own reverse-DNS id, if given.
    pub organization: Option<String>,
    /// Version shown to people, such as `0.1.0`. The package version when left out or `auto`.
    pub version: String,
    /// The master icon: the `icon` key joined onto the manifest's folder, if given.
    pub icon: Option<PathBuf>,
    /// The Cargo package, which names the executable.
    pub package: String,
    /// The file types the app opens.
    pub documents: Vec<Document>,
}

/// A file type an app opens, from `[[package.metadata.aurea.document]]`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Document {
    /// File extension, without the dot.
    pub ext: String,
    /// What the type is called, for people. The `ext` when left out.
    pub name: String,
    /// MIME type; `application/x-<ext>` when left out.
    pub mime: String,
    /// The type's master icon: the `icon` key joined onto the manifest's folder, if given.
    pub icon: Option<PathBuf>,
    /// Whether the app edits these files rather than only showing them. Only `role = "viewer"`
    /// makes it `false`.
    pub editor: bool,
}

impl Document {
    /// The table's fields, relative to `dir`; `None` without an `ext`.
    fn parse(table: &[(String, String)], dir: &Path) -> Option<Self> {
        let get = |key: &str| {
            table
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
                .filter(|v| !v.is_empty())
        };
        let ext = get("ext")?.trim_start_matches('.').to_string();
        Some(Self {
            name: get("name").unwrap_or_else(|| ext.clone()),
            mime: get("mime").unwrap_or_else(|| format!("application/x-{ext}")),
            icon: get("icon").map(|icon| dir.join(icon)),
            editor: get("role").as_deref() != Some("viewer"),
            ext,
        })
    }
}

impl Identity {
    /// The identity in `manifest`, the text of a `Cargo.toml` in `dir`, for a package named
    /// `package` at `version`. Relative `icon` paths are joined onto `dir`. `package` and
    /// `version` fill what the table leaves out.
    ///
    /// ```
    /// use aurea_build::Identity;
    /// use std::path::Path;
    ///
    /// let manifest = "[package.metadata.aurea]\nname = \"Lunia Paint\"\nid = \"dev.skuld.lunia.paint\"\n";
    /// let id = Identity::parse(manifest, Path::new("."), "lunia-paint", "0.1.0");
    /// assert_eq!(id.name, "Lunia Paint");
    /// assert_eq!(id.version, "0.1.0");
    /// ```
    pub fn parse(manifest: &str, dir: &Path, package: &str, version: &str) -> Self {
        let table = aurea_table(manifest, "[package.metadata.aurea]");
        let get = |key: &str| {
            table
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
                .filter(|v| !v.is_empty())
        };
        Self {
            name: get("name").unwrap_or_else(|| package.to_string()),
            id: get("id").unwrap_or_else(|| package.to_string()),
            organization: get("organization"),
            version: get("version")
                .filter(|v| v != "auto")
                .unwrap_or_else(|| version.to_string()),
            icon: get("icon").map(|icon| dir.join(icon)),
            package: package.to_string(),
            documents: tables(manifest, "[[package.metadata.aurea.document]]")
                .iter()
                .filter_map(|table| Document::parse(table, dir))
                .collect(),
        }
    }

    /// The identity of the package whose manifest is at `path`. Its icon paths are relative to the
    /// folder holding `path`. `version` is empty if the package inherits it from the workspace.
    ///
    /// ```
    /// use aurea_build::Identity;
    /// use std::path::Path;
    ///
    /// // Doctests run in the crate folder, whose manifest has no aurea table.
    /// let id = Identity::from_manifest(Path::new("Cargo.toml")).unwrap();
    /// assert_eq!(id.package, "aurea-build");
    /// assert_eq!(id.name, "aurea-build");
    /// assert!(id.version.is_empty());
    /// ```
    pub fn from_manifest(path: &Path) -> io::Result<Self> {
        let manifest = fs::read_to_string(path)?;
        Ok(Self::from_text(
            &manifest,
            path.parent().unwrap_or(Path::new(".")),
        ))
    }

    fn from_text(manifest: &str, dir: &Path) -> Self {
        let package = aurea_table(manifest, "[package]");
        let field = |key: &str| {
            package
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        Self::parse(manifest, dir, &field("name"), &field("version"))
    }

    /// The identity of the package whose build script is running.
    ///
    /// ```no_run
    /// let id = aurea_build::Identity::of_package();
    /// println!("cargo:rustc-env=AUREA_APP_NAME={}", id.name);
    /// ```
    ///
    /// # Panics
    ///
    /// Outside a build script, where Cargo's `CARGO_MANIFEST_DIR` is not set.
    pub fn of_package() -> Self {
        let dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("run from build.rs"));
        let manifest = fs::read_to_string(dir.join("Cargo.toml")).unwrap_or_default();
        let package = env::var("CARGO_PKG_NAME").unwrap_or_default();
        let version = env::var("CARGO_PKG_VERSION").unwrap_or_default();
        Self::parse(&manifest, &dir, &package, &version)
    }
}

/// From `build.rs`: reads `[package.metadata.aurea]` and sets `AUREA_APP_NAME`, `AUREA_APP_ID`,
/// `AUREA_APP_VERSION` and, when the manifest gives them, `AUREA_APP_ORGANIZATION` and
/// `AUREA_APP_ICON` for the package's code, which `aurea::identity!()` reads.
///
/// It also reruns the build when `Cargo.toml` or an icon changes, and embeds the identity in the
/// binary: a version resource and manifest in Windows MSVC builds, an `Info.plist` in macOS
/// builds. An app icon that fails to load gives a cargo warning and is left out. A document icon
/// that fails is left out without one.
///
/// ```no_run
/// // in build.rs's `main`
/// aurea_build::identity();
/// ```
pub fn identity() -> Identity {
    let identity = Identity::of_package();
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!(
        "cargo:rustc-env=AUREA_APP_NAME={}",
        one_line(&identity.name)
    );
    println!("cargo:rustc-env=AUREA_APP_ID={}", one_line(&identity.id));
    println!(
        "cargo:rustc-env=AUREA_APP_VERSION={}",
        one_line(&identity.version)
    );
    if let Some(organization) = &identity.organization {
        println!(
            "cargo:rustc-env=AUREA_APP_ORGANIZATION={}",
            one_line(organization)
        );
    }
    if let Some(icon) = &identity.icon {
        println!(
            "cargo:rustc-env=AUREA_APP_ICON={}",
            one_line(&icon.to_string_lossy())
        );
    }
    for file in watched_icons(&identity) {
        println!("cargo:rerun-if-changed={}", file.display());
    }
    embed(&identity);
    identity
}

/// The icon files a build reads. A missing document icon is left out: it is skipped without a
/// warning, and a watched file that is not there reruns every build.
fn watched_icons(identity: &Identity) -> Vec<PathBuf> {
    let documents = identity
        .documents
        .iter()
        .filter_map(|document| document.icon.as_deref())
        .map(master_file)
        .filter(|file| file.exists());
    identity
        .icon
        .as_deref()
        .map(master_file)
        .into_iter()
        .chain(documents)
        .collect()
}

/// Embeds `identity` in the binary: a version resource and manifest on Windows MSVC, an
/// `Info.plist` section on macOS.
fn embed(identity: &Identity) {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set by cargo"));
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let master = identity
        .icon
        .as_deref()
        .and_then(|path| match load_master(path) {
            Ok(image) => Some(image),
            Err(err) => {
                println!("cargo:warning=icon {}: {err}", path.display());
                None
            }
        });
    match (target_os.as_str(), target_env.as_str()) {
        ("windows", "msvc") => {
            let ico = master.as_ref().map(ico);
            winres::embed(identity, ico.as_deref(), true, &out);
        }
        ("macos", _) => {
            plist::embed(identity, &out);
            if let Some(master) = &master {
                let _ = fs::write(out.join("AppIcon.icns"), icns(master));
            }
            for document in &identity.documents {
                let icon = document
                    .icon
                    .as_deref()
                    .and_then(|path| load_master(path).ok());
                if let Some(icon) = icon {
                    let _ = fs::write(out.join(format!("{}.icns", document.ext)), icns(&icon));
                }
            }
        }
        _ => {}
    }
}

/// `value` with line breaks turned to spaces: Cargo reads one instruction per line.
fn one_line(value: &str) -> String {
    value.replace(['\r', '\n'], " ")
}

/// The keys and values of the `section` table, such as `[package]`, in `manifest`. Strings lose
/// their quotes. Other values are cut at a `#` comment and trimmed.
fn aurea_table(manifest: &str, section: &str) -> Vec<(String, String)> {
    tables(manifest, section)
        .into_iter()
        .next()
        .unwrap_or_default()
}

/// Each table headed `section` in `manifest`: one, or as many as an array of tables has.
fn tables(manifest: &str, section: &str) -> Vec<Vec<(String, String)>> {
    let mut inside = false;
    let mut found: Vec<Vec<(String, String)>> = Vec::new();
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            let header: String = line.chars().filter(|c| !c.is_whitespace()).collect();
            let header = header.split('#').next().unwrap_or("");
            inside = header == section;
            if inside {
                found.push(Vec::new());
            }
            continue;
        }
        if !inside {
            continue;
        }
        let Some(table) = found.last_mut() else {
            continue;
        };
        let Some((key, rest)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().trim_matches('"').to_string();
        if key.is_empty() || key.starts_with('#') {
            continue;
        }
        if let Some(value) = value_of(rest.trim()) {
            table.push((key, value));
        }
    }
    found
}

/// A TOML value at the start of `text`: a basic or literal string, or a bare word up to a comment.
fn value_of(text: &str) -> Option<String> {
    let mut chars = text.chars();
    match chars.next()? {
        '"' => {
            let mut out = String::new();
            while let Some(c) = chars.next() {
                match c {
                    '"' => return Some(out),
                    '\\' => match chars.next()? {
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        other => out.push(other),
                    },
                    c => out.push(c),
                }
            }
            None
        }
        '\'' => text[1..]
            .split_once('\'')
            .map(|(value, _)| value.to_string()),
        _ => Some(text.split('#').next().unwrap_or("").trim().to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"
[package]
name = "lunia-paint"
version = "0.1.0"

[package.metadata.aurea]
name = "Lunia Paint"            # display name
id = "dev.skuld.lunia.paint"
organization = 'dev.skuld'
icon = "../brand/lunia-paint"
version = "auto"

[dependencies]
name = "not this"
"#;

    #[test]
    fn the_table_names_the_app_and_the_package_fills_the_rest() {
        let dir = Path::new("/apps/paint");
        let id = Identity::parse(MANIFEST, dir, "lunia-paint", "0.1.0");
        assert_eq!(id.name, "Lunia Paint");
        assert_eq!(id.id, "dev.skuld.lunia.paint");
        assert_eq!(id.organization.as_deref(), Some("dev.skuld"));
        assert_eq!(id.version, "0.1.0");
        assert_eq!(id.icon, Some(dir.join("../brand/lunia-paint")));
    }

    #[test]
    fn each_document_table_is_a_type() {
        let manifest = r#"
[package.metadata.aurea]
id = "dev.test.app"

[[package.metadata.aurea.document]] # the app's own
ext = ".lpaint"
name = "Paint"
mime = "application/vnd.test.paint"
icon = "brand/paint"

[[package.metadata.aurea.document]]
ext = "png"
role = "viewer"

[[package.metadata.aurea.document]]
name = "no extension, so no type"

[dependencies]
ext = "not this"
"#;
        let dir = Path::new("/apps/paint");
        let id = Identity::parse(manifest, dir, "paint", "1.0.0");
        assert_eq!(id.package, "paint");
        assert_eq!(id.documents.len(), 2);
        let (paint, png) = (&id.documents[0], &id.documents[1]);
        assert_eq!(paint.ext, "lpaint");
        assert_eq!(paint.mime, "application/vnd.test.paint");
        assert_eq!(paint.icon, Some(dir.join("brand/paint")));
        assert!(paint.editor);
        assert_eq!(
            (png.name.as_str(), png.mime.as_str()),
            ("png", "application/x-png")
        );
        assert!(!png.editor);
    }

    #[test]
    fn icons_named_without_png_are_watched_as_the_files_read() {
        use std::process;
        let dir = env::temp_dir().join(format!("aurea-build-watch-{}", process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("app.png"), b"").unwrap();
        fs::write(dir.join("doc.png"), b"").unwrap();
        let manifest = r#"
[package.metadata.aurea]
icon = "app"

[[package.metadata.aurea.document]]
ext = "a"
icon = "doc"

[[package.metadata.aurea.document]]
ext = "b"
icon = "gone"
"#;
        let id = Identity::parse(manifest, &dir, "p", "1.0.0");
        let watched = watched_icons(&id);
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(watched, [dir.join("app.png"), dir.join("doc.png")]);
    }

    #[test]
    fn values_keep_escapes_hashes_and_explicit_versions() {
        let manifest =
            "[ package.metadata.aurea ]\nname = \"A \\\"B\\\" # C\"\nversion = \"1.2\"\n";
        let id = Identity::parse(manifest, Path::new("."), "p", "0.0.1");
        assert_eq!(id.name, "A \"B\" # C");
        assert_eq!(id.version, "1.2");
    }
}
