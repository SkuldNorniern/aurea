//! The core every text widget wraps: content, selection, edits, undo, features and change reports,
//! written once over the native text calls.

use super::change::{TextChange, diff};
use super::features::TextFeatures;
use super::offsets::{Unit, to_bytes, to_units};
use crate::elements::native::{CallbackWatch, NativeElement};
use crate::elements::widgets::read_text;
use crate::ffi::{
    NG_TEXT_FEATURE_SECRET, ng_platform_set_text_content, ng_platform_text_can_undo,
    ng_platform_text_get_selection, ng_platform_text_replace, ng_platform_text_set_feature,
    ng_platform_text_set_selection, ng_platform_text_undo, ng_platform_text_view_invalidate,
};
use crate::ffi::{c_text, status};
use crate::{AureaError, AureaResult};
use aurea_foundation::opaque_debug;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::os::raw::{c_int, c_void};
use std::rc::Rc;

type Listener = Rc<dyn Fn(&TextChange, &str)>;

/// Last seen text, edit count and listener. `last` stays `None` until a listener is set.
#[derive(Default)]
struct Changes {
    last: RefCell<Option<String>>,
    revision: Cell<u64>,
    listener: RefCell<Option<Listener>>,
}

impl Changes {
    fn user_edit(&self, handle: *mut c_void) {
        self.revision.set(self.revision.get() + 1);
        let Some(last) = self.last.borrow_mut().take() else {
            return;
        };
        let Ok(now) = read_text(handle) else {
            *self.last.borrow_mut() = Some(last);
            return;
        };
        let change = diff(&last, &now).map(|(range, inserted)| TextChange {
            range,
            inserted,
            revision: self.revision.get(),
        });
        *self.last.borrow_mut() = Some(now.clone());
        if let Some(change) = change {
            let listener = self.listener.borrow().clone();
            if let Some(listener) = listener {
                listener(&change, &now);
            }
        }
    }

    /// Counts an edit the app made. Refreshes `last` without telling listeners.
    fn own_edit(&self, handle: *mut c_void) {
        self.revision.set(self.revision.get() + 1);
        let mut last = self.last.borrow_mut();
        if last.is_some() {
            *last = read_text(handle).ok();
        }
    }
}

#[allow(unnameable_types, reason = "reached only through the sealed trait")]
pub struct TextBase {
    native: NativeElement,
    multiline: bool,
    unit: Unit,
    features: Cell<TextFeatures>,
    changes: Rc<Changes>,
    _watch: Option<CallbackWatch>,
}

impl TextBase {
    pub(crate) fn new(
        handle: *mut c_void,
        multiline: bool,
        features: TextFeatures,
    ) -> AureaResult<Self> {
        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }
        let native = NativeElement::new(handle)
            .redraws(|h, _| unsafe { ng_platform_text_view_invalidate(h) });
        let changes = Rc::new(Changes::default());
        let heard = Rc::clone(&changes);
        let watch = native.watch_change(move || heard.user_edit(handle)).ok();
        let base = Self {
            native,
            multiline,
            unit: Unit::of_platform(),
            features: Cell::new(features),
            changes,
            _watch: watch,
        };
        for (feature, on) in features.switches(multiline) {
            base.switch(feature, on)?;
        }
        Ok(base)
    }

    pub(crate) fn native(&self) -> &NativeElement {
        &self.native
    }

    fn handle(&self) -> *mut c_void {
        self.native.handle()
    }

    pub(crate) fn text(&self) -> AureaResult<String> {
        read_text(self.handle())
    }

    pub(crate) fn set_text(&self, text: &str) -> AureaResult<()> {
        let text = c_text(text)?;
        status("set_text", unsafe {
            ng_platform_set_text_content(self.handle(), text.as_ptr())
        })?;
        self.changes.own_edit(self.handle());
        Ok(())
    }

    pub(crate) fn revision(&self) -> u64 {
        self.changes.revision.get()
    }

    fn to_native(&self, text: &str, range: &Range<usize>) -> AureaResult<(c_int, c_int)> {
        let unit = |byte| {
            to_units(text, byte, self.unit)
                .and_then(|u| c_int::try_from(u).ok())
                .ok_or(AureaError::InvalidTextRange)
        };
        if range.start > range.end {
            return Err(AureaError::InvalidTextRange);
        }
        Ok((unit(range.start)?, unit(range.end)?))
    }

    pub(crate) fn selection(&self) -> AureaResult<Range<usize>> {
        let (mut start, mut end): (c_int, c_int) = (0, 0);
        status("selection", unsafe {
            ng_platform_text_get_selection(self.handle(), &raw mut start, &raw mut end)
        })?;
        let text = self.text()?;
        let byte = |u: c_int| to_bytes(&text, usize::try_from(u).unwrap_or(0), self.unit);
        Ok(byte(start)..byte(end))
    }

    pub(crate) fn set_selection(&self, range: Range<usize>) -> AureaResult<()> {
        let (start, end) = self.to_native(&self.text()?, &range)?;
        status("set_selection", unsafe {
            ng_platform_text_set_selection(self.handle(), start, end)
        })
    }

    pub(crate) fn replace(&self, range: Range<usize>, with: &str) -> AureaResult<()> {
        let (start, end) = self.to_native(&self.text()?, &range)?;
        let with = c_text(with)?;
        status("replace", unsafe {
            ng_platform_text_replace(self.handle(), start, end, with.as_ptr())
        })?;
        self.changes.own_edit(self.handle());
        Ok(())
    }

    pub(crate) fn undo(&self, redo: bool) -> AureaResult<()> {
        status(if redo { "redo" } else { "undo" }, unsafe {
            ng_platform_text_undo(self.handle(), c_int::from(redo))
        })?;
        self.changes.own_edit(self.handle());
        Ok(())
    }

    pub(crate) fn can_undo(&self, redo: bool) -> bool {
        unsafe { ng_platform_text_can_undo(self.handle(), c_int::from(redo)) != 0 }
    }

    pub(crate) fn features(&self) -> TextFeatures {
        self.features.get()
    }

    pub(crate) fn set_features(&self, features: TextFeatures) -> AureaResult<()> {
        for (feature, on) in features.changed_from(self.features.get(), self.multiline) {
            self.switch(feature, on)?;
        }
        self.features.set(features);
        Ok(())
    }

    pub(crate) fn set_secret(&self, on: bool) -> AureaResult<()> {
        self.switch(NG_TEXT_FEATURE_SECRET, on)
    }

    fn switch(&self, feature: c_int, on: bool) -> AureaResult<()> {
        status("set_features", unsafe {
            ng_platform_text_set_feature(self.handle(), feature, c_int::from(on))
        })
    }

    pub(crate) fn on_change(
        &self,
        listener: impl Fn(&TextChange, &str) + 'static,
    ) -> AureaResult<()> {
        // No change watch means the platform cannot report the user's edits.
        if self._watch.is_none() {
            return Err(AureaError::unsupported("on_change"));
        }
        {
            let mut last = self.changes.last.borrow_mut();
            if last.is_none() {
                *last = Some(self.text()?);
            }
        }
        let old = self
            .changes
            .listener
            .borrow_mut()
            .replace(Rc::new(listener));
        drop(old); // after the borrow ends: what it held may reach this control again
        Ok(())
    }
}

opaque_debug! {
    [] TextBase, "TextBase" { native, multiline, features }
}
