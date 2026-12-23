//! GPU 2D rendering. The shared renderer and frame plan, with a backend trait and two backends:
//! wgpu (feature `wgpu`) and ZenGPU (feature `zengpu`).

// the backend interface and its plan types are pub for the renderer aliases, but nameable by
// nobody outside
#![allow(unnameable_types)]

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
mod yuv_cache;

#[cfg(feature = "wgpu")]
pub mod wgpu;
#[cfg(feature = "zengpu")]
pub mod zengpu;

#[cfg(any(feature = "wgpu", feature = "zengpu"))]
pub use backend::{Gpu2dBackend, PixelFormat};
#[cfg(any(feature = "wgpu", feature = "zengpu"))]
pub use frame_plan::FramePlan;
#[cfg(any(feature = "wgpu", feature = "zengpu"))]
pub use renderer::Gpu2dRenderer;
pub use renderer::GpuFrameTimings;
pub use texture_cache::{GpuCacheLimits, GpuCacheStats};
