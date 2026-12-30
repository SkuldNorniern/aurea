//! A drag over another of the app's windows. The window it began in keeps the pointer, so it tells
//! the one under the pointer where the drag is, and hears back whether it was taken.

use std::any::Any;
use std::cell::RefCell;
use std::os::raw::c_void;
use std::ptr;
use std::rc::{Rc, Weak};

use super::DragEnd;
use crate::registry::window::push_window_event;
use crate::render::Point;
use crate::window::WindowEvent;

pub(super) type Handle = *mut c_void;

pub(super) enum Note {
    /// The drag is over this window, there.
    Over {
        payload: Weak<dyn Any>,
        label: String,
        at: Point,
        home: Handle,
    },
    Left,
    /// Let go there, with the payload to hand out.
    LetGo(Point, Rc<dyn Any>),
    /// From the window under the pointer: whether it takes the drop.
    Answer(bool),
    Ended(DragEnd),
}

type Notes = RefCell<Vec<Note>>;

thread_local! {
    static INBOXES: RefCell<Vec<(Handle, Weak<Notes>)>> = const { RefCell::new(Vec::new()) };
}

/// A UI's place among the app's windows, from its first `sync_window`.
#[derive(Default)]
pub(super) struct Link {
    pub(super) window: Option<Handle>,
    inbox: Rc<Notes>,
}

impl Link {
    pub(super) fn join(&mut self, window: Handle) {
        if self.window == Some(window) {
            return;
        }
        self.window = Some(window);
        INBOXES.with_borrow_mut(|all| {
            all.retain(|(_, inbox)| {
                inbox.strong_count() > 0 && !ptr::eq(inbox.as_ptr(), Rc::as_ptr(&self.inbox))
            });
            all.push((window, Rc::downgrade(&self.inbox)));
        });
    }

    pub(super) fn take(&self) -> Vec<Note> {
        self.inbox.take()
    }
}

fn inbox(window: Handle) -> Option<Rc<Notes>> {
    INBOXES.with_borrow(|all| {
        all.iter()
            .filter(|(at, _)| *at == window)
            .find_map(|(_, inbox)| inbox.upgrade())
    })
}

pub(super) fn is_open(window: Handle) -> bool {
    inbox(window).is_some()
}

/// Leaves `note` for the window's next frame and has it draw one.
pub(super) fn send(window: Handle, note: Note) {
    if let Some(inbox) = inbox(window) {
        inbox.borrow_mut().push(note);
        push_window_event(window, WindowEvent::DragPassing);
    }
}
