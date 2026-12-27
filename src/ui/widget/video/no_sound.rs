//! Videos without the `sound` feature.

use std::convert::Infallible;
use std::time::Duration;

use super::Origin;
use super::file::Place;
use crate::media::MediaSource;

pub(super) type Given = Infallible;

pub(super) struct Track(Infallible);

impl Track {
    pub(super) fn open(_: Option<Given>, _: &Origin) -> Option<Self> {
        None
    }

    pub(super) fn of_file(_: &Place, _: usize) -> Option<Self> {
        None
    }

    pub(super) fn of(_: &MediaSource) -> Option<Self> {
        None
    }

    pub(super) fn is_waiting(&self) -> bool {
        match self.0 {}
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
