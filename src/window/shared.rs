//! What a window learns from its own events. The loop and the window's own calls both take events
//! through here, so it holds however the app runs.

use super::{WindowEvent, native};
#[cfg(windows)]
use crate::AureaError;
use crate::AureaResult;
use crate::ffi::ng_platform_window_set_icon_rgba;
use crate::input::pen::{self, Predictor};
#[cfg(windows)]
use crate::render::ImageSet;
use std::cell::{Cell, RefCell};
#[cfg(windows)]
use std::os::raw::c_int;
use std::os::raw::c_void;

pub(super) struct Shared {
    handle: *mut c_void,
    pub scale_factor: Cell<f32>,
    /// The stroke pen prediction reads, kept between takes.
    pen_predictor: RefCell<Predictor>,
    /// The set last given to `set_icon_set`, picked from again when the scale changes.
    #[cfg(windows)]
    pub icon_set: RefCell<Option<ImageSet>>,
}

impl Shared {
    pub fn new(handle: *mut c_void, scale_factor: f32) -> Self {
        Self {
            handle,
            scale_factor: Cell::new(scale_factor),
            pen_predictor: RefCell::default(),
            #[cfg(windows)]
            icon_set: RefCell::new(None),
        }
    }

    /// Follows `events`, just taken off the window's queue, and adds the predicted pen points.
    pub fn follow(&self, events: &mut Vec<WindowEvent>) {
        pen::predict(&mut self.pen_predictor.borrow_mut(), events);
        for event in events {
            if let WindowEvent::ScaleFactorChanged { scale_factor } = event {
                self.scale_factor.set(*scale_factor);
                #[cfg(windows)]
                if let Some(set) = self.icon_set.borrow().as_ref() {
                    let _ = self.apply_icon_set(set);
                }
            }
        }
    }

    pub fn set_icon(&self, rgba: &[u8], width: u32, height: u32) -> AureaResult<()> {
        let result =
            unsafe { ng_platform_window_set_icon_rgba(self.handle, rgba.as_ptr(), width, height) };
        native::plain_status(result)
    }

    #[cfg(windows)]
    pub fn apply_icon_set(&self, set: &ImageSet) -> AureaResult<()> {
        let largest = set
            .images()
            .last()
            .ok_or(AureaError::ElementOperationFailed)?;
        {
            #[link(name = "user32")]
            unsafe extern "system" {
                fn GetSystemMetricsForDpi(metric: i32, dpi: u32) -> i32;
            }
            const SM_CXICON: i32 = 11;
            const SM_CXSMICON: i32 = 49;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let dpi = (self.scale_factor.get() * 96.0).round() as u32;
            let size = |metric| {
                let pixels = unsafe { GetSystemMetricsForDpi(metric, dpi) };
                u32::try_from(pixels).unwrap_or(16)
            };
            let big = set.nearest(size(SM_CXICON)).unwrap_or(largest);
            self.set_icon(&big.data, big.width, big.height)?;
            let small = set.nearest(size(SM_CXSMICON)).unwrap_or(largest);
            unsafe extern "C" {
                fn ng_windows_window_set_small_icon_rgba(
                    window: *mut c_void,
                    rgba: *const u8,
                    width: u32,
                    height: u32,
                ) -> c_int;
            }
            let result = unsafe {
                ng_windows_window_set_small_icon_rgba(
                    self.handle,
                    small.data.as_ptr(),
                    small.width,
                    small.height,
                )
            };
            if result == 0 {
                Ok(())
            } else {
                Err(AureaError::ElementOperationFailed)
            }
        }
    }
}
