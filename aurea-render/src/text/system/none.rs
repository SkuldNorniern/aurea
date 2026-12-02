//! Without installed fonts: no lookup finds one. Used without `system-fonts`, with or without
//! `std`.

use super::{Located, PathBuf};
use crate::text::platform::FontRef;
use alloc::string::String;
use alloc::vec::Vec;

/// The installed fonts: none.
#[derive(Default)]
pub(crate) struct Installed;

impl Installed {
    pub(crate) fn new() -> Self {
        Self
    }

    pub(crate) fn find(&self, _font: FontRef) -> Option<Located> {
        None
    }

    pub(crate) fn families(&self) -> Vec<String> {
        Vec::new()
    }

    pub(crate) fn fallbacks(&self) -> &[PathBuf] {
        &[]
    }
}
