//! Aurea's own GPU 2D backend, on ZenGPU. Metal on macOS, Vulkan elsewhere. Feature `zengpu`.

mod backend;
mod buffer;
mod clips;
mod pipelines;
mod shaders;
mod surface;

pub use backend::{
    GpuChoice, PreparedPipelines, ZenGpuBackend, ZenGpuContext, ZenGpuImage, ZenGpuRenderer,
};
