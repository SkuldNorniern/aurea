//! The Unicode test files, from the database version the tables come from. They are not in the
//! repository: set `AUREA_UCD` to a folder holding `LineBreakTest.txt`.

use aurea_unicode::line::breaks;
use std::env;
use std::fs;
use std::path::PathBuf;

/// The test file `name`, `None` when `AUREA_UCD` is not set.
fn ucd(name: &str) -> Option<String> {
    let Ok(dir) = env::var("AUREA_UCD") else {
        eprintln!("skipped: set AUREA_UCD to the folder with {name}");
        return None;
    };
    Some(fs::read_to_string(PathBuf::from(dir).join(name)).expect("test file"))
}

#[test]
#[ignore = "needs the Unicode test files; set AUREA_UCD and run with --ignored"]
fn line_breaks_match_the_unicode_tests() {
    let mut failed = Vec::new();
    let mut cases = 0;
    let Some(file) = ucd("LineBreakTest.txt") else {
        return;
    };
    for line in file.lines() {
        let case = line.split('#').next().unwrap_or_default().trim();
        if case.is_empty() {
            continue;
        }
        let mut text = String::new();
        let mut want = Vec::new();
        for token in case.split_whitespace() {
            match token {
                "÷" if !text.is_empty() => want.push(text.len()),
                "÷" | "×" => {}
                hex => text.push(char::from_u32(u32::from_str_radix(hex, 16).unwrap()).unwrap()),
            }
        }
        cases += 1;
        let got: Vec<usize> = breaks(&text).map(|(at, _)| at).collect();
        if got != want {
            failed.push(format!("{case}\n  want {want:?} got {got:?}"));
        }
    }
    assert!(cases > 10_000, "read {cases} cases");
    assert!(
        failed.is_empty(),
        "{} failed:\n{}",
        failed.len(),
        failed[..failed.len().min(20)].join("\n")
    );
}
