//! Fonts the parity tests read: the embedded Tuffy and its CFF copy, every font installed on the
//! machine, and the files or folders listed in `AUREA_FONT_SAMPLES` (separated like `PATH`).

use crate::Font;
use std::env::{split_paths, var_os};
use std::fs::{read, read_dir};
use std::path::{Path, PathBuf};
use std::string::{String, ToString};
use std::vec::Vec;

pub(crate) const TUFFY: &[u8] = include_bytes!("../../aurea-render/fonts/Tuffy.ttf");
/// Tuffy's Latin-1 glyphs drawn into CFF by fontTools, so every machine has a CFF font.
const TUFFY_CFF: &[u8] = include_bytes!("../../aurea-render/fonts/Tuffy.otf");
pub(crate) const SANS: &[u8] = include_bytes!("../../aurea-render/fonts/SerenSans.ttf");

/// Where systems keep installed fonts, for all users and for this one.
fn font_folders() -> Vec<PathBuf> {
    let home = |rest: &str| var_os("HOME").map(|h| Path::new(&h).join(rest));
    let mut folders = Vec::new();
    if let Some(windows) = var_os("WINDIR") {
        folders.push(Path::new(&windows).join("Fonts"));
    }
    if let Some(local) = var_os("LOCALAPPDATA") {
        folders.push(Path::new(&local).join("Microsoft/Windows/Fonts"));
    }
    folders.extend(
        [
            "/System/Library/Fonts",
            "/Library/Fonts",
            "/usr/share/fonts",
            "/usr/local/share/fonts",
        ]
        .map(PathBuf::from),
    );
    folders.extend(
        ["Library/Fonts", ".local/share/fonts", ".fonts"]
            .into_iter()
            .filter_map(home),
    );
    if let Some(extra) = var_os("AUREA_FONT_SAMPLES") {
        folders.extend(split_paths(&extra));
    }
    folders
}

fn is_font(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["ttf", "otf", "ttc", "otc"].contains(&e.to_ascii_lowercase().as_str()))
}

/// Font files at `path`: the file itself, or every font file under the folder.
fn collect(path: &Path, out: &mut Vec<PathBuf>) {
    if path.is_file() {
        if is_font(path) {
            out.push(path.to_path_buf());
        }
    } else if let Ok(entries) = read_dir(path) {
        for entry in entries.flatten() {
            collect(&entry.path(), out);
        }
    }
}

/// Each sample's name and bytes, the embedded fonts first.
pub(crate) fn all() -> Vec<(String, Vec<u8>)> {
    let mut paths = Vec::new();
    for folder in font_folders() {
        collect(&folder, &mut paths);
    }
    paths.sort();
    paths.dedup();
    let mut out = Vec::from([
        ("Tuffy".to_string(), TUFFY.to_vec()),
        ("Tuffy CFF".to_string(), TUFFY_CFF.to_vec()),
        ("Seren Sans".to_string(), SANS.to_vec()),
    ]);
    out.extend(
        paths
            .into_iter()
            .filter_map(|p| Some((p.display().to_string(), read(&p).ok()?))),
    );
    out
}

/// Runs `check` on every face skrifa opens. Those must open here too.
pub(crate) fn each_face(mut check: impl FnMut(&str, &[u8], u32)) {
    for (name, bytes) in all() {
        for index in 0..Font::face_count(&bytes) {
            if skrifa::FontRef::from_index(&bytes, index).is_err() {
                continue;
            }
            assert!(
                Font::from_index(&bytes, index).is_ok(),
                "{name} face {index} opens in skrifa only"
            );
            check(&name, &bytes, index);
        }
    }
}
