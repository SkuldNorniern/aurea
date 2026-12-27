//! Multi-line text for source.

use super::base::TextBase;
use super::{TextFeatures, text_widget};
use crate::AureaResult;
use crate::ffi::ng_platform_create_text_editor;
use crate::window::require_ui;
use aurea_foundation::opaque_debug;

/// Source text: a fixed-width face, lines running on, undo.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::TextEditor;
///
/// let source = TextEditor::new()?
///     .initial_content("fn main() {}")?
///     .on_change(|change| println!("typed {:?}", change.inserted))?;
/// # let _ = source;
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct TextEditor {
    base: TextBase,
}

text_widget!(TextEditor);

impl TextEditor {
    /// An empty editor with [`TextFeatures::EDITOR`]. Errors off the UI thread or where the
    /// platform has none.
    pub fn new() -> AureaResult<Self> {
        require_ui()?;
        let handle = unsafe { ng_platform_create_text_editor() };
        Ok(Self {
            base: TextBase::new(handle, true, TextFeatures::EDITOR)?,
        })
    }

    /// An editor with these features.
    #[deprecated(since = "0.2.0", note = "use `TextEditor::new()?.initial_features(f)`")]
    pub fn with_features(features: TextFeatures) -> AureaResult<Self> {
        Self::new()?.initial_features(features)
    }

    /// An editor whose `callback` gets the whole text after each edit the user makes.
    #[deprecated(since = "0.2.0", note = "use `TextEditor::new()?.on_change(f)`")]
    pub fn with_callback<F>(callback: F) -> AureaResult<Self>
    where
        F: Fn(String) + 'static,
    {
        let editor = Self::new()?;
        editor
            .base
            .on_change(move |_, text| callback(text.to_owned()))?;
        Ok(editor)
    }

    /// An editor holding `content`.
    #[deprecated(since = "0.2.0", note = "use `TextEditor::new()?.initial_content(s)`")]
    pub fn with_content(content: &str) -> AureaResult<Self> {
        Self::new()?.initial_content(content)
    }
}

opaque_debug! {
    [] TextEditor, "TextEditor" { base }
}
