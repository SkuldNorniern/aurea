//! Who owns a native element, and who frees it.

use crate::ffi::{
    ng_platform_creation_parent, ng_platform_destroy_element, ng_platform_element_release,
    ng_platform_element_released_to_parent, ng_platform_element_retain,
    ng_platform_element_watch_destroy,
};
use crate::registry::custom::{
    next_custom_id, register_custom_callback, unregister_custom_callback,
};
use crate::render::Rect;
use crate::window::require_ui;
use crate::{AureaError, AureaResult};
use std::cell::{Cell, OnceCell};
use std::fmt::{Debug, Formatter, Result as FmtResult};
use std::os::raw::{c_int, c_void};
use std::ptr::null_mut;
use std::rc::{Rc, Weak};

pub(super) fn watch_destroy(
    handle: *mut c_void,
    callback: impl Fn() + 'static,
) -> AureaResult<CallbackWatch> {
    watch(handle, callback, ng_platform_element_watch_destroy)
}

pub(super) fn watch(
    handle: *mut c_void,
    callback: impl Fn() + 'static,
    register: unsafe extern "C" fn(*mut c_void, u32) -> c_int,
) -> AureaResult<CallbackWatch> {
    let id = next_custom_id();
    if unsafe { register(handle, id) } != 0 {
        return Err(AureaError::ElementOperationFailed);
    }
    register_custom_callback(id, callback);
    Ok(CallbackWatch(id))
}

#[derive(Debug)]
pub(crate) struct CallbackWatch(u32);

impl Drop for CallbackWatch {
    fn drop(&mut self) {
        unregister_custom_callback(self.0);
    }
}

/// How a control is redrawn, whole or in part.
type Redraw = Box<dyn Fn(*mut c_void, Option<Rect>)>;

#[derive(Clone, Copy, PartialEq)]
enum Life {
    Live,
    /// The platform tore it down; the handle is still held.
    Destroyed,
    /// The view and its handle are gone.
    Gone,
}

struct Control {
    handle: *mut c_void,
    owned: Cell<bool>,
    /// Whether a parent taking it also leaves a reference here. Not for canvases, which learn of
    /// their end from the view being freed.
    holds: bool,
    held: Cell<bool>,
    life: Cell<Life>,
    redraw: OnceCell<Redraw>,
}

impl Drop for Control {
    fn drop(&mut self) {
        if self.owned.get() {
            unsafe { ng_platform_destroy_element(self.handle) };
        }
        if self.held.get() {
            unsafe { ng_platform_element_release(self.handle) };
        }
    }
}

/// A native control, freed on drop unless a parent took it over. It is what makes a type an
/// [`Element`](crate::elements::Element): only the library, or [`Self::from_raw`], makes one.
///
/// Once a parent has it, a reference stays here until this is dropped, so the handle stays valid
/// after the parent or its window is gone.
pub struct NativeElement(Rc<Control>);

impl Debug for NativeElement {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("NativeElement")
            .field("handle", &self.0.handle)
            .field("owned", &self.0.owned.get())
            .finish()
    }
}

/// Another view of one control, which does not keep it.
pub(super) struct WeakElement(Weak<Control>);

impl WeakElement {
    /// Notes that the platform tore the control down.
    pub(super) fn destroyed(&self) {
        if let Some(control) = self.0.upgrade() {
            control.life.set(Life::Destroyed);
        }
    }
}

impl NativeElement {
    /// What a custom native control is created under before a container adopts it: a hidden `HWND`
    /// on Windows, null elsewhere. Null off the UI thread too. Ask for it before making the
    /// control: on Linux it starts GTK.
    pub fn creation_parent() -> *mut c_void {
        if require_ui().is_err() {
            return null_mut();
        }
        unsafe { ng_platform_creation_parent() }
    }

    /// Takes ownership of a native control the caller has just created.
    ///
    /// # Safety
    ///
    /// `handle` is a live control of this platform (`HWND`, `GtkWidget*`, `NSView*` or
    /// `UIView*`), made on the UI thread, with no other owner.
    pub unsafe fn from_raw(handle: *mut c_void) -> Self {
        Self::new(handle)
    }

    pub(crate) fn new(handle: *mut c_void) -> Self {
        Self::with_hold(handle, true)
    }

    /// A canvas's view.
    pub(crate) fn canvas(handle: *mut c_void) -> Self {
        Self::with_hold(handle, false)
    }

    fn with_hold(handle: *mut c_void, holds: bool) -> Self {
        Self(Rc::new(Control {
            handle,
            owned: Cell::new(true),
            holds,
            held: Cell::new(false),
            life: Cell::new(Life::Live),
            redraw: OnceCell::new(),
        }))
    }

    /// Sets how [`Self::redraw`] redraws it; a control given none is left to the platform.
    pub(crate) fn redraws(self, redraw: impl Fn(*mut c_void, Option<Rect>) + 'static) -> Self {
        let _ = self.0.redraw.set(Box::new(redraw));
        self
    }

    pub(crate) fn redraw(&self, rect: Option<Rect>) {
        if let (Some(redraw), Ok(handle)) = (self.0.redraw.get(), self.live()) {
            redraw(handle, rect);
        }
    }

    /// The same control, for a wrapper to hand out.
    pub(crate) fn share(&self) -> Self {
        Self(Rc::clone(&self.0))
    }

    pub(super) fn downgrade(&self) -> WeakElement {
        WeakElement(Rc::downgrade(&self.0))
    }

    /// The handle, or [`AureaError::ElementDestroyed`] once the platform tore the control down.
    pub(crate) fn live(&self) -> AureaResult<*mut c_void> {
        if self.0.life.get() == Life::Live && !self.0.handle.is_null() {
            Ok(self.0.handle)
        } else {
            Err(AureaError::ElementDestroyed)
        }
    }

    /// The platform freed the view: nothing is left to destroy.
    pub(crate) fn gone(&self) {
        self.0.life.set(Life::Gone);
        self.0.owned.set(false);
    }

    /// The raw handle, for FFI calls. Null once a canvas's view is gone.
    pub fn handle(&self) -> *mut c_void {
        if self.0.life.get() == Life::Gone {
            null_mut()
        } else {
            self.0.handle
        }
    }

    /// Whether this value still frees the element.
    pub fn owns(&self) -> bool {
        self.0.owned.get()
    }

    /// Hands the element to its new native parent, which will free it.
    pub fn released_to_parent(&self) {
        let control = &self.0;
        if control.life.get() == Life::Gone {
            return;
        }
        // before the parent takes over the only other reference
        if control.holds && !control.held.replace(true) {
            unsafe { ng_platform_element_retain(control.handle) };
        }
        if control.owned.replace(false) {
            unsafe { ng_platform_element_released_to_parent(control.handle) };
        }
    }

    /// Gives up the handle without freeing it, for a caller that has arranged its destruction some
    /// other way.
    pub fn leak(&self) -> *mut c_void {
        self.0.owned.set(false);
        self.handle()
    }
}
