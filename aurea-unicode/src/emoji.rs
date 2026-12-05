//! Emoji properties.

use crate::tables::emoji::PRESENTATION;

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
