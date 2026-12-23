//! MP4 without a GPU backend that decodes it.

use super::VideoSource;
use super::file::Input;
use crate::{AureaError, AureaResult};

pub(super) struct Gpu;

impl Gpu {
    pub(super) fn of_this_thread() -> Self {
        Self
    }
}

pub(super) fn open(_: Input, _: Gpu) -> AureaResult<Box<dyn VideoSource>> {
    Err(AureaError::unsupported("video_codec"))
}
