//! Where one user-perceived character ends and the next begins: UAX #29's extended grapheme
//! clusters. A family emoji, a flag, a Hangul syllable kept as letters or a letter with its accents
//! is one cluster, so a caret steps over it whole.

use core::iter;

use crate::tables::grapheme::{
    ASCII, CLASS, CONJUNCT, CONJUNCT_EXTEND, CONSONANT, CONTROL, CR, EXTEND, L, LF, LINKER, LV,
    LVT, PICTOGRAPHIC, PREPEND, REGIONAL_INDICATOR, SPACING_MARK, T, V, ZWJ, props,
};

pub(crate) fn table(c: char) -> u8 {
    let code = u32::from(c);
    if code < 0x80 {
        ASCII[code as usize]
    } else {
        props(code)
    }
}

/// What the rules carry from the characters before the next one.
#[derive(Clone, Copy, Default)]
struct State {
    /// The last character's table byte.
    last: u8,
    /// Regional indicators in a row before the next character.
    flags: usize,
    /// GB11: a pictograph, then extenders, and whether a joiner followed.
    pictograph: Option<bool>,
    /// GB9c: a consonant, then extenders and linkers, and whether a linker came.
    conjunct: Option<bool>,
}

impl State {
    fn start(c: char) -> Self {
        let mut state = Self::default();
        state.take(table(c));
        state
    }

    /// Whether a cluster may end before a character with table byte `next`.
    fn breaks_before(&self, next: u8) -> bool {
        let (a, b) = (self.last & CLASS, next & CLASS);
        match (a, b) {
            // GB3, GB4, GB5
            (CR, LF) => false,
            (CR | LF | CONTROL, _) | (_, CR | LF | CONTROL) => true,
            // GB6, GB7, GB8: Hangul syllables
            (L, L | V | LV | LVT) | (LV | V, V | T) | (LVT | T, T) => false,
            // GB9, GB9a, GB9b
            (_, EXTEND | ZWJ | SPACING_MARK) | (PREPEND, _) => false,
            // GB9c: an Indic conjunct
            _ if self.conjunct == Some(true) && next & CONJUNCT == CONSONANT => false,
            // GB11: an emoji ZWJ sequence
            _ if self.pictograph == Some(true) && next & PICTOGRAPHIC != 0 => false,
            // GB12, GB13: flags pair up
            (REGIONAL_INDICATOR, REGIONAL_INDICATOR) => self.flags.is_multiple_of(2),
            // GB999
            _ => true,
        }
    }

    fn take(&mut self, next: u8) {
        let class = next & CLASS;
        self.flags = if class == REGIONAL_INDICATOR {
            self.flags + 1
        } else {
            0
        };
        self.pictograph = if next & PICTOGRAPHIC != 0 {
            Some(false)
        } else {
            match (self.pictograph, class) {
                (Some(false), EXTEND) => Some(false),
                (Some(false), ZWJ) => Some(true),
                _ => None,
            }
        };
        self.conjunct = match (self.conjunct, next & CONJUNCT) {
            (_, CONSONANT) => Some(false),
            (Some(_), LINKER) => Some(true),
            (Some(linked), CONJUNCT_EXTEND) => Some(linked),
            _ => None,
        };
        self.last = next;
    }
}

/// The byte offsets where clusters of `text` end, in order; the last is `text.len()`.
///
/// ```
/// use aurea_unicode::grapheme::ends;
///
/// // a family is one cluster, and so is 한 written as three letters
/// let family = "👨\u{200D}👩\u{200D}👧";
/// assert_eq!(ends(family).collect::<Vec<_>>(), [family.len()]);
/// assert_eq!(ends("\u{1112}\u{1161}\u{11AB}a").count(), 2);
/// ```
pub fn ends(text: &str) -> impl Iterator<Item = usize> + '_ {
    let mut chars = text.char_indices();
    let mut state = chars.next().map(|(_, c)| State::start(c));
    let mut done = text.is_empty();
    iter::from_fn(move || {
        if done {
            return None;
        }
        let current = state.as_mut()?;
        for (at, c) in chars.by_ref() {
            let next = table(c);
            let ends_here = current.breaks_before(next);
            current.take(next);
            if ends_here {
                return Some(at);
            }
        }
        done = true;
        Some(text.len())
    })
}

/// The end of the cluster that starts at or holds byte `at`: where a caret moving right lands.
pub fn next(text: &str, at: usize) -> usize {
    ends(text).find(|&end| end > at).unwrap_or(text.len())
}

/// The start of the cluster before byte `at`: where a caret moving left lands, and what
/// Backspace deletes back to.
pub fn previous(text: &str, at: usize) -> usize {
    iter::once(0)
        .chain(ends(text))
        .take_while(|&end| end < at)
        .last()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn carets_step_over_whole_clusters() {
        let text = "a🇰🇷e\u{301}👍🏽";
        let cuts: Vec<usize> = ends(text).collect();
        assert_eq!(cuts, [1, 9, 12, text.len()]);
        assert_eq!(next(text, 1), 9, "a flag is two indicators");
        assert_eq!(
            previous(text, text.len()),
            12,
            "a skin tone stays with its hand"
        );
        assert_eq!(previous(text, 12), 9);
        assert_eq!((next(text, text.len()), previous(text, 0)), (text.len(), 0));
        assert_eq!(ends("").count(), 0);
    }
}
