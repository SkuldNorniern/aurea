//! Notices when a file of the workspace changes, by looking at modification times. Build output
//! and version control are skipped.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Directories that change on every build, or never matter to one.
const SKIPPED: [&str; 5] = ["target", "build", "node_modules", ".gradle", ".git"];

pub(crate) struct Watch {
    root: PathBuf,
    last: (usize, SystemTime),
}

impl Watch {
    pub(crate) fn new(root: &Path) -> Self {
        let root = root.to_path_buf();
        let last = snapshot(&root);
        Self { root, last }
    }

    /// Whether a file was added, removed or changed since the last look.
    pub(crate) fn changed(&mut self) -> bool {
        let now = snapshot(&self.root);
        let changed = now != self.last;
        self.last = now;
        changed
    }
}

/// How many files there are and the newest modification among them.
fn snapshot(root: &Path) -> (usize, SystemTime) {
    let mut count = 0;
    let mut newest = SystemTime::UNIX_EPOCH;
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if !name.starts_with('.') && !SKIPPED.contains(&name.as_ref()) {
                    dirs.push(entry.path());
                }
                continue;
            }
            count += 1;
            if let Ok(modified) = entry.metadata().and_then(|m| m.modified()) {
                newest = newest.max(modified);
            }
        }
    }
    (count, newest)
}
