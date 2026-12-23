//! Videos without the `sound` feature.

use std::convert::Infallible;
use std::time::Duration;

use super::Origin;

pub(super) type Given = Infallible;

pub(super) struct Track(Infallible);

impl Track {
    pub(super) fn open(_: Option<Given>, _: &Origin) -> Option<Self> {
        None
    }

    pub(super) fn position(&self) -> Option<Duration> {
        match self.0 {}
    }

    pub(super) fn run(&self) {}

    pub(super) fn hold(&self) {}

    pub(super) fn hold_after(&self, _: Duration) {}

    pub(super) fn seek(&self, _: Duration) {}

    pub(super) fn set_volume(&self, _: f32) {}
}
