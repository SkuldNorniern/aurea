//! GPU 2D rendering. The shared renderer and frame plan, with a backend trait and two backends:
//! wgpu (feature `wgpu`) and ZenGPU (feature `zengpu`).

mod atlas;
mod backend;
pub(crate) mod batch;
mod frame_plan;
#[cfg(test)]
#[cfg(feature = "zengpu")]
mod parity;
mod renderer;
mod resolve;
mod texture_cache;

#[cfg(feature = "wgpu")]
pub mod wgpu;
#[cfg(feature = "zengpu")]
pub mod zengpu;

pub use backend::{Gpu2dBackend, PixelFormat};
pub use frame_plan::{FramePlan, GradientPlanEntry, ImagePlanEntry, TextPlanEntry};
pub use renderer::{Gpu2dRenderer, GpuFrameTimings};
pub use texture_cache::{GpuCacheLimits, GpuCacheStats};
