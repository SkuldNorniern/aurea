//! A system without sound.

use std::convert::Infallible;
use std::time::Duration;

use super::Lost;
use crate::play::Frame;

pub(super) struct Speaker(Infallible);

impl Speaker {
    pub(super) fn open() -> Result<Self, Lost> {
        Err(Lost)
    }

    pub(super) fn write(&mut self, _: &[Frame]) -> Result<Duration, Lost> {
        match self.0 {}
    }
}
