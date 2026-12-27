//! Bidirectional text, as UAX #9 resolves it: an embedding level for each character, and the
//! visual order of a line.
// casts are classes and levels, all under 128, and char indexes, which fit the text's length
#![allow(clippy::cast_possible_truncation)]

use crate::tables::bidi::{
    AL, AN, ASCII, B, BN, CLASS, CLOSING, CS, EN, ES, ET, FSI, L, LRE, LRI, LRO, NSM, ON, OPENING,
    PAIRS, PDF, PDI, R, RLE, RLI, RLO, S, WS, props,
};
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

/// Which way text runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Left to right.
    Ltr,
    /// Right to left.
    Rtl,
}

/// A character's Bidi_Class, which says how it takes part in the algorithm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Class {
    LeftToRight,
    RightToLeft,
    ArabicLetter,
    EuropeanNumber,
    EuropeanSeparator,
    EuropeanTerminator,
    ArabicNumber,
    CommonSeparator,
    NonspacingMark,
    BoundaryNeutral,
    ParagraphSeparator,
    SegmentSeparator,
    WhiteSpace,
    OtherNeutral,
    LeftToRightEmbedding,
    LeftToRightOverride,
    RightToLeftEmbedding,
    RightToLeftOverride,
    PopDirectionalFormat,
    LeftToRightIsolate,
    RightToLeftIsolate,
    FirstStrongIsolate,
    PopDirectionalIsolate,
}

/// The classes in table order.
const CLASSES: [Class; 23] = [
    Class::LeftToRight,
    Class::RightToLeft,
    Class::ArabicLetter,
    Class::EuropeanNumber,
    Class::EuropeanSeparator,
    Class::EuropeanTerminator,
    Class::ArabicNumber,
    Class::CommonSeparator,
    Class::NonspacingMark,
    Class::BoundaryNeutral,
    Class::ParagraphSeparator,
    Class::SegmentSeparator,
    Class::WhiteSpace,
    Class::OtherNeutral,
    Class::LeftToRightEmbedding,
    Class::LeftToRightOverride,
    Class::RightToLeftEmbedding,
    Class::RightToLeftOverride,
    Class::PopDirectionalFormat,
    Class::LeftToRightIsolate,
    Class::RightToLeftIsolate,
    Class::FirstStrongIsolate,
    Class::PopDirectionalIsolate,
];

/// The Bidi_Class of `c`.
///
/// ```
/// use aurea_unicode::bidi::{Class, class};
///
/// assert_eq!(class('a'), Class::LeftToRight);
/// assert_eq!(class('א'), Class::RightToLeft);
/// assert_eq!(class('\u{301}'), Class::NonspacingMark);
/// ```
pub fn class(c: char) -> Class {
    CLASSES[usize::from(raw(c) & CLASS)]
}

/// The table byte of `c`: its class, and whether it is a paired bracket.
#[inline]
fn raw(c: char) -> u8 {
    let code = u32::from(c);
    match ASCII.get(code as usize) {
        Some(&p) => p,
        None => props(code),
    }
}

/// The direction of the first strong character of the first paragraph, skipping isolates (P2),
/// or `None` where it has none.
///
/// ```
/// use aurea_unicode::bidi::{Direction, base_direction};
///
/// assert_eq!(base_direction("123 שלום abc"), Some(Direction::Rtl));
/// assert_eq!(base_direction("\u{2067}שלום\u{2069} abc"), Some(Direction::Ltr));
/// assert_eq!(base_direction("123"), None);
/// ```
pub fn base_direction(text: &str) -> Option<Direction> {
    first_strong(text.chars().map(|c| raw(c) & CLASS), false)
}

/// P2 over `classes`: the first L, R or AL outside isolates. With `isolate`, a PDI outside
/// nested isolates ends the search, as for an FSI's text.
fn first_strong(classes: impl Iterator<Item = u8>, isolate: bool) -> Option<Direction> {
    let mut depth = 0u32;
    for class in classes {
        match class {
            L if depth == 0 => return Some(Direction::Ltr),
            R | AL if depth == 0 => return Some(Direction::Rtl),
            LRI | RLI | FSI => depth += 1,
            PDI if depth > 0 => depth -= 1,
            PDI if isolate => return None,
            B => return None,
            _ => {}
        }
    }
    None
}

/// A paragraph: its bytes, the separator included, and its embedding level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paragraph {
    /// Its bytes in the text.
    pub range: Range<usize>,
    /// 0 for left to right, 1 for right to left.
    pub level: u8,
}

/// Bytes at one level, in visual order among a line's runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    /// Its bytes in the text, in logical order.
    pub range: Range<usize>,
    /// Its embedding level: odd runs right to left.
    pub level: u8,
}

impl Run {
    /// Whether the run reads right to left.
    pub fn rtl(&self) -> bool {
        self.level % 2 == 1
    }
}

/// The resolved levels of a text, by paragraph.
///
/// ```
/// use aurea_unicode::bidi::Bidi;
///
/// let text = "abc אבג def";
/// let bidi = Bidi::new(text, None);
/// let runs = bidi.visual_runs(text, 0..text.len());
/// let order: Vec<&str> = runs.iter().map(|run| &text[run.range.clone()]).collect();
/// assert_eq!(order, ["abc ", "אבג", " def"]);
/// assert!(runs[1].rtl());
/// ```
#[derive(Debug)]
pub struct Bidi {
    /// The level of each byte; a character's bytes share it.
    levels: Vec<u8>,
    paragraphs: Vec<Paragraph>,
}

/// Levels stop here (BD2).
const MAX_DEPTH: u8 = 125;

impl Bidi {
    /// Resolves `text`, every paragraph at `base`, or at its first strong character's direction
    /// when `None` (P2, P3).
    pub fn new(text: &str, base: Option<Direction>) -> Self {
        let mut levels = vec![0; text.len()];
        let mut paragraphs = Vec::new();
        let mut chars = Chars::default();
        let mut start = 0;
        while start < text.len() {
            let end = text[start..]
                .char_indices()
                .find(|&(_, c)| raw(c) & CLASS == B)
                .map_or(text.len(), |(at, c)| start + at + c.len_utf8());
            let body = &text[start..end];
            let level = match base.or_else(|| base_direction(body)) {
                Some(Direction::Rtl) => 1,
                _ => 0,
            };
            if level == 0 && all_left(body) {
                // nothing in it can go right to left: every level stays 0
            } else {
                chars.load(body);
                resolve(&mut chars, level);
                for (k, &at) in chars.starts.iter().enumerate() {
                    let at = start + at as usize;
                    let next = chars.starts.get(k + 1).map_or(end, |&n| start + n as usize);
                    levels[at..next].fill(chars.levels[k]);
                }
            }
            paragraphs.push(Paragraph {
                range: start..end,
                level,
            });
            start = end;
        }
        Self { levels, paragraphs }
    }

    /// The paragraphs, in order.
    pub fn paragraphs(&self) -> &[Paragraph] {
        &self.paragraphs
    }

    /// The level of each byte, before a line's whitespace is reset (L1).
    pub fn levels(&self) -> &[u8] {
        &self.levels
    }

    /// The runs of one line of `text`, the text given to [`Bidi::new`], in visual order: left
    /// to right as shown. `line` stays inside one paragraph.
    pub fn visual_runs(&self, text: &str, line: Range<usize>) -> Vec<Run> {
        // the last paragraph starting at or before the line
        let after = self
            .paragraphs
            .partition_point(|p| p.range.start <= line.start);
        let paragraph = after.checked_sub(1).map_or(0, |i| self.paragraphs[i].level);
        let mut levels = self.levels[line.clone()].to_vec();
        reset_whitespace(&text[line.clone()], &mut levels, paragraph);
        let mut runs: Vec<Run> = Vec::new();
        let mut at = 0;
        while let Some(&level) = levels.get(at) {
            let end = levels[at..]
                .iter()
                .position(|&l| l != level)
                .map_or(levels.len(), |n| at + n);
            runs.push(Run {
                range: line.start + at..line.start + end,
                level,
            });
            at = end;
        }
        reorder(&mut runs);
        runs
    }
}

/// Whether `text` has nothing that can take a level above 0 in a left to right paragraph.
fn all_left(text: &str) -> bool {
    text.chars().all(|c| {
        matches!(
            raw(c) & CLASS,
            L | EN | ES | ET | CS | NSM | BN | B | S | WS | ON
        )
    })
}

/// L1 on one line's byte levels: separators, and whitespace and isolate marks before them or
/// at the end, go to the paragraph level. Characters X9 set aside go with them.
fn reset_whitespace(line: &str, levels: &mut [u8], paragraph: u8) {
    let mut trailing: Option<usize> = None;
    for (at, c) in line.char_indices() {
        let end = at + c.len_utf8();
        match raw(c) & CLASS {
            S | B => {
                levels[trailing.unwrap_or(at)..end].fill(paragraph);
                trailing = None;
            }
            WS | LRI | RLI | FSI | PDI | BN | LRE | LRO | RLE | RLO | PDF => {
                trailing.get_or_insert(at);
            }
            _ => trailing = None,
        }
    }
    if let Some(at) = trailing {
        levels[at..].fill(paragraph);
    }
}

/// L2: from the highest level down to the lowest odd one, reverses every stretch of runs at
/// that level or higher.
fn reorder(runs: &mut [Run]) {
    let Some(highest) = runs.iter().map(|r| r.level).max() else {
        return;
    };
    let lowest_odd = runs.iter().map(|r| r.level | 1).min().unwrap_or(1);
    for level in (lowest_odd..=highest).rev() {
        let mut at = 0;
        while at < runs.len() {
            if runs[at].level < level {
                at += 1;
                continue;
            }
            let end = runs[at..]
                .iter()
                .position(|r| r.level < level)
                .map_or(runs.len(), |n| at + n);
            runs[at..end].reverse();
            at = end;
        }
    }
}

/// One paragraph's characters, kept between paragraphs to reuse their storage.
#[derive(Default)]
struct Chars {
    /// Byte offset of each character in the paragraph.
    starts: Vec<u32>,
    /// Code point of each character, for bracket pairs.
    codes: Vec<u32>,
    /// Table byte of each: original class and bracket type.
    original: Vec<u8>,
    /// Class as the rules change it.
    classes: Vec<u8>,
    levels: Vec<u8>,
    /// X9 sets it aside.
    removed: Vec<bool>,
}

impl Chars {
    fn load(&mut self, body: &str) {
        // a paragraph has at most as many characters as bytes
        self.starts.clear();
        self.starts.reserve(body.len());
        self.codes.clear();
        self.codes.reserve(body.len());
        self.original.clear();
        self.original.reserve(body.len());
        for (at, c) in body.char_indices() {
            self.starts.push(at as u32);
            self.codes.push(u32::from(c));
            self.original.push(raw(c));
        }
        self.classes.clear();
        self.classes.extend(self.original.iter().map(|p| p & CLASS));
        self.levels.clear();
        self.levels.resize(self.original.len(), 0);
        self.removed.clear();
        self.removed.resize(self.original.len(), false);
    }

    fn class(&self, k: usize) -> u8 {
        self.original[k] & CLASS
    }
}

/// An entry of the directional status stack.
#[derive(Clone, Copy)]
struct Status {
    level: u8,
    /// L or R for an override, or ON.
    overriding: u8,
    isolate: bool,
}

/// Resolves the levels of one paragraph at `level`.
fn resolve(chars: &mut Chars, level: u8) {
    let explicit_marks = chars.original.iter().any(|p| {
        matches!(
            p & CLASS,
            LRE | LRO | RLE | RLO | PDF | LRI | RLI | FSI | PDI
        )
    });
    if explicit_marks {
        let matching = matching_pdis(chars);
        explicit(chars, level, &matching);
        let sequences = sequences(chars, &matching);
        // the ends look at explicit levels, before any sequence changes them
        let ends: Vec<(u8, u8)> = sequences
            .iter()
            .map(|sequence| ends(chars, sequence, &matching, level))
            .collect();
        for (sequence, &(sos, eos)) in sequences.iter().zip(&ends) {
            implicit_rules(chars, &sequence.chars, sos, eos);
        }
    } else {
        // no embeddings or isolates: every level is the paragraph's, and all of it one sequence
        chars.levels.fill(level);
        for (removed, &p) in chars.removed.iter_mut().zip(&chars.original) {
            *removed = p & CLASS == BN;
        }
        let mut sequence = Vec::with_capacity(chars.original.len());
        sequence.extend((0..chars.original.len()).filter(|&k| !chars.removed[k]));
        let side = if level % 2 == 1 { R } else { L };
        implicit_rules(chars, &sequence, side, side);
    }
    // characters X9 set aside take the level before them, for the line's runs
    let mut last = level;
    for k in 0..chars.levels.len() {
        if chars.removed[k] {
            chars.levels[k] = last;
        } else {
            last = chars.levels[k];
        }
    }
}

/// W1 to I2 on one isolating run sequence.
fn implicit_rules(chars: &mut Chars, sequence: &[usize], sos: u8, eos: u8) {
    weak(chars, sequence, sos);
    brackets(chars, sequence, sos);
    neutral(chars, sequence, sos, eos);
    implicit(chars, sequence);
}

/// The PDI each isolate initiator matches (BD9), as (initiator, PDI) in order.
fn matching_pdis(chars: &Chars) -> Vec<(usize, usize)> {
    let mut open = Vec::new();
    let mut pairs = Vec::new();
    for k in 0..chars.original.len() {
        match chars.class(k) {
            LRI | RLI | FSI => open.push(k),
            PDI => {
                if let Some(start) = open.pop() {
                    pairs.push((start, k));
                }
            }
            _ => {}
        }
    }
    pairs.sort_unstable();
    pairs
}

fn matching_pdi(matching: &[(usize, usize)], initiator: usize) -> Option<usize> {
    matching
        .binary_search_by_key(&initiator, |&(start, _)| start)
        .ok()
        .map(|i| matching[i].1)
}

/// The directional status of X1 to X8: the stack and its overflow counts.
struct Explicit {
    stack: Vec<Status>,
    overflow_isolates: u32,
    overflow_embeddings: u32,
    valid_isolates: u32,
}

impl Explicit {
    /// X1.
    fn new(paragraph: u8) -> Self {
        let mut stack = Vec::with_capacity(usize::from(MAX_DEPTH) + 2);
        stack.push(Status {
            level: paragraph,
            overriding: ON,
            isolate: false,
        });
        Self {
            stack,
            overflow_isolates: 0,
            overflow_embeddings: 0,
            valid_isolates: 0,
        }
    }

    fn top(&self) -> Status {
        self.stack[self.stack.len() - 1]
    }

    /// Whether a new level `level` fits.
    fn valid(&self, level: u8) -> bool {
        level <= MAX_DEPTH && self.overflow_isolates == 0 && self.overflow_embeddings == 0
    }

    /// X2 to X5: an embedding or override.
    fn embed(&mut self, class: u8) {
        let level = next_level(self.top().level, matches!(class, RLE | RLO));
        if self.valid(level) {
            let overriding = match class {
                RLO => R,
                LRO => L,
                _ => ON,
            };
            self.stack.push(Status {
                level,
                overriding,
                isolate: false,
            });
        } else if self.overflow_isolates == 0 {
            self.overflow_embeddings += 1;
        }
    }

    /// X5a to X5c, after the initiator took the current level.
    fn isolate(&mut self, rtl: bool) {
        let level = next_level(self.top().level, rtl);
        if self.valid(level) {
            self.valid_isolates += 1;
            self.stack.push(Status {
                level,
                overriding: ON,
                isolate: true,
            });
        } else {
            self.overflow_isolates += 1;
        }
    }

    /// X6a, before the PDI takes the level left.
    fn end_isolate(&mut self) {
        if self.overflow_isolates > 0 {
            self.overflow_isolates -= 1;
        } else if self.valid_isolates > 0 {
            self.overflow_embeddings = 0;
            while !self.top().isolate {
                self.stack.pop();
            }
            self.stack.pop();
            self.valid_isolates -= 1;
        }
    }

    /// X7.
    fn end_embedding(&mut self) {
        if self.overflow_isolates > 0 {
        } else if self.overflow_embeddings > 0 {
            self.overflow_embeddings -= 1;
        } else if !self.top().isolate && self.stack.len() >= 2 {
            self.stack.pop();
        }
    }
}

/// X1 to X9: explicit levels from embeddings, overrides and isolates.
fn explicit(chars: &mut Chars, paragraph: u8, matching: &[(usize, usize)]) {
    let mut status = Explicit::new(paragraph);
    for k in 0..chars.original.len() {
        let class = chars.class(k);
        match class {
            RLE | LRE | RLO | LRO => status.embed(class),
            PDF => status.end_embedding(),
            PDI => status.end_isolate(),
            _ => {}
        }
        match class {
            RLE | LRE | RLO | LRO | PDF | BN => chars.removed[k] = true,
            B => chars.levels[k] = paragraph,
            _ => {
                // X5a to X6a: the level of the scope it is in, and any override's class
                let top = status.top();
                chars.levels[k] = top.level;
                if top.overriding != ON {
                    chars.classes[k] = top.overriding;
                }
            }
        }
        if matches!(class, RLI | LRI | FSI) {
            status
                .isolate(class == RLI || (class == FSI && first_strong_inside(chars, k, matching)));
        }
    }
}

/// X5c: whether an FSI's text, up to its matching PDI, starts right to left.
fn first_strong_inside(chars: &Chars, fsi: usize, matching: &[(usize, usize)]) -> bool {
    let end = matching_pdi(matching, fsi).unwrap_or(chars.original.len());
    first_strong((fsi + 1..end).map(|i| chars.class(i)), true) == Some(Direction::Rtl)
}

/// The least odd (`rtl`) or even level above `level`.
fn next_level(level: u8, rtl: bool) -> u8 {
    if rtl {
        (level + 1) | 1
    } else {
        (level + 2) & !1
    }
}

/// An isolating run sequence (BD13): its characters in order, X9's left out.
struct Sequence {
    chars: Vec<usize>,
}

/// X10: level runs, chained across isolates into isolating run sequences.
fn sequences(chars: &Chars, matching: &[(usize, usize)]) -> Vec<Sequence> {
    // level runs (BD7) over the characters X9 keeps
    let mut runs: Vec<Vec<usize>> = Vec::new();
    let mut last_level = None;
    for k in (0..chars.original.len()).filter(|&k| !chars.removed[k]) {
        let level = chars.levels[k];
        match runs.last_mut() {
            Some(run) if last_level == Some(level) => run.push(k),
            _ => runs.push(vec![k]),
        }
        last_level = Some(level);
    }
    let mut sequences: Vec<Sequence> = Vec::new();
    // a PDI that carries on the sequence its initiator ended, and that sequence
    let mut waiting: Vec<(usize, usize)> = Vec::new();
    for run in runs {
        let (first, last) = (run[0], run[run.len() - 1]);
        let carried = if chars.class(first) == PDI {
            waiting
                .iter()
                .position(|&(pdi, _)| pdi == first)
                .map(|i| waiting.swap_remove(i).1)
        } else {
            None
        };
        let at = match carried {
            Some(at) => {
                sequences[at].chars.extend(run);
                at
            }
            None => {
                sequences.push(Sequence { chars: run });
                sequences.len() - 1
            }
        };
        if matches!(chars.class(last), LRI | RLI | FSI)
            && let Some(pdi) = matching_pdi(matching, last)
        {
            waiting.push((pdi, at));
        }
    }
    sequences
}

/// The sos and eos of a sequence (X10): R where the higher level on that side is odd.
fn ends(
    chars: &Chars,
    sequence: &Sequence,
    matching: &[(usize, usize)],
    paragraph: u8,
) -> (u8, u8) {
    let (Some(&first), Some(&last)) = (sequence.chars.first(), sequence.chars.last()) else {
        return (L, L);
    };
    let level = chars.levels[first];
    let before = (0..first)
        .rev()
        .find(|&k| !chars.removed[k])
        .map_or(paragraph, |k| chars.levels[k]);
    let unmatched_initiator =
        matches!(chars.class(last), LRI | RLI | FSI) && matching_pdi(matching, last).is_none();
    let after = if unmatched_initiator {
        paragraph
    } else {
        (last + 1..chars.original.len())
            .find(|&k| !chars.removed[k])
            .map_or(paragraph, |k| chars.levels[k])
    };
    let side = |other: u8| if level.max(other) % 2 == 1 { R } else { L };
    (side(before), side(after))
}

/// W1 to W7: marks, separators and terminators take what is around them.
fn weak(chars: &mut Chars, sequence: &[usize], sos: u8) {
    marks(chars, sequence, sos);
    let classes = &mut chars.classes;
    arabic_numbers(classes, sequence, sos);
    separators(classes, sequence);
    terminators(classes, sequence);
    european_numbers(classes, sequence, sos);
}

/// W1: a mark takes the class before it, but after an isolate initiator or PDI (the character,
/// whatever its class now) it is neutral.
fn marks(chars: &mut Chars, sequence: &[usize], sos: u8) {
    let mut before = sos;
    let mut isolate_mark = false;
    for &k in sequence {
        if chars.classes[k] == NSM {
            chars.classes[k] = if isolate_mark { ON } else { before };
        }
        before = chars.classes[k];
        isolate_mark = matches!(chars.class(k), LRI | RLI | FSI | PDI);
    }
}

/// W2, W3: European numbers after Arabic letters are Arabic numbers; Arabic letters are R.
fn arabic_numbers(classes: &mut [u8], sequence: &[usize], sos: u8) {
    let mut strong = sos;
    for &k in sequence {
        match classes[k] {
            L | R => strong = classes[k],
            AL => {
                strong = AL;
                classes[k] = R;
            }
            EN if strong == AL => classes[k] = AN,
            _ => {}
        }
    }
}

/// W4: one separator between two numbers of a kind joins them.
fn separators(classes: &mut [u8], sequence: &[usize]) {
    for i in 1..sequence.len().saturating_sub(1) {
        let (before, here, after) = (
            classes[sequence[i - 1]],
            classes[sequence[i]],
            classes[sequence[i + 1]],
        );
        if before == after
            && ((before == EN && matches!(here, ES | CS)) || (before == AN && here == CS))
        {
            classes[sequence[i]] = before;
        }
    }
}

/// W5: terminators next to a European number join it.
fn terminators(classes: &mut [u8], sequence: &[usize]) {
    let mut i = 0;
    while i < sequence.len() {
        if classes[sequence[i]] != ET {
            i += 1;
            continue;
        }
        let end = sequence[i..]
            .iter()
            .position(|&k| classes[k] != ET)
            .map_or(sequence.len(), |n| i + n);
        let next_to_number = (i > 0 && classes[sequence[i - 1]] == EN)
            || sequence.get(end).is_some_and(|&k| classes[k] == EN);
        if next_to_number {
            for &k in &sequence[i..end] {
                classes[k] = EN;
            }
        }
        i = end;
    }
}

/// W6, W7: the separators and terminators left are neutral, and European numbers after L
/// are L.
fn european_numbers(classes: &mut [u8], sequence: &[usize], sos: u8) {
    let mut strong = sos;
    for &k in sequence {
        match classes[k] {
            ES | ET | CS => classes[k] = ON,
            L | R => strong = classes[k],
            EN if strong == L => classes[k] = L,
            _ => {}
        }
    }
}

/// The strong direction a class counts as for N0 and N1: numbers are right to left.
fn strong(class: u8) -> Option<u8> {
    match class {
        L => Some(L),
        R | EN | AN => Some(R),
        _ => None,
    }
}

/// Code points that stand for the same bracket: canonical equivalents.
fn bracket(code: u32) -> u32 {
    match code {
        0x2329 => 0x3008,
        0x232a => 0x3009,
        _ => code,
    }
}

/// The bracket pairs of a sequence (BD16), as positions in it, by opening.
fn bracket_pairs(chars: &Chars, sequence: &[usize]) -> Vec<(usize, usize)> {
    let mut open: Vec<(u32, usize)> = Vec::new();
    let mut pairs = Vec::new();
    for (i, &k) in sequence.iter().enumerate() {
        let kind = chars.original[k] & (OPENING | CLOSING);
        if kind == 0 || chars.classes[k] != ON {
            continue;
        }
        let code = chars.codes[k];
        if kind == OPENING {
            if open.len() == 63 {
                return Vec::new();
            }
            let Ok(at) = PAIRS.binary_search_by_key(&code, |&(open, _)| open) else {
                continue;
            };
            open.push((bracket(PAIRS[at].1), i));
        } else if let Some(depth) = open.iter().rposition(|&(want, _)| want == bracket(code)) {
            pairs.push((open[depth].1, i));
            open.truncate(depth);
        }
    }
    pairs.sort_unstable();
    pairs
}

/// N0: a bracket pair takes the direction inside it, or the one before it.
fn brackets(chars: &mut Chars, sequence: &[usize], sos: u8) {
    if !sequence.iter().any(|&k| chars.original[k] & OPENING != 0) {
        return;
    }
    let embedding = if chars.levels[sequence[0]] % 2 == 1 {
        R
    } else {
        L
    };
    for (open, close) in bracket_pairs(chars, sequence) {
        let Some(direction) = pair_direction(chars, sequence, open..close, embedding, sos) else {
            continue;
        };
        for at in [open, close] {
            chars.classes[sequence[at]] = direction;
            // marks after a bracket follow it
            for &k in &sequence[at + 1..] {
                if chars.class(k) != NSM {
                    break;
                }
                chars.classes[k] = direction;
            }
        }
    }
}

/// The direction a bracket pair at `pair` takes: the embedding direction when a strong class
/// inside matches it, else the strong class before the pair when one inside is opposite, else
/// none.
fn pair_direction(
    chars: &Chars,
    sequence: &[usize],
    pair: Range<usize>,
    embedding: u8,
    sos: u8,
) -> Option<u8> {
    let mut opposite = false;
    for &k in &sequence[pair.start + 1..pair.end] {
        match strong(chars.classes[k]) {
            Some(s) if s == embedding => return Some(embedding),
            Some(_) => opposite = true,
            None => {}
        }
    }
    opposite.then(|| {
        sequence[..pair.start]
            .iter()
            .rev()
            .find_map(|&k| strong(chars.classes[k]))
            .unwrap_or(sos)
    })
}

/// N1, N2: neutrals between the same direction take it, the rest the embedding direction.
fn neutral(chars: &mut Chars, sequence: &[usize], sos: u8, eos: u8) {
    let Some(&first) = sequence.first() else {
        return;
    };
    let embedding = if chars.levels[first] % 2 == 1 { R } else { L };
    let classes = &mut chars.classes;
    let mut before = sos;
    let mut i = 0;
    while i < sequence.len() {
        if let Some(s) = strong(classes[sequence[i]]) {
            before = s;
            i += 1;
            continue;
        }
        let end = sequence[i..]
            .iter()
            .position(|&k| strong(classes[k]).is_some())
            .map_or(sequence.len(), |n| i + n);
        let after = sequence
            .get(end)
            .and_then(|&k| strong(classes[k]))
            .unwrap_or(eos);
        let direction = if before == after { before } else { embedding };
        for &k in &sequence[i..end] {
            classes[k] = direction;
        }
        i = end;
    }
}

/// I1, I2: levels go up for what runs against them.
fn implicit(chars: &mut Chars, sequence: &[usize]) {
    for &k in sequence {
        let level = chars.levels[k];
        chars.levels[k] = match (level % 2, chars.classes[k]) {
            (0, R) => level + 1,
            (0, AN | EN) => level + 2,
            (1, L | EN | AN) => level + 1,
            _ => level,
        };
    }
}
