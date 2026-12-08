//! The Unicode test files, from the database version the tables come from. They are not in the
//! repository: set `AUREA_UCD` to a folder holding `LineBreakTest.txt` and the others named below.

use aurea_unicode::bidi::{Bidi, Class, Direction, class};
use aurea_unicode::grapheme::ends;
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

/// Levels after L1 for each character of `text`, and the visual order of the characters X9
/// keeps, from one line's runs.
fn resolved(text: &str, base: Option<Direction>) -> (u8, Vec<Option<u8>>, Vec<usize>) {
    let bidi = Bidi::new(text, base);
    let runs = bidi.visual_runs(text, 0..text.len());
    let starts: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    let kept = |c: char| {
        !matches!(
            class(c),
            Class::BoundaryNeutral
                | Class::LeftToRightEmbedding
                | Class::LeftToRightOverride
                | Class::RightToLeftEmbedding
                | Class::RightToLeftOverride
                | Class::PopDirectionalFormat
        )
    };
    let mut levels = vec![None; starts.len()];
    let mut order = Vec::new();
    for run in &runs {
        let mut inside: Vec<usize> = (0..starts.len())
            .filter(|&i| run.range.contains(&starts[i]))
            .collect();
        if run.rtl() {
            inside.reverse();
        }
        for i in inside {
            let c = text[starts[i]..].chars().next().unwrap_or_default();
            if kept(c) {
                levels[i] = Some(run.level);
                order.push(i);
            }
        }
    }
    let level = bidi.paragraphs().first().map_or(0, |p| p.level);
    (level, levels, order)
}

fn parse_levels(field: &str) -> Vec<Option<u8>> {
    field.split_whitespace().map(|l| l.parse().ok()).collect()
}

fn parse_order(field: &str) -> Vec<usize> {
    field
        .split_whitespace()
        .map(|i| i.parse().expect("an index"))
        .collect()
}

#[test]
#[ignore = "needs the Unicode test files; set AUREA_UCD and run with --ignored"]
fn bidi_characters_match_the_unicode_tests() {
    let Some(file) = ucd("BidiCharacterTest.txt") else {
        return;
    };
    let (mut cases, mut failed) = (0, Vec::new());
    for line in file.lines() {
        let fields: Vec<&str> = line.split(';').collect();
        if line.starts_with('#') || fields.len() < 5 {
            continue;
        }
        let text: String = fields[0]
            .split_whitespace()
            .map(|h| char::from_u32(u32::from_str_radix(h, 16).unwrap()).unwrap())
            .collect();
        let base = match fields[1] {
            "0" => Some(Direction::Ltr),
            "1" => Some(Direction::Rtl),
            _ => None,
        };
        cases += 1;
        let (level, levels, order) = resolved(&text, base);
        let want = (
            fields[2].parse::<u8>().unwrap(),
            parse_levels(fields[3]),
            parse_order(fields[4]),
        );
        if (level, &levels, &order) != (want.0, &want.1, &want.2) {
            failed.push(format!("{line}\n  got {level}; {levels:?}; {order:?}"));
        }
    }
    assert!(cases > 10_000, "read {cases} cases");
    assert!(
        failed.is_empty(),
        "{} of {cases} failed:\n{}",
        failed.len(),
        failed[..failed.len().min(10)].join("\n")
    );
}

/// A character of each class, none a paired bracket.
fn of_class(name: &str) -> char {
    let code = match name {
        "L" => 0x41,
        "R" => 0x5d0,
        "AL" => 0x627,
        "EN" => 0x30,
        "ES" => 0x2b,
        "ET" => 0x24,
        "AN" => 0x660,
        "CS" => 0x2c,
        "NSM" => 0x300,
        "BN" => 0xad,
        "B" => 0x2029,
        "S" => 0x09,
        "WS" => 0x20,
        "ON" => 0x21,
        "LRE" => 0x202a,
        "RLE" => 0x202b,
        "PDF" => 0x202c,
        "LRO" => 0x202d,
        "RLO" => 0x202e,
        "LRI" => 0x2066,
        "RLI" => 0x2067,
        "FSI" => 0x2068,
        "PDI" => 0x2069,
        _ => 0,
    };
    char::from_u32(code)
        .filter(|&c| c != '\0')
        .expect("a bidi class name")
}

#[test]
#[ignore = "needs the Unicode test files; set AUREA_UCD and run with --ignored"]
fn bidi_classes_match_the_unicode_tests() {
    let Some(file) = ucd("BidiTest.txt") else {
        return;
    };
    let (mut levels, mut order) = (Vec::new(), Vec::new());
    let (mut cases, mut failed) = (0, Vec::new());
    for line in file.lines() {
        if let Some(rest) = line.strip_prefix("@Levels:") {
            levels = parse_levels(rest);
            continue;
        }
        if let Some(rest) = line.strip_prefix("@Reorder:") {
            order = parse_order(rest);
            continue;
        }
        let Some((input, bits)) = line.split_once(';') else {
            continue;
        };
        if line.starts_with('#') || line.starts_with('@') {
            continue;
        }
        let text: String = input.split_whitespace().map(of_class).collect();
        let bits = u8::from_str_radix(bits.trim(), 16).unwrap();
        for (bit, base) in [
            (1, None),
            (2, Some(Direction::Ltr)),
            (4, Some(Direction::Rtl)),
        ] {
            if bits & bit == 0 {
                continue;
            }
            cases += 1;
            let (_, got_levels, got_order) = resolved(&text, base);
            if got_levels != levels || got_order != order {
                failed.push(format!(
                    "{input} ({base:?})\n  want {levels:?} {order:?}\n  got  {got_levels:?} {got_order:?}"
                ));
            }
        }
    }
    assert!(cases > 100_000, "read {cases} cases");
    assert!(
        failed.is_empty(),
        "{} of {cases} failed:\n{}",
        failed.len(),
        failed[..failed.len().min(10)].join("\n")
    );
}

#[test]
#[ignore = "needs the Unicode test files; set AUREA_UCD and run with --ignored"]
fn grapheme_clusters_match_the_unicode_tests() {
    let Some(file) = ucd("GraphemeBreakTest.txt") else {
        return;
    };
    let (mut cases, mut failed) = (0, Vec::new());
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
        let got: Vec<usize> = ends(&text).collect();
        if got != want {
            failed.push(format!("{case}\n  want {want:?} got {got:?}"));
        }
    }
    assert!(cases > 500, "read {cases} cases");
    assert!(
        failed.is_empty(),
        "{} of {cases} failed:\n{}",
        failed.len(),
        failed[..failed.len().min(20)].join("\n")
    );
}
