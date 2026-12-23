//! The switches every text control shares.

use crate::ffi::{
    NG_TEXT_FEATURE_MONOSPACE, NG_TEXT_FEATURE_READ_ONLY, NG_TEXT_FEATURE_UNDO,
    NG_TEXT_FEATURE_WRAP,
};
use std::os::raw::c_int;

/// The switches for a text control. Set them with
/// [`TextControl::set_features`](super::TextControl::set_features).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextFeatures {
    /// The text cannot be changed by the user.
    pub read_only: bool,
    /// Long lines wrap at the edge instead of scrolling sideways. Multiline controls only.
    pub wrap: bool,
    /// A fixed-width face, for source and logs.
    pub monospace: bool,
    /// Edits can be undone and redone, by keyboard and by
    /// [`TextControl::undo`](super::TextControl::undo). Multiline controls only; a field keeps the
    /// platform's own.
    pub undo: bool,
}

impl TextFeatures {
    /// [`TextField`](super::TextField): one line of input.
    pub const FIELD: Self = Self {
        read_only: false,
        wrap: false,
        monospace: false,
        undo: true,
    };
    /// [`TextView`](super::TextView): prose that wraps.
    pub const VIEW: Self = Self {
        read_only: false,
        wrap: true,
        monospace: false,
        undo: true,
    };
    /// [`TextEditor`](super::TextEditor): source, lines running on.
    pub const EDITOR: Self = Self {
        read_only: false,
        wrap: false,
        monospace: true,
        undo: true,
    };

    /// Returns these features with `read_only` set to `on`.
    #[must_use]
    pub const fn read_only(mut self, on: bool) -> Self {
        self.read_only = on;
        self
    }

    /// Old name of [`read_only`](Self::read_only).
    #[deprecated(since = "0.2.0", note = "use `read_only`")]
    #[must_use]
    pub const fn with_read_only(self, on: bool) -> Self {
        self.read_only(on)
    }

    /// Returns these features with `wrap` set to `on`.
    #[must_use]
    pub const fn wrap(mut self, on: bool) -> Self {
        self.wrap = on;
        self
    }

    /// Old name of [`wrap`](Self::wrap).
    #[deprecated(since = "0.2.0", note = "use `wrap`")]
    #[must_use]
    pub const fn with_wrap(self, on: bool) -> Self {
        self.wrap(on)
    }

    /// Returns these features with `monospace` set to `on`.
    #[must_use]
    pub const fn monospace(mut self, on: bool) -> Self {
        self.monospace = on;
        self
    }

    /// Old name of [`monospace`](Self::monospace).
    #[deprecated(since = "0.2.0", note = "use `monospace`")]
    #[must_use]
    pub const fn with_monospace(self, on: bool) -> Self {
        self.monospace(on)
    }

    /// Returns these features with `undo` set to `on`.
    #[must_use]
    pub const fn undo(mut self, on: bool) -> Self {
        self.undo = on;
        self
    }

    /// Old name of [`undo`](Self::undo).
    #[deprecated(since = "0.2.0", note = "use `undo`")]
    #[must_use]
    pub const fn with_undo(self, on: bool) -> Self {
        self.undo(on)
    }

    /// The native switches to send. Wrap and undo go only to multiline controls.
    pub(crate) fn switches(self, multiline: bool) -> Vec<(c_int, bool)> {
        let mut out = vec![
            (NG_TEXT_FEATURE_READ_ONLY, self.read_only),
            (NG_TEXT_FEATURE_MONOSPACE, self.monospace),
        ];
        if multiline {
            out.push((NG_TEXT_FEATURE_WRAP, self.wrap));
            out.push((NG_TEXT_FEATURE_UNDO, self.undo));
        }
        out
    }

    /// The switches that differ from `old`.
    pub(crate) fn changed_from(self, old: Self, multiline: bool) -> Vec<(c_int, bool)> {
        let before = old.switches(multiline);
        self.switches(multiline)
            .into_iter()
            .zip(before)
            .filter(|(now, was)| now != was)
            .map(|(now, _)| now)
            .collect()
    }
}
