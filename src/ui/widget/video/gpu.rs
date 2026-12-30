//! The GPU that video is decoded on.

use std::sync::Arc;

use aurea_video::Decoder;
use aurea_video::gpu::Context;

use crate::render::{DefaultGpu, ZenGpuContext};

/// The device to decode on, if any.
#[derive(Clone)]
pub(super) struct Gpu(Option<Device>);

#[derive(Clone)]
enum Device {
    Default(DefaultGpu),
    Given(Arc<dyn Context>),
}

impl Gpu {
    /// The one the canvases of this thread draw with.
    pub(super) fn of_this_thread() -> Self {
        Self(DefaultGpu::of_this_thread().map(Device::Default))
    }

    pub(super) fn given(context: Arc<ZenGpuContext>) -> Self {
        Self(Some(Device::Given(context)))
    }

    /// The one `decoder` has, or this one.
    pub(super) fn or_of(self, decoder: &Decoder) -> Self {
        let context = decoder.context().cloned();
        context.map_or(self, |context| Self(Some(Device::Given(context))))
    }

    /// Hands it to a new decoder, once it is open.
    pub(super) fn give(self, decoder: Decoder) -> Decoder {
        let context: Option<Arc<dyn Context>> = match self.0 {
            Some(Device::Default(gpu)) => gpu.wait().map(|context| context as _),
            Some(Device::Given(context)) => Some(context),
            None => None,
        };
        match context {
            Some(context) => decoder.on_gpu(context),
            None => decoder,
        }
    }
}
