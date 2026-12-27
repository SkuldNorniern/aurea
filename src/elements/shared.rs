//! An element that stays reachable after a container adopts it.

use super::native::{CallbackWatch, NativeElement, watch_destroy};
use super::traits::Element;
use crate::{AureaError, AureaResult};
use aurea_foundation::opaque_debug;
use std::cell::{Cell, Ref, RefCell, RefMut};
use std::rc::Rc;

/// Clones share one element. One clone can go into a container while another changes it.
///
/// ```no_run
/// # use aurea::elements::{Axis, Container, Label, Shared, Stack};
/// # fn main() -> aurea::AureaResult<()> {
/// let status = Shared::new(Label::new("Ready")?);
/// let root = Stack::new(Axis::Column)?.child(status.clone())?;
/// status.try_borrow_mut()?.set_text("Connected")?;
/// # Ok(())
/// # }
/// ```
pub struct Shared<T: Element>(Rc<Inner<T>>);

struct Inner<T> {
    element: RefCell<T>,
    /// The element's own control, reachable without borrowing it. Dropped after `element` and
    /// before `_destroy`, so the listeners hear a drop too.
    native: NativeElement,
    life: Rc<Life>,
    _destroy: Option<CallbackWatch>,
}

#[derive(Default)]
struct Life {
    destroyed: Cell<bool>,
    listeners: RefCell<Vec<Box<dyn FnOnce()>>>,
}

impl Life {
    fn end(&self) {
        self.destroyed.set(true);
        let listeners = self.listeners.take();
        for listener in listeners {
            listener();
        }
    }
}

impl<T: Element> Shared<T> {
    /// Wraps `element` so that clones share it.
    pub fn new(element: T) -> Self {
        let native = element.native().share();
        let life = Rc::new(Life::default());
        // a canvas may be gone already
        life.destroyed.set(native.live().is_err());
        let heard = Rc::clone(&life);
        let control = native.downgrade();
        let destroy = watch_destroy(native.handle(), move || {
            control.destroyed();
            heard.end();
        })
        .ok();
        Self(Rc::new(Inner {
            element: RefCell::new(element),
            native,
            life,
            _destroy: destroy,
        }))
    }

    /// Shared borrow of the element. Panics if it is mutably borrowed.
    pub fn borrow(&self) -> Ref<'_, T> {
        self.0.element.borrow()
    }

    /// Mutable borrow of the element; panics if it is already borrowed.
    pub fn borrow_mut(&self) -> RefMut<'_, T> {
        self.0.element.borrow_mut()
    }

    /// The element, unless the platform destroyed it or it is borrowed.
    pub fn try_borrow_mut(&self) -> AureaResult<RefMut<'_, T>> {
        if !self.is_alive() {
            return Err(AureaError::ElementDestroyed);
        }
        self.0
            .element
            .try_borrow_mut()
            .map_err(|_| AureaError::ElementOperationFailed)
    }

    /// False once the platform tore the element down, with its window or its parent.
    pub fn is_alive(&self) -> bool {
        !self.0.life.destroyed.get()
    }

    /// Runs `listener` once when the platform tears the element down; at once if it already has.
    pub fn on_destroyed(&self, listener: impl FnOnce() + 'static) {
        if self.is_alive() {
            self.0.life.listeners.borrow_mut().push(Box::new(listener));
        } else {
            listener();
        }
    }
}

impl<T: Element> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(Rc::clone(&self.0))
    }
}

impl<T: Element> Element for Shared<T> {
    fn native(&self) -> &NativeElement {
        &self.0.native
    }

    fn request_layout(&self) {
        self.0.element.borrow().request_layout();
    }
}

opaque_debug! {
    [T: Element] Shared<T>, "Shared" {}
}
