//! Text controls.

mod base;
mod change;
mod editor;
mod features;
mod field;
mod offsets;
mod view;

pub use change::TextChange;
pub use editor::TextEditor;
pub use features::TextFeatures;
pub use field::TextField;
pub use view::TextView;

use crate::AureaResult;
use crate::elements::Element;
use std::ops::Range;

mod sealed {
    /// Only Aurea's text widgets have a text core.
    #[allow(unnameable_types, reason = "sealed: no app implements it")]
    pub trait Sealed {
        fn text_base(&self) -> &super::base::TextBase;
    }
}

/// What every text control can do.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::{TextControl, TextEditor};
///
/// fn shout(text: &impl TextControl) -> aurea::AureaResult<()> {
///     text.set_content(&text.content()?.to_uppercase())
/// }
///
/// shout(&TextEditor::new()?.initial_content("hello")?)?;
/// # Ok(())
/// # }
/// ```
pub trait TextControl: Element + sealed::Sealed {
    /// The whole text.
    fn content(&self) -> AureaResult<String> {
        self.text_base().text()
    }

    /// Replaces all the text, which starts a new undo history. Errors on a NUL.
    fn set_content(&self, content: &str) -> AureaResult<()> {
        self.text_base().set_text(content)
    }

    /// The whole text.
    #[deprecated(since = "0.2.0", note = "use `content`")]
    fn text(&self) -> AureaResult<String> {
        self.content()
    }

    /// Replaces all the text.
    #[deprecated(since = "0.2.0", note = "use `set_content`")]
    fn set_text(&self, text: &str) -> AureaResult<()> {
        self.set_content(text)
    }

    /// Counts every change to the text, the user's and the app's.
    fn revision(&self) -> u64 {
        self.text_base().revision()
    }

    /// The selected bytes; empty at the cursor when nothing is selected.
    fn selection(&self) -> AureaResult<Range<usize>> {
        self.text_base().selection()
    }

    /// Selects the bytes in `range`. Errors when it does not fall on characters. On macOS a field
    /// takes a selection only while it is being edited.
    fn set_selection(&self, range: Range<usize>) -> AureaResult<()> {
        self.text_base().set_selection(range)
    }

    /// Replaces `range` with `with`, as one undoable edit, and puts the cursor after it.
    fn replace(&self, range: Range<usize>, with: &str) -> AureaResult<()> {
        self.text_base().replace(range, with)
    }

    /// Replaces the selected text with `with`, as one undoable edit.
    fn replace_selection(&self, with: &str) -> AureaResult<()> {
        let base = self.text_base();
        base.replace(base.selection()?, with)
    }

    /// Undoes the last edit.
    fn undo(&self) -> AureaResult<()> {
        self.text_base().undo(false)
    }

    /// Redoes the last undone edit.
    fn redo(&self) -> AureaResult<()> {
        self.text_base().undo(true)
    }

    /// Whether there is an edit to undo.
    fn can_undo(&self) -> bool {
        self.text_base().can_undo(false)
    }

    /// Whether there is an undone edit to redo.
    fn can_redo(&self) -> bool {
        self.text_base().can_undo(true)
    }

    /// The features this control has.
    fn features(&self) -> TextFeatures {
        self.text_base().features()
    }

    /// Sets the features this control has.
    fn set_features(&self, features: TextFeatures) -> AureaResult<()> {
        self.text_base().set_features(features)
    }

    /// Calls `listener` after each edit the user makes, typing, pasting or undoing by keyboard,
    /// in place of the one before. Errors where the platform cannot report edits.
    fn set_on_change(&self, listener: impl Fn(&TextChange) + 'static) -> AureaResult<()>
    where
        Self: Sized,
    {
        self.text_base()
            .on_change(move |change, _| listener(change))
    }
}

/// The parts every text widget has the same way.
macro_rules! text_widget {
    ($widget:ty) => {
        impl crate::elements::widgets::text::sealed::Sealed for $widget {
            fn text_base(&self) -> &crate::elements::widgets::text::base::TextBase {
                &self.base
            }
        }

        impl crate::elements::widgets::text::TextControl for $widget {}

        impl crate::elements::Element for $widget {
            fn native(&self) -> &crate::elements::NativeElement {
                self.base.native()
            }
        }

        impl $widget {
            /// Builder form of [`Self::set_content`].
            pub fn initial_content(self, content: &str) -> crate::AureaResult<Self> {
                self.base.set_text(content)?;
                Ok(self)
            }

            /// Builder form of
            /// [`TextControl::set_features`](crate::elements::TextControl::set_features).
            pub fn initial_features(
                self,
                features: crate::elements::TextFeatures,
            ) -> crate::AureaResult<Self> {
                self.base.set_features(features)?;
                Ok(self)
            }

            /// Stops the user changing the text, or lets them again.
            pub fn read_only(self, on: bool) -> crate::AureaResult<Self> {
                self.base.set_features(self.base.features().read_only(on))?;
                Ok(self)
            }

            /// Builder form of
            /// [`TextControl::set_on_change`](crate::elements::TextControl::set_on_change).
            pub fn on_change(
                self,
                listener: impl Fn(&crate::elements::TextChange) + 'static,
            ) -> crate::AureaResult<Self> {
                self.base.on_change(move |change, _| listener(change))?;
                Ok(self)
            }

            /// Replaces all the text. Same as
            /// [`TextControl::set_content`](crate::elements::TextControl::set_content).
            pub fn set_content(&self, content: &str) -> crate::AureaResult<()> {
                self.base.set_text(content)
            }

            /// The whole text.
            pub fn content(&self) -> crate::AureaResult<String> {
                self.base.text()
            }

            /// See [`content`](Self::content).
            #[deprecated(since = "0.2.0", note = "use `content`")]
            pub fn get_content(&self) -> crate::AureaResult<String> {
                self.content()
            }
        }
    };
}

use text_widget;

#[cfg(test)]
mod tests {
    #[allow(unused_imports)]
    use super::*;

    #[cfg(all(test, any(target_os = "windows", target_os = "linux")))]
    mod native {
        //! The text API on the native controls, the same checks on each platform; only typing as the
        //! user differs.

        use super::*;
        use crate::elements::{Axis, Container, Shared, Stack};
        use crate::{AureaError, Window};
        use std::cell::RefCell;
        use std::rc::Rc;

        #[cfg(target_os = "windows")]
        fn type_text(control: &impl Element, text: &str) {
            use std::ffi::c_void;
            const WM_CHAR: u32 = 0x0102;
            #[link(name = "user32")]
            unsafe extern "system" {
                fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
            }
            for unit in text.encode_utf16() {
                unsafe { SendMessageW(control.handle(), WM_CHAR, usize::from(unit), 0) };
            }
        }

        #[cfg(target_os = "linux")]
        fn type_text(control: &impl Element, text: &str) {
            use std::ffi::{CString, c_void};
            use std::os::raw::{c_char, c_int};
            unsafe extern "C" {
                fn gtk_bin_get_child(bin: *mut c_void) -> *mut c_void;
                fn gtk_text_view_get_buffer(view: *mut c_void) -> *mut c_void;
                fn gtk_text_view_get_editable(view: *mut c_void) -> c_int;
                fn gtk_text_buffer_insert_interactive_at_cursor(
                    buffer: *mut c_void,
                    text: *const c_char,
                    len: c_int,
                    editable: c_int,
                ) -> c_int;
            }
            let text = CString::new(text).unwrap_or_default();
            unsafe {
                let view = gtk_bin_get_child(control.handle());
                let editable = gtk_text_view_get_editable(view);
                gtk_text_buffer_insert_interactive_at_cursor(
                    gtk_text_view_get_buffer(view),
                    text.as_ptr(),
                    -1,
                    editable,
                );
            }
        }

        fn editor_in(window: &mut Window) -> AureaResult<Shared<TextEditor>> {
            let editor = Shared::new(TextEditor::new()?);
            let mut root = Stack::new(Axis::Column)?;
            root.add_weighted(editor.clone(), 1.0)?;
            window.set_content(root)?;
            Ok(editor)
        }

        fn selects_and_replaces_in_bytes(editor: &TextEditor) -> AureaResult<()> {
            editor.set_content(
                "a한🙂b
c",
            )?;
            editor.set_selection(4..8)?;
            assert_eq!(editor.selection()?, 4..8);
            editor.replace_selection("X")?;
            assert_eq!(
                editor.content()?,
                "a한Xb
c"
            );
            assert_eq!(editor.selection()?, 5..5, "cursor after the replacement");
            editor.replace(7..8, "line")?;
            assert_eq!(
                editor.content()?,
                "a한Xb
line"
            );
            assert!(matches!(
                editor.set_selection(2..3),
                Err(AureaError::InvalidTextRange)
            ));
            assert!(matches!(
                editor.replace(5..99, ""),
                Err(AureaError::InvalidTextRange)
            ));
            Ok(())
        }

        fn undoes_and_redoes(editor: &TextEditor) -> AureaResult<()> {
            editor.set_content("one")?;
            assert!(!editor.can_undo(), "new text starts a new history");
            editor.replace(3..3, " two")?;
            assert!(editor.can_undo());
            editor.undo()?;
            assert_eq!(editor.content()?, "one");
            assert!(editor.can_redo());
            editor.redo()?;
            assert_eq!(editor.content()?, "one two");
            Ok(())
        }

        fn reports_only_the_users_edits(editor: &Shared<TextEditor>) -> AureaResult<()> {
            let seen = Rc::new(RefCell::new(Vec::new()));
            let log = Rc::clone(&seen);
            editor
                .borrow()
                .set_on_change(move |c| log.borrow_mut().push(c.clone()))?;
            editor.borrow().set_content("ab")?;
            editor.borrow().replace(2..2, "c")?;
            assert!(seen.borrow().is_empty());
            let before = editor.borrow().revision();
            editor.borrow().set_selection(3..3)?;
            type_text(&*editor.borrow(), "한");
            let seen = seen.borrow();
            assert_eq!(seen.len(), 1, "{seen:?}");
            assert_eq!(
                (seen[0].range.clone(), seen[0].inserted.as_str()),
                (3..3, "한")
            );
            assert!(seen[0].revision > before);
            Ok(())
        }

        fn switches_features(editor: &TextEditor) -> AureaResult<()> {
            assert_eq!(editor.features(), TextFeatures::EDITOR);
            editor.set_content("fixed")?;
            editor.set_features(TextFeatures::EDITOR.read_only(true))?;
            editor.set_selection(5..5)?;
            type_text(editor, "!");
            assert_eq!(editor.content()?, "fixed", "typed into a read-only editor");
            editor.set_features(TextFeatures::VIEW)?;
            assert_eq!(editor.features(), TextFeatures::VIEW);
            type_text(editor, "!");
            assert_eq!(editor.content()?, "fixed!");
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn selection_and_replace_work_in_bytes() -> AureaResult<()> {
            let mut window = Window::new("select", (400, 300))?;
            selects_and_replaces_in_bytes(&editor_in(&mut window)?.borrow())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn edits_undo_and_redo() -> AureaResult<()> {
            let mut window = Window::new("undo", (400, 300))?;
            undoes_and_redoes(&editor_in(&mut window)?.borrow())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn only_the_users_edits_are_reported() -> AureaResult<()> {
            let mut window = Window::new("changes", (400, 300))?;
            reports_only_the_users_edits(&editor_in(&mut window)?)
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn features_switch_at_runtime() -> AureaResult<()> {
            let mut window = Window::new("features", (400, 300))?;
            switches_features(&editor_in(&mut window)?.borrow())
        }

        #[cfg(target_os = "windows")]
        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn the_richedit_2_fallback_shares_the_api() -> AureaResult<()> {
            use std::ffi::c_void;
            use std::os::raw::c_int;
            unsafe extern "C" {
                fn ng_windows_force_old_rich_edit(on: c_int);
            }
            #[link(name = "user32")]
            unsafe extern "system" {
                fn GetClassNameW(hwnd: *mut c_void, name: *mut u16, len: i32) -> i32;
            }
            let old = || -> AureaResult<(Window, Shared<TextEditor>)> {
                let mut window = Window::new("richedit 2", (400, 300))?;
                unsafe { ng_windows_force_old_rich_edit(1) };
                let editor = editor_in(&mut window);
                unsafe { ng_windows_force_old_rich_edit(0) };
                let editor = editor?;
                let mut name = [0u16; 32];
                let len = unsafe { GetClassNameW(editor.handle(), name.as_mut_ptr(), 32) };
                assert_eq!(
                    String::from_utf16_lossy(&name[..usize::try_from(len).unwrap_or(0)]),
                    "RichEdit20W"
                );
                Ok((window, editor))
            };
            let (_window, editor) = old()?;
            selects_and_replaces_in_bytes(&editor.borrow())?;
            let (_window, editor) = old()?;
            undoes_and_redoes(&editor.borrow())?;
            let (_window, editor) = old()?;
            reports_only_the_users_edits(&editor)?;
            let (_window, editor) = old()?;
            switches_features(&editor.borrow())
        }

        #[cfg(target_os = "linux")]
        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn typed_words_undo_together() -> AureaResult<()> {
            let mut window = Window::new("words", (400, 300))?;
            let editor = editor_in(&mut window)?;
            let editor = editor.borrow();
            for key in ["h", "e", "y", " ", "x"] {
                type_text(&*editor, key);
            }
            let mut steps = Vec::new();
            while editor.can_undo() {
                editor.undo()?;
                steps.push(editor.content()?);
            }
            assert_eq!(steps, ["hey ", "hey", ""]);
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_field_shares_the_api() -> AureaResult<()> {
            let _window = Window::new("field", (400, 300))?;
            let field = TextField::new()?.initial_content("hello")?;
            field.set_selection(1..3)?;
            assert_eq!(field.selection()?, 1..3);
            field.replace_selection("EE")?;
            assert_eq!(field.content()?, "hEElo");
            field.set_features(TextFeatures::FIELD.read_only(true))?;
            assert!(field.features().read_only);
            Ok(())
        }
    }

    #[cfg(all(test, feature = "widgets", target_os = "windows"))]
    mod win32 {
        use crate::elements::*;
        use crate::{AureaResult, Window};
        use std::os::raw::c_void;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
        }

        const EM_SETSEL: u32 = 0x00B1;
        const WM_CHAR: u32 = 0x0102;

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn line_breaks_round_trip() -> AureaResult<()> {
            let _window = Window::new("lines", (400, 300))?;
            let view = TextView::new()?;
            view.set_content(
                "one
    two
    ",
            )?;
            assert_eq!(
                view.content()?,
                "one
    two
    "
            );
            let editor = TextEditor::new()?;
            editor.set_content(
                "a
    b",
            )?;
            assert_eq!(
                editor.content()?,
                "a
    b"
            );
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn long_text_is_kept_whole() -> AureaResult<()> {
            let _window = Window::new("long", (400, 300))?;
            let text = "0123456789".repeat(10_000);
            let view = TextView::new()?;
            view.set_content(&text)?;
            assert_eq!(view.content()?.len(), text.len());
            let editor = TextEditor::new()?;
            let text = "a".repeat(32_767);
            editor.set_content(&text)?;
            assert_eq!(editor.content()?.len(), text.len());
            unsafe {
                SendMessageW(editor.handle(), EM_SETSEL, usize::MAX >> 1, -1);
                SendMessageW(editor.handle(), WM_CHAR, usize::from(b'x'), 0);
            }
            assert_eq!(
                editor.content()?.len(),
                text.len() + 1,
                "typing stopped at the limit"
            );
            Ok(())
        }
    }
}
