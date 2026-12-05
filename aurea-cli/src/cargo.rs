//! What the command asks cargo.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The workspace's root directory.
pub(crate) fn workspace_root() -> Result<PathBuf, String> {
    locate(true)?
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| "no workspace".to_owned())
}

/// The Cargo.toml of the package in the current directory.
pub(crate) fn package_manifest() -> Result<PathBuf, String> {
    locate(false)
}

fn locate(workspace: bool) -> Result<PathBuf, String> {
    let mut command = Command::new("cargo");
    command.arg("locate-project");
    if workspace {
        command.arg("--workspace");
    }
    let out = command
        .args(["--message-format", "plain"])
        .output()
        .map_err(|e| format!("cargo: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    Ok(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
}

/// Builds with `args`, cargo's messages going to the terminal as usual, and gives the executable
/// built last, or `None` when the build failed.
pub(crate) fn build(args: &[String]) -> Result<Option<PathBuf>, String> {
    let mut child = Command::new("cargo")
        .arg("build")
        .args(["--message-format", "json-render-diagnostics"])
        .args(args)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cargo: {e}"))?;
    let mut executable = None;
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if line.contains(r#""reason":"compiler-artifact""#)
                && let Some(path) = string_field(&line, "executable")
            {
                executable = Some(PathBuf::from(path));
            }
        }
    }
    let status = child.wait().map_err(|e| format!("cargo: {e}"))?;
    Ok(executable.filter(|_| status.success()))
}

/// The string value of `"name"` in one line of cargo's JSON, unescaped; `None` when it is absent
/// or not a string.
fn string_field(json: &str, name: &str) -> Option<String> {
    let key = format!("\"{name}\":\"");
    let start = json.find(&key)? + key.len();
    let mut value = String::new();
    let mut chars = json[start..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(value),
            '\\' => match chars.next()? {
                'n' => value.push('\n'),
                't' => value.push('\t'),
                'r' => value.push('\r'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    value.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                other => value.push(other),
            },
            c => value.push(c),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::string_field;

    #[test]
    fn fields_come_back_unescaped() {
        let line =
            r#"{"reason":"compiler-artifact","executable":"C:\\a\\b \"c\".exe","fresh":true}"#;
        assert_eq!(
            string_field(line, "executable").as_deref(),
            Some(r#"C:\a\b "c".exe"#)
        );
        assert_eq!(string_field(r#"{"executable":null}"#, "executable"), None);
    }
}
