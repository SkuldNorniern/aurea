//! Touch mode without the `touch` feature: the scale and insets apply, the mouse stays a mouse.

use std::time::Instant;

use crate::WindowEvent;

#[derive(Debug, Default)]
pub(super) struct Input;

impl Input {
    pub(super) fn new() -> Self {
        Self
    }

    pub(super) fn waiting(&self) -> bool {
        false
    }

    pub(super) fn tick(&mut self, _: Instant) -> Vec<WindowEvent> {
        Vec::new()
    }

    pub(super) fn mouse(&mut self, _: &WindowEvent, _: Instant) -> Option<Vec<WindowEvent>> {
        None
    }
}
