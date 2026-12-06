//! wgpu 2D backend, for an app already built on wgpu. Feature `wgpu`.
#![allow(clippy::absolute_paths)]

mod backend;
mod buffer;
mod shaders;

pub use backend::{WgpuBackend, WgpuRenderer};
