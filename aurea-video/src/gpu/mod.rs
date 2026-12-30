//! H.264, VP9 and AV1 decoded on the GPU with ZenGPU, into textures that are drawn as they are.

mod decoder;
mod picture;

use alloc::sync::Arc;
use std::sync::{Mutex, MutexGuard, PoisonError};

pub(crate) use decoder::Decoder;
pub use picture::Picture;
use zengpu::hal::{Format, GpuDevice, GpuError};
use zengpu::native::NativeDevice;

use crate::Error;

/// A GPU that video is decoded on. `ZenGpuContext` of `aurea-render` is one, and draws the pictures
/// where they are.
pub trait Context: Send + Sync {
    /// The device, which had to be asked for `VIDEO_DECODE`.
    fn device(&self) -> &NativeDevice;

    /// Whether the device is gone, after a driver reset or a GPU removal.
    fn is_lost(&self) -> bool {
        self.device().is_lost()
    }

    /// The context to go on with once this one is lost.
    fn replacement(&self) -> Result<Arc<dyn Context>, Error>;
}

/// Whether textures of `format` are drawn smooth.
pub fn is_smooth(device: &NativeDevice, format: Format) -> bool {
    let caps = device.format_caps(format);
    caps.sampled && caps.filterable
}

/// Locks a mutex, taking the data even after a panic elsewhere poisoned it.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn failed(error: GpuError) -> Error {
    match error {
        GpuError::DeviceLost => Error::DeviceLost,
        GpuError::Unsupported(_) | GpuError::UnsupportedFeatures(_) => {
            log::warn!("this GPU cannot decode the video: {error}");
            Error::Unsupported
        }
        // common in damaged files
        GpuError::Video(what) => {
            log::debug!("video: {what}");
            Error::Damaged
        }
        error => {
            log::error!("video on the GPU: {error}");
            Error::Damaged
        }
    }
}
