//! Aurea's rendering framework: a display list, the CPU rasterizer, optional GPU backends and the text
//! pipeline. Apps normally reach it through `aurea::render`.

#![cfg_attr(not(feature = "std"), no_std)]
// Clippy flags const thread_locals on Android too.
#![cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local))]

extern crate alloc;
#[cfg(all(test, not(feature = "std")))]
extern crate std;

mod clock;
mod collections;
mod drawing;
mod effect;
mod frame;
mod geometry;
mod gpu;
mod image;
mod interaction;
mod memory;
mod picture;
mod renderer;
mod scene;
mod surface;
mod types;
mod viewport;

pub mod capabilities;
pub mod cpu;
pub mod recording;
pub mod text;
pub mod vector;

pub use aurea_raster::raster::blend::BlendSpace;
pub use capabilities::{Fallback, GpuFeatures};
pub use cpu::{CommandKind, CpuRasterizer, FrameCounters, KindTiming, RgbaPixels};
pub use effect::{BackdropFilter, BackdropPixels, Effect};
pub use gpu::batch::{
    BackdropDraw, BackdropStep, DrawRef, GradientInstance, ImageDraw, ImageSource, RectInstance,
    RenderBatches, ShapeInstance, TextDraw,
};
pub use gpu::{
    FramePlan, Gpu2dBackend, Gpu2dRenderer, GpuCacheLimits, GpuCacheStats, GpuFrameTimings,
    GradientPlanEntry, ImagePlanEntry, PixelFormat, TextPlanEntry,
};
pub use interaction::*;
pub use picture::Picture;
pub use renderer::*;
pub use scene::command::DrawCommand;
pub use scene::display_list::*;
pub use surface::*;
pub use types::*;
pub use viewport::*;

#[cfg(feature = "zengpu")]
pub use gpu::zengpu::{self, GpuChoice, ZenGpuContext, ZenGpuImage, ZenGpuRenderer};

#[cfg(feature = "wgpu")]
pub use gpu::wgpu::{self as wgpu_backend, WgpuRenderer};
