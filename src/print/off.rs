//! The native print calls without `print`, and on phones, which have none. Each reports
//! unsupported, with the same names and signatures as `on`.
#![allow(dead_code)]

use super::Settings;
use super::fit::Rect;
use crate::render::Image;
use crate::{AureaError, AureaResult};
use std::ffi::c_void;
use std::path::Path;

pub(super) fn dialog(_: *mut c_void, _: u32) -> AureaResult<Option<Settings>> {
    Err(AureaError::unsupported("print::dialog"))
}

pub(super) fn for_printer(_: &str) -> AureaResult<Settings> {
    Err(AureaError::unsupported("print::printer"))
}

pub(super) fn submit_pdf(_: &Path) -> AureaResult<()> {
    Err(AureaError::unsupported("print::pdf"))
}

/// A job that can never start.
pub(super) struct Native;

impl Native {
    pub(super) fn start(_: &Settings, _: &str) -> AureaResult<(Self, Rect)> {
        Err(AureaError::unsupported("print::job"))
    }

    pub(super) fn page(&mut self, _: &Image, _: Rect) -> AureaResult<()> {
        Err(AureaError::unsupported("print::job"))
    }

    pub(super) fn end(self, _: bool) -> AureaResult<()> {
        Err(AureaError::unsupported("print::job"))
    }
}
