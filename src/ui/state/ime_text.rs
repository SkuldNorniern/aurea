//! The text around the caret, for the window's input method.

use std::ops::Range;

use crate::Window;
use crate::ui::text_edit::floor_boundary;

/// The most text kept on each side of the selection, and the longest selection, in bytes.
const REACH: usize = 1024;

/// What the focused field gave this frame, and whether the window has it.
#[derive(Debug, Default)]
pub(crate) struct ImeText {
    text: String,
    selection: Range<usize>,
    /// Set since the frame began.
    given: bool,
    /// The window has some text.
    sent: bool,
    /// The text differs from what the window has.
    stale: bool,
}

impl ImeText {
    pub(crate) fn begin(&mut self) {
        self.given = false;
    }

    /// Sends the text again at the next [`Self::sync`]: a window may track what is typed by itself,
    /// and the field may refuse it.
    pub(crate) fn renew(&mut self) {
        self.stale = true;
    }

    pub(crate) fn set(&mut self, text: &str, selection: Range<usize>) {
        // too much to convert, or not in the text
        if selection.len() > REACH || text.get(selection.clone()).is_none() {
            return;
        }
        let start = floor_boundary(text, selection.start.saturating_sub(REACH));
        let end = floor_boundary(text, selection.end + REACH);
        let near = &text[start..end];
        let selection = selection.start - start..selection.end - start;
        self.given = true;
        if self.text != near || self.selection != selection {
            self.text.clear();
            self.text.push_str(near);
            self.selection = selection;
            self.stale = true;
        }
    }

    /// Gives `window` the text when it changed, or takes it back when no field gave any.
    pub(crate) fn sync(&mut self, window: &Window) {
        let result = match (self.given, self.sent) {
            (true, sent) if self.stale || !sent => {
                window.set_ime_text(&self.text, self.selection.clone())
            }
            (false, true) => window.clear_ime_text(),
            _ => return,
        };
        match result {
            Ok(()) => (self.sent, self.stale) = (self.given, false),
            Err(e) => log::debug!("input method text: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_near_the_selection_on_characters() {
        let text = "한".repeat(2000);
        let mut near = ImeText::default();
        near.set(&text, 3000..3003);
        assert!(near.text.len() < text.len());
        assert_eq!(&near.text[near.selection.clone()], "한");
    }
}
