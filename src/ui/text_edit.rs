//! Editing one line of text: a caret, a selection, what an input method is still composing, and
//! undo.

use aurea_foundation::opaque_debug;
use littra::grapheme;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::mem;
use std::ops::Range;

/// How far a caret motion or a deletion goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Step {
    /// One character.
    Char,
    /// To the next word boundary.
    Word,
    /// To the start or end of the line.
    Line,
}

/// Which way a caret motion or a deletion goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Towards the start.
    Back,
    /// Towards the end.
    Forward,
}

/// What a field takes.
#[derive(Clone, Copy, Default)]
#[non_exhaustive]
pub struct Rules<'a> {
    /// Most characters the text may hold.
    pub max_chars: Option<usize>,
    /// Which characters may be typed or pasted; others are dropped.
    pub accept: Option<&'a dyn Fn(char) -> bool>,
    /// Keep line breaks and tabs.
    pub multiline: bool,
    /// Selectable and copyable, never edited.
    pub read_only: bool,
}

crate::ui::builders::builders!(Rules<'a> {
    max_chars: Option<usize>,
    accept: Option<&'a dyn Fn(char) -> bool>,
    multiline: bool,
    read_only: bool,
});

/// Most steps kept for undo, and most bytes of their removed and inserted text.
const HISTORY: usize = 64;
const HISTORY_BYTES: usize = 4 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    None,
    Typing,
    Deleting,
}

/// What the press a drag began with selected: `clicks` 1, 2 and more.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Pressed {
    Caret,
    Word(Range<usize>),
    All,
}

/// One replaced span: `removed` was at `at`, now `inserted` is. `caret` and `anchor` are the
/// selection to restore when this step is applied.
#[derive(Clone, Debug)]
struct Edit {
    at: usize,
    removed: String,
    inserted: String,
    caret: usize,
    anchor: usize,
}

/// The editing state of one text field.
///
/// ```
/// use aurea::ui::text_edit::{Direction, Rules, Step, TextEdit};
///
/// let mut edit = TextEdit::new();
/// let mut text = String::new();
/// edit.insert(&mut text, "hello world", Rules::default());
/// edit.move_caret(&text, Step::Word, Direction::Back, false);
/// assert_eq!(edit.caret(), 6);
/// assert!(edit.undo(&mut text));
/// assert_eq!(text, "");
/// ```
#[derive(Clone)]
pub struct TextEdit {
    caret: usize,
    anchor: usize,
    preedit: String,
    preedit_caret: Option<usize>,
    /// How far the text is scrolled left, in pixels, to keep the caret in sight.
    pub scroll: f32,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    last: Kind,
    /// What a press selected, which a drag from it grows by.
    pressed: Pressed,
    /// Hash of the text as the editor last left it; another text means the app changed it.
    seen: u64,
    /// Characters `max_chars` turned away since the last [`Self::take_refused`].
    refused: usize,
    // Only `TextArea` reads it, and it is absent without `ui-text-edit`.
    #[allow(dead_code)]
    pub(crate) multiline: Option<Box<super::widget::Multiline>>,
}

opaque_debug! {
    // without the undo steps, which may hold a password
    [] TextEdit, "TextEdit" { caret, anchor, scroll }
}

impl Default for TextEdit {
    fn default() -> Self {
        Self::new()
    }
}

impl TextEdit {
    /// Creates an empty field with the caret at the start.
    pub const fn new() -> Self {
        Self {
            caret: 0,
            anchor: 0,
            preedit: String::new(),
            preedit_caret: None,
            scroll: 0.0,
            undo: Vec::new(),
            redo: Vec::new(),
            last: Kind::None,
            pressed: Pressed::Caret,
            seen: 0,
            refused: 0,
            multiline: None,
        }
    }

    /// How many typed or pasted characters `max_chars` turned away since the last call.
    pub fn take_refused(&mut self) -> usize {
        mem::take(&mut self.refused)
    }

    /// Where the caret is.
    pub fn caret(&self) -> usize {
        self.caret
    }

    /// The selected range, start first; empty when nothing is selected.
    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    /// Whether anything is selected.
    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }

    /// Whether `rules` leave room for a character in place of the selection.
    pub(crate) fn has_room(&self, text: &str, rules: Rules<'_>) -> bool {
        room(text, self.selection(), rules) > 0
    }

    /// What is selected in `text`.
    pub fn selected<'t>(&self, text: &'t str) -> &'t str {
        text.get(self.selection()).unwrap_or("")
    }

    /// What the input method is composing, shown at the caret, not yet in the text.
    pub fn preedit(&self) -> &str {
        &self.preedit
    }

    /// The input method's caret inside [`Self::preedit`], if it shows one.
    pub fn preedit_caret(&self) -> Option<usize> {
        self.preedit_caret
    }

    /// Puts both ends back inside `text` and on character boundaries, for text the app changed
    /// itself.
    pub fn clamp(&mut self, text: &str) {
        self.caret = floor_boundary(text, self.caret);
        self.anchor = floor_boundary(text, self.anchor);
    }

    /// Moves the caret to `at`, keeping the selection's other end when `extend`.
    pub fn set_caret(&mut self, text: &str, at: usize, extend: bool) {
        self.caret = floor_boundary(text, at);
        if !extend {
            self.anchor = self.caret;
        }
        self.last = Kind::None;
    }

    /// Selects all the text.
    pub fn select_all(&mut self, text: &str) {
        self.anchor = 0;
        self.caret = text.len();
        self.last = Kind::None;
    }

    /// Selects the word, or the run of spaces or punctuation, around `at`.
    ///
    /// ```
    /// use aurea::ui::text_edit::TextEdit;
    ///
    /// let mut edit = TextEdit::new();
    /// edit.select_word_at("one two", 5);
    /// assert_eq!(edit.selected("one two"), "two");
    /// ```
    pub fn select_word_at(&mut self, text: &str, at: usize) {
        let at = floor_boundary(text, at);
        let class = text[at..]
            .chars()
            .next()
            .or_else(|| text[..at].chars().next_back())
            .map_or(Class::Space, class_of);
        let start = text[..at]
            .char_indices()
            .rev()
            .take_while(|&(_, c)| class_of(c) == class)
            .last()
            .map_or(at, |(i, _)| i);
        let end = text[at..]
            .char_indices()
            .find(|&(_, c)| class_of(c) != class)
            .map_or(text.len(), |(i, _)| at + i);
        self.anchor = start;
        self.caret = end;
        self.last = Kind::None;
    }

    /// A press at `at`: one click puts the caret there, two select the word and more all of it.
    pub(crate) fn press(&mut self, text: &str, at: usize, clicks: u8, extend: bool) {
        match clicks {
            0 | 1 => {
                self.set_caret(text, at, extend);
                self.pressed = Pressed::Caret;
            }
            2 => {
                self.select_word_at(text, at);
                self.pressed = Pressed::Word(self.selection());
            }
            _ => {
                self.select_all(text);
                self.pressed = Pressed::All;
            }
        }
    }

    /// The pointer held at `at` since [`Self::press`]: the selection grows by characters, or by
    /// words after a double click. Whether it changed.
    pub(crate) fn drag(&mut self, text: &str, at: usize) -> bool {
        let before = (self.anchor, self.caret);
        match self.pressed.clone() {
            Pressed::Caret => self.set_caret(text, at, true),
            Pressed::Word(first) => {
                self.select_word_at(text, at);
                let under = self.selection();
                let first = floor_boundary(text, first.start)..floor_boundary(text, first.end);
                (self.anchor, self.caret) = if under.start < first.start {
                    (first.end, under.start)
                } else {
                    (first.start, under.end.max(first.end))
                };
            }
            Pressed::All => {}
        }
        let moved = (self.anchor, self.caret) != before;
        if moved {
            // as a press does: the selection it would replace is another now
            self.cancel_composition();
        }
        moved
    }

    /// Selects the characters `from` to `to`, counted from the end of the selection and negative
    /// before it, as an input method asks with
    /// [`TypedInput::Select`](crate::ui::TypedInput::Select).
    ///
    /// ```
    /// use aurea::ui::text_edit::TextEdit;
    ///
    /// let mut edit = TextEdit::new();
    /// let text = "한글 ok";
    /// edit.set_caret(text, 6, false);
    /// edit.select_near(text, -1, 0);
    /// assert_eq!(edit.selected(text), "글");
    /// ```
    pub fn select_near(&mut self, text: &str, from: i32, to: i32) {
        let near = floor_boundary(text, self.selection().end);
        self.anchor = chars_from(text, near, from.min(to));
        self.caret = chars_from(text, near, from.max(to));
        self.last = Kind::None;
    }

    /// Moves the caret by `step` in `direction`.
    ///
    /// ```
    /// use aurea::ui::text_edit::{Direction, Step, TextEdit};
    ///
    /// let mut edit = TextEdit::new();
    /// let text = "abc";
    /// edit.move_caret(text, Step::Line, Direction::Forward, false);
    /// assert_eq!(edit.caret(), 3);
    /// edit.move_caret(text, Step::Char, Direction::Back, true);
    /// assert_eq!(edit.selection(), 2..3);
    /// ```
    pub fn move_caret(&mut self, text: &str, step: Step, direction: Direction, extend: bool) {
        self.last = Kind::None;
        if !extend && self.has_selection() && step == Step::Char {
            let Range { start, end } = self.selection();
            self.caret = if direction == Direction::Back {
                start
            } else {
                end
            };
            self.anchor = self.caret;
            return;
        }
        self.caret = target(text, self.caret, step, direction);
        if !extend {
            self.anchor = self.caret;
        }
    }

    /// Types `typed` over the selection, kept to `rules`. Returns whether anything went in.
    ///
    /// ```
    /// use aurea::ui::text_edit::{Rules, TextEdit};
    ///
    /// let mut edit = TextEdit::new();
    /// let mut text = String::new();
    /// let rules = Rules::default().max_chars(Some(4));
    /// assert!(edit.insert(&mut text, "abcdef", rules));
    /// assert_eq!(text, "abcd");
    /// assert!(!edit.insert(&mut text, "x", rules));
    /// ```
    pub fn insert(&mut self, text: &mut String, typed: &str, rules: Rules<'_>) -> bool {
        if rules.read_only {
            return false;
        }
        self.clamp(text);
        let (kept, refused) = allowed(text, self.selection(), typed, rules);
        self.refused += refused;
        if kept.is_empty() {
            return false;
        }
        let word_break = kept.chars().any(char::is_whitespace);
        let range = self.selection();
        let kind = if word_break { Kind::None } else { Kind::Typing };
        self.record(text, range.clone(), &kept, kind);
        text.replace_range(range.clone(), &kept);
        self.seen = fingerprint(text);
        self.caret = range.start + kept.len();
        self.anchor = self.caret;
        self.preedit.clear();
        self.preedit_caret = None;
        true
    }

    /// Deletes the selection, or else `step` in `direction` from the caret.
    ///
    /// ```
    /// use aurea::ui::text_edit::{Direction, Step, TextEdit};
    ///
    /// let mut edit = TextEdit::new();
    /// let mut text = String::from("abc");
    /// edit.set_caret(&text, 3, false);
    /// assert!(edit.delete(&mut text, Step::Char, Direction::Back));
    /// assert_eq!(text, "ab");
    /// ```
    pub fn delete(&mut self, text: &mut String, step: Step, direction: Direction) -> bool {
        self.clamp(text);
        let range = if self.has_selection() {
            self.selection()
        } else {
            let to = target(text, self.caret, step, direction);
            self.caret.min(to)..self.caret.max(to)
        };
        if range.is_empty() {
            return false;
        }
        self.record(text, range.clone(), "", Kind::Deleting);
        text.replace_range(range.clone(), "");
        self.seen = fingerprint(text);
        self.caret = range.start;
        self.anchor = range.start;
        true
    }

    /// Takes the selection out of `text` and returns it, for cut.
    ///
    /// ```
    /// use aurea::ui::text_edit::TextEdit;
    ///
    /// let mut edit = TextEdit::new();
    /// let mut text = String::from("copy me");
    /// edit.select_all(&text);
    /// assert_eq!(edit.cut(&mut text).as_deref(), Some("copy me"));
    /// assert_eq!(text, "");
    /// ```
    pub fn cut(&mut self, text: &mut String) -> Option<String> {
        self.clamp(text);
        if !self.has_selection() {
            return None;
        }
        let taken = self.selected(text).to_string();
        self.delete(text, Step::Char, Direction::Back);
        Some(taken)
    }

    /// Sets what the input method is composing; empty ends it.
    pub fn set_preedit(&mut self, _text: &mut String, preedit: &str, caret: Option<usize>) {
        if self.preedit.is_empty() && !preedit.is_empty() {
            self.last = Kind::None;
        }
        self.preedit.clear();
        self.preedit.push_str(preedit);
        self.preedit_caret = caret.filter(|&c| preedit.is_char_boundary(c));
    }

    /// Drops the composition without touching the text or the selection.
    pub fn cancel_composition(&mut self) {
        self.preedit.clear();
        self.preedit_caret = None;
    }

    /// Types the composition into `text` as if committed, so it stays when focus leaves; whether
    /// anything was typed.
    pub fn commit_composition(&mut self, text: &mut String, rules: Rules<'_>) -> bool {
        let composing = self.preedit.clone();
        self.cancel_composition();
        !composing.is_empty() && self.insert(text, &composing, rules)
    }

    /// Goes back one step. Returns false when there is nothing to undo, or the text changed
    /// outside the editor.
    ///
    /// ```
    /// use aurea::ui::text_edit::{Rules, TextEdit};
    ///
    /// let mut edit = TextEdit::new();
    /// let mut text = String::new();
    /// edit.insert(&mut text, "a", Rules::default());
    /// edit.insert(&mut text, " b", Rules::default());
    /// assert!(edit.undo(&mut text));
    /// assert_eq!(text, "a");
    /// assert!(edit.redo(&mut text));
    /// assert_eq!(text, "a b");
    /// ```
    pub fn undo(&mut self, text: &mut String) -> bool {
        self.step_history(text, true)
    }

    /// Whether [`Self::undo`] has a step to take back.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Whether [`Self::redo`] has a step to take again.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Goes forward again after [`Self::undo`].
    pub fn redo(&mut self, text: &mut String) -> bool {
        self.step_history(text, false)
    }

    fn step_history(&mut self, text: &mut String, back: bool) -> bool {
        self.forget_outside_change(text);
        let (from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let Some(edit) = from.pop() else {
            return false;
        };
        if !holds(text, &edit) {
            // The app changed the text under the history.
            self.undo.clear();
            self.redo.clear();
            return false;
        }
        let Edit {
            at,
            removed,
            inserted,
            caret,
            anchor,
        } = edit;
        text.replace_range(at..at + inserted.len(), &removed);
        self.seen = fingerprint(text);
        to.push(Edit {
            at,
            removed: inserted,
            inserted: removed,
            caret: self.caret,
            anchor: self.anchor,
        });
        fit(to);
        self.caret = floor_boundary(text, caret);
        self.anchor = floor_boundary(text, anchor);
        self.last = Kind::None;
        true
    }

    /// Drops the history when `text` is not what the editor left: the app set it.
    fn forget_outside_change(&mut self, text: &str) {
        if self.seen != fingerprint(text) {
            self.undo.clear();
            self.redo.clear();
        }
    }

    /// Records that `range` of `text` is about to be replaced by `with`. Call before the change.
    fn record(&mut self, text: &str, range: Range<usize>, with: &str, kind: Kind) {
        self.forget_outside_change(text);
        let continues = kind != Kind::None && kind == self.last && !self.has_selection();
        self.last = kind;
        let (pre, suf) = affix(&text[range.clone()], with);
        let at = range.start + pre;
        let removed = &text[at..range.end - suf];
        let inserted = &with[pre..with.len() - suf];
        let joined = match self.undo.last_mut() {
            Some(top) if continues && holds(text, top) => {
                join(top, text, at, removed, inserted);
                true
            }
            _ => false,
        };
        if joined {
            fit(&mut self.undo);
            return;
        }
        self.undo.push(Edit {
            at,
            removed: removed.to_string(),
            inserted: inserted.to_string(),
            caret: self.caret,
            anchor: self.anchor,
        });
        fit(&mut self.undo);
        self.redo.clear();
    }
}

fn fingerprint(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Whether the text `edit` put in is still at its place in `text`.
fn holds(text: &str, edit: &Edit) -> bool {
    text.get(edit.at..edit.at + edit.inserted.len()) == Some(edit.inserted.as_str())
}

/// Drops the oldest steps until the stack is within both caps.
fn fit(steps: &mut Vec<Edit>) {
    while steps.len() > HISTORY || size(steps) > HISTORY_BYTES {
        steps.remove(0);
    }
}

fn size(steps: &[Edit]) -> usize {
    steps
        .iter()
        .map(|e| e.removed.len() + e.inserted.len())
        .sum()
}

/// Folds an edit at `at` (`removed` replaced by `inserted`, made on `text`) into `top`, the newest
/// step, so the two undo as one.
fn join(top: &mut Edit, text: &str, at: usize, removed: &str, inserted: &str) {
    let top_end = top.at + top.inserted.len();
    let start = top.at.min(at);
    let end = top_end.max(at + removed.len());
    // Both edits' text over the span they touch, before and after.
    let mut old = text[start..top.at].to_string();
    old.push_str(&top.removed);
    old.push_str(&text[top_end..end]);
    let mut new = text[start..at].to_string();
    new.push_str(inserted);
    new.push_str(&text[at + removed.len()..end]);
    let (pre, suf) = affix(&old, &new);
    top.at = start + pre;
    top.removed = old[pre..old.len() - suf].to_string();
    top.inserted = new[pre..new.len() - suf].to_string();
}

/// Byte lengths of the common prefix and suffix of `old` and `new`, on character boundaries.
fn affix(old: &str, new: &str) -> (usize, usize) {
    let mut prefix = old
        .bytes()
        .zip(new.bytes())
        .take_while(|&(a, b)| a == b)
        .count();
    while !old.is_char_boundary(prefix) || !new.is_char_boundary(prefix) {
        prefix -= 1;
    }
    let room = old.len().min(new.len()) - prefix;
    let mut suffix = old
        .bytes()
        .rev()
        .zip(new.bytes().rev())
        .take_while(|&(a, b)| a == b)
        .count()
        .min(room);
    while !old.is_char_boundary(old.len() - suffix) || !new.is_char_boundary(new.len() - suffix) {
        suffix -= 1;
    }
    (prefix, suffix)
}

/// How many characters may go in `text` in place of `replacing`.
fn room(text: &str, replacing: Range<usize>, rules: Rules<'_>) -> usize {
    rules.max_chars.map_or(usize::MAX, |max| {
        let staying = text.chars().count() - text[replacing].chars().count();
        max.saturating_sub(staying)
    })
}

/// The part of `typed` the rules let in, and how many characters the length limit turned away.
fn allowed(text: &str, replacing: Range<usize>, typed: &str, rules: Rules<'_>) -> (String, usize) {
    let left = room(text, replacing, rules);
    let normalized;
    let typed = if typed.contains('\r') {
        normalized = typed.replace("\r\n", "\n").replace('\r', "\n");
        normalized.as_str()
    } else {
        typed
    };
    let mut fits = typed
        .chars()
        .map(|c| {
            if !rules.multiline && (c == '\n' || c == '\r') {
                ' '
            } else {
                c
            }
        })
        .filter(|&c| {
            ((!c.is_control()) || (rules.multiline && (c == '\n' || c == '\t')))
                && rules.accept.is_none_or(|accept| accept(c))
        });
    let kept: String = fits.by_ref().take(left).collect();
    (kept, fits.count())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Punctuation,
}

fn class_of(c: char) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Punctuation
    }
}

fn target(text: &str, at: usize, step: Step, direction: Direction) -> usize {
    match (step, direction) {
        // what shows as one character: a family emoji, a flag, a Hangul syllable kept as letters
        (Step::Char, Direction::Back) => grapheme::previous(text, at),
        (Step::Char, Direction::Forward) => grapheme::next(text, at),
        (Step::Word, Direction::Back) => word_back(text, at),
        (Step::Word, Direction::Forward) => word_forward(text, at),
        (Step::Line, Direction::Back) => 0,
        (Step::Line, Direction::Forward) => text.len(),
    }
}

fn word_back(text: &str, at: usize) -> usize {
    let mut chars = text[..at]
        .char_indices()
        .rev()
        .skip_while(|&(_, c)| c.is_whitespace());
    let Some((mut start, first)) = chars.next() else {
        return 0;
    };
    let class = class_of(first);
    for (i, c) in chars {
        if class_of(c) != class {
            break;
        }
        start = i;
    }
    start
}

fn word_forward(text: &str, at: usize) -> usize {
    let rest = &text[at..];
    let Some(first) = rest.chars().next() else {
        return at;
    };
    let class = class_of(first);
    let word_end = rest
        .char_indices()
        .find(|&(_, c)| class_of(c) != class)
        .map_or(rest.len(), |(i, _)| i);
    let spaces = rest[word_end..]
        .char_indices()
        .find(|&(_, c)| !c.is_whitespace())
        .map_or(rest.len() - word_end, |(i, _)| i);
    at + word_end + if class == Class::Space { 0 } else { spaces }
}

/// The offset `count` characters from `at`, stopping at the ends of `text`.
fn chars_from(text: &str, at: usize, count: i32) -> usize {
    let steps = count.unsigned_abs() as usize;
    if steps == 0 {
        return at;
    }
    if count < 0 {
        let mut before = text[..at].char_indices().rev();
        return before.nth(steps - 1).map_or(0, |(i, _)| i);
    }
    let mut after = text[at..].char_indices();
    after.nth(steps).map_or(text.len(), |(i, _)| at + i)
}

pub(crate) fn floor_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

opaque_debug! {
    [] Rules<'_>, "Rules" { max_chars, multiline, read_only }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editing(text: &str) -> (String, TextEdit) {
        let mut edit = TextEdit::new();
        edit.set_caret(text, text.len(), false);
        (text.to_string(), edit)
    }

    #[test]
    fn motion_steps_over_whole_characters() {
        let (text, mut edit) = editing("가a😀");
        edit.move_caret(&text, Step::Char, Direction::Back, false);
        assert_eq!(edit.caret(), "가a".len());
        edit.move_caret(&text, Step::Char, Direction::Back, false);
        edit.move_caret(&text, Step::Char, Direction::Back, false);
        assert_eq!(edit.caret(), 0);
        edit.move_caret(&text, Step::Char, Direction::Back, false);
        assert_eq!(edit.caret(), 0);
    }

    #[test]
    fn backspace_and_arrows_take_what_shows_as_one_character() {
        let family = "👨\u{200D}👩\u{200D}👧";
        let decomposed = "\u{1112}\u{1161}\u{11AB}";
        let (mut text, mut edit) = editing(&format!("a🇰🇷{decomposed}{family}"));
        edit.delete(&mut text, Step::Char, Direction::Back);
        assert_eq!(text, format!("a🇰🇷{decomposed}"), "the family goes whole");
        edit.delete(&mut text, Step::Char, Direction::Back);
        assert_eq!(text, "a🇰🇷", "and 한 kept as letters");
        edit.move_caret(&text, Step::Char, Direction::Back, false);
        assert_eq!(edit.caret(), 1, "a flag is one step");
    }

    #[test]
    fn word_motion_skips_spaces_and_stops_at_punctuation() {
        let text = "hello,  big world";
        let mut edit = TextEdit::new();
        edit.set_caret(text, text.len(), false);
        edit.move_caret(text, Step::Word, Direction::Back, false);
        assert_eq!(&text[edit.caret()..], "world");
        edit.move_caret(text, Step::Word, Direction::Back, false);
        assert_eq!(&text[edit.caret()..], "big world");
        edit.move_caret(text, Step::Word, Direction::Back, false);
        assert_eq!(&text[edit.caret()..], ",  big world");
        edit.set_caret(text, 0, false);
        edit.move_caret(text, Step::Word, Direction::Forward, false);
        assert_eq!(&text[edit.caret()..], ",  big world");
        edit.move_caret(text, Step::Word, Direction::Forward, false);
        assert_eq!(&text[edit.caret()..], "big world");
    }

    #[test]
    fn rules_cut_a_paste_down_to_what_fits() {
        let (mut text, mut edit) = editing("12");
        let digits = |c: char| c.is_ascii_digit();
        let rules = Rules {
            max_chars: Some(5),
            accept: Some(&digits),
            ..Rules::default()
        };
        edit.insert(&mut text, "3a4b5678", rules);
        assert_eq!(text, "12345");
        assert!(!edit.insert(&mut text, "9", rules));
    }

    #[test]
    fn a_pasted_line_break_becomes_a_space() {
        let (mut text, mut edit) = editing("");
        edit.insert(&mut text, "a\r\nb\tc", Rules::default());
        assert_eq!(text, "a bc", "crlf is one break");
    }

    #[test]
    fn a_composition_replaces_the_selection_and_stays_out_of_the_text() {
        let (mut text, mut edit) = editing("old");
        edit.select_all(&text);
        edit.set_preedit(&mut text, "ㅎ", Some(3));
        assert_eq!((text.as_str(), edit.preedit()), ("old", "ㅎ"));
        edit.insert(&mut text, "한", Rules::default());
        edit.set_preedit(&mut text, "", None);
        assert_eq!((text.as_str(), edit.preedit()), ("한", ""));
    }

    #[test]
    fn a_typed_word_undoes_as_one_step() {
        let (mut text, mut edit) = editing("");
        for c in ["h", "i", " ", "y", "o"] {
            edit.insert(&mut text, c, Rules::default());
        }
        assert_eq!(text, "hi yo");
        edit.undo(&mut text);
        assert_eq!(text, "hi ");
        edit.undo(&mut text);
        assert_eq!(text, "hi");
        edit.undo(&mut text);
        assert_eq!(text, "");
        edit.redo(&mut text);
        assert_eq!(text, "hi");
        assert_eq!(edit.caret(), 2);
    }

    #[test]
    fn cancelling_composition_preserves_selection_and_undo_history() {
        let (mut text, mut edit) = editing("old");
        edit.select_all(&text);
        edit.set_preedit(&mut text, "ㅎ", Some(3));
        edit.set_preedit(&mut text, "", None);
        assert_eq!(text, "old");
        assert_eq!(edit.selection(), 0..3);
        assert!(!edit.undo(&mut text));
        edit.set_preedit(&mut text, "ㅎ", Some(3));
        assert!(edit.insert(&mut text, "한", Rules::default()));
        assert!(edit.preedit().is_empty());
        assert!(edit.undo(&mut text));
        assert_eq!(text, "old");
    }

    #[test]
    fn wholly_rejected_input_keeps_selected_text() {
        let (mut text, mut edit) = editing("123");
        edit.select_all(&text);
        let accept = |c: char| c.is_ascii_digit();
        let rules = Rules {
            max_chars: None,
            accept: Some(&accept),
            ..Rules::default()
        };
        assert!(!edit.insert(&mut text, "x", rules));
        assert_eq!(text, "123");
        assert_eq!(edit.selection(), 0..3);
        assert!(!edit.undo(&mut text));
        assert!(edit.insert(&mut text, "x4", rules));
        assert_eq!(text, "4");
    }

    #[test]
    fn a_new_edit_after_undo_drops_the_redo() {
        let (mut text, mut edit) = editing("");
        edit.insert(&mut text, "a", Rules::default());
        edit.undo(&mut text);
        edit.insert(&mut text, "b", Rules::default());
        assert!(!edit.redo(&mut text));
        assert_eq!(text, "b");
    }

    #[test]
    fn history_is_bounded() {
        let (mut text, mut edit) = editing("");
        for _ in 0..HISTORY * 2 {
            edit.insert(&mut text, " ", Rules::default());
        }
        let mut steps = 0;
        while edit.undo(&mut text) {
            steps += 1;
        }
        assert_eq!(steps, HISTORY);
    }

    #[test]
    fn undo_after_the_app_replaces_the_text_leaves_it_alone() {
        let (mut text, mut edit) = editing("abc");
        edit.delete(&mut text, Step::Char, Direction::Back);
        assert_eq!(text, "ab");
        text.replace_range(.., "xyz");
        assert!(!edit.undo(&mut text));
        assert_eq!(text, "xyz");
    }

    #[test]
    fn a_drag_after_a_double_click_grows_by_words() {
        let text = "one two three";
        let mut edit = TextEdit::new();
        edit.press(text, 5, 2, false);
        edit.set_preedit(&mut text.to_string(), "x", None);
        assert!(!edit.drag(text, 5), "held still keeps the word");
        assert_eq!(edit.preedit(), "x");
        assert_eq!(edit.selected(text), "two");
        edit.drag(text, 10);
        assert_eq!(edit.preedit(), "", "a drag ends the composition");
        assert_eq!(edit.selected(text), "two three");
        edit.drag(text, 1);
        assert_eq!(edit.selected(text), "one two");
        edit.press(text, 5, 3, false);
        assert!(!edit.drag(text, 1));
        assert_eq!(edit.selected(text), text);
    }

    #[test]
    fn typing_after_the_app_shortened_the_text_goes_at_its_end() {
        let mut edit = TextEdit::new();
        edit.set_caret("long text", 9, false);
        let mut text = String::from("한");
        assert!(edit.insert(&mut text, "a", Rules::default()));
        assert_eq!(text, "한a");
    }

    #[test]
    fn clamp_mends_positions_after_the_text_shrank() {
        let (mut text, mut edit) = editing("가나다");
        text.truncate(3);
        text.push('x');
        edit.clamp(&text);
        assert!(text.is_char_boundary(edit.caret()));
        assert!(edit.caret() <= text.len());
    }

    #[test]
    fn a_small_edit_in_a_big_document_keeps_little_history() {
        let big = "text ".repeat(1 << 18);
        let (mut text, mut edit) = editing(&big);
        edit.set_caret(&text, big.len() / 2, false);
        edit.insert(&mut text, "é", Rules::default());
        edit.delete(&mut text, Step::Char, Direction::Back);
        edit.insert(&mut text, "한", Rules::default());
        assert!(size(&edit.undo) < 64);
        for _ in 0..3 {
            assert!(edit.undo(&mut text));
        }
        assert_eq!(text, big);
        for _ in 0..100 {
            edit.insert(&mut text, "a", Rules::default());
        }
        assert_eq!(edit.undo.len(), 1);
        assert!(size(&edit.undo) < 256);
    }

    #[test]
    fn undo_and_redo_keep_multibyte_text_at_the_edit_boundary() {
        let (mut text, mut edit) = editing("가é😀");
        let mut states = vec![text.clone()];
        edit.set_caret(&text, 3, false);
        edit.insert(&mut text, "é", Rules::default());
        states.push(text.clone());
        edit.set_caret(&text, 3, false);
        edit.set_caret(&text, 5, true);
        edit.insert(&mut text, "è", Rules::default());
        states.push(text.clone());
        edit.select_all(&text);
        edit.insert(&mut text, "가é한😀", Rules::default());
        states.push(text.clone());
        edit.delete(&mut text, Step::Char, Direction::Back);
        states.push(text.clone());
        for want in states.iter().rev().skip(1) {
            assert!(edit.undo(&mut text));
            assert_eq!(&text, want);
        }
        assert!(!edit.undo(&mut text));
        for want in &states[1..] {
            assert!(edit.redo(&mut text));
            assert_eq!(&text, want);
        }
    }

    #[test]
    fn replacing_all_text_undoes_and_redoes() {
        let original = "some 한글 😀 text";
        let (mut text, mut edit) = editing(original);
        edit.select_all(&text);
        edit.insert(&mut text, "some 한국 😀 text!", Rules::default());
        assert_eq!(text, "some 한국 😀 text!");
        assert!(edit.undo(&mut text));
        assert_eq!(
            (text.as_str(), edit.selection()),
            (original, 0..original.len())
        );
        assert!(edit.redo(&mut text));
        assert_eq!(text, "some 한국 😀 text!");
    }

    #[test]
    fn a_full_text_has_room_only_in_place_of_a_selection() {
        let rules = Rules::default().max_chars(Some(4));
        let mut edit = TextEdit::default();
        assert!(edit.has_room("abc", rules));
        assert!(!edit.has_room("abcd", rules));
        edit.select_all("abcd");
        assert!(edit.has_room("abcd", rules));
    }

    #[test]
    fn a_run_of_backspaces_undoes_as_one_step() {
        let (mut text, mut edit) = editing("abc한");
        edit.delete(&mut text, Step::Char, Direction::Back);
        edit.delete(&mut text, Step::Char, Direction::Back);
        assert_eq!(text, "ab");
        assert!(edit.undo(&mut text));
        assert_eq!(text, "abc한");
        assert!(!edit.undo(&mut text));
    }
}
