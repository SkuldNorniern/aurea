//! Emoji properties.

use crate::grapheme::table;
use crate::tables::emoji::PRESENTATION;
use crate::tables::grapheme::PICTOGRAPHIC;

/// Whether `c` shows as an emoji unless a text variation selector asks otherwise:
/// Emoji_Presentation. Text should draw it from a color emoji font when there is one.
///
/// ```
/// use aurea_unicode::emoji::presentation;
///
/// assert!(presentation('😀') && presentation('⌚'));
/// // a smiley that shows as text unless U+FE0F follows
/// assert!(!presentation('☺') && !presentation('A'));
/// ```
pub fn presentation(c: char) -> bool {
    let code = u32::from(c);
    let at = PRESENTATION.partition_point(|&(_, last)| last < code);
    PRESENTATION
        .get(at)
        .is_some_and(|&(first, _)| first <= code)
}

/// Whether `c` may be part of an emoji: Extended_Pictographic. Digits and skin tones are not.
///
/// ```
/// use aurea_unicode::emoji::pictographic;
///
/// assert!(pictographic('😀') && pictographic('☝') && pictographic('♂'));
/// assert!(!pictographic('1') && !pictographic('A'));
/// ```
pub fn pictographic(c: char) -> bool {
    table(c) & PICTOGRAPHIC != 0
}
