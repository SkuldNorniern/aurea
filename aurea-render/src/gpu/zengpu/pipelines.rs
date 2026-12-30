//! Instance data layouts and pipeline descriptors for the unified-API painter.

use std::mem::size_of;

use crate::gpu::batch::DrawRef;
use zengpu::hal::{
    BlendMode, BlendState, ColorTargetState, ComputePipelineDesc, DepthState, Format, GpuDevice,
    GraphicsDevice, GraphicsPipelineDesc, PipelineHandle, PrimitiveTopology, RasterState, Result,
    StepMode, VertexAttribute, VertexFormat, VertexLayout,
};
use zengpu::native::{NativeDevice, shader};
use zengpu::shader::ZslShader;

use super::shaders::*;

/// One filled rectangle.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct RectInstance {
    pub rect: [f32; 4],
    pub color: [f32; 4],
}

/// One rounded box, filled or stroked.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ShapeInstance {
    pub rect: [f32; 4],
    pub color: [f32; 4],
    pub shape: [f32; 4],
}

/// One gradient-filled rectangle, or the part of it a mask covers.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GradientInstance {
    pub rect: [f32; 4],
    pub across: [f32; 4],
    pub down: [f32; 4],
    pub args: [f32; 4],
    /// The mask's rect in its texture, min x, min y, max x, max y, in 0 to 1.
    pub uv: [f32; 4],
    pub slot: u32,
    /// The mask's slot, the colour table's again without one.
    pub cover: u32,
    pub _pad: [u32; 2],
}

/// One textured image quad.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ImageInstance {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub tint: [f32; 4],
    /// Source size in texels, then 1 for nearest filtering.
    pub sampling: [f32; 4],
    /// Skew in x and y, then 1 when the texels are already linear and need no decoding.
    pub affine: [f32; 4],
    pub slot: u32,
    /// The layer of an array texture, when `kind` is `TILE_BIT`.
    pub layer: f32,
    /// The bit of the slot's kind: 0 for a texture of its own, `TILE_BIT` when `slot` is of the
    /// array table, `YUV_BIT` for a YUV picture.
    pub kind: u32,
    pub _pad: u32,
}

/// One text-run coverage quad.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TextInstance {
    pub rect: [f32; 4],
    pub color: [f32; 4],
    /// The mask's rect in its texture, min x, min y, max x, max y, in 0 to 1.
    pub uv: [f32; 4],
    pub slot: u32,
    /// 1 when the mask is one channel, a path's coverage, rather than text's RGBA.
    pub mono: f32,
    pub _pad: [u32; 2],
}

const _: () = assert!(size_of::<RectInstance>() == 32);
const _: () = assert!(size_of::<ShapeInstance>() == 48);
const _: () = assert!(size_of::<GradientInstance>() == 96);
const _: () = assert!(size_of::<ImageInstance>() == 96);
const _: () = assert!(size_of::<TextInstance>() == 64);

const fn float4(location: u32, offset: u32) -> VertexAttribute {
    VertexAttribute {
        location,
        offset,
        format: VertexFormat::Float32x4,
    }
}

const RECT_ATTRS: [VertexAttribute; 2] = [float4(0, 0), float4(1, 16)];
const SHAPE_ATTRS: [VertexAttribute; 3] = [float4(0, 0), float4(1, 16), float4(2, 32)];
const GRADIENT_ATTRS: [VertexAttribute; 5] = [
    float4(0, 0),
    float4(1, 16),
    float4(2, 32),
    float4(3, 48),
    float4(4, 64),
];
const IMAGE_ATTRS: [VertexAttribute; 5] = [
    float4(0, 0),
    float4(1, 16),
    float4(2, 32),
    float4(3, 48),
    float4(4, 64),
];
const IMAGE_ARRAY_ATTRS: [VertexAttribute; 6] = [
    float4(0, 0),
    float4(1, 16),
    float4(2, 32),
    float4(3, 48),
    float4(4, 64),
    VertexAttribute {
        location: 5,
        offset: 84,
        format: VertexFormat::Float32,
    },
];
const TEXT_ATTRS: [VertexAttribute; 4] = [
    float4(0, 0),
    float4(1, 16),
    float4(2, 32),
    VertexAttribute {
        location: 3,
        offset: 52,
        format: VertexFormat::Float32,
    },
];

const RECT_LAYOUT: VertexLayout = VertexLayout {
    stride: 32,
    attributes: &RECT_ATTRS,
    step_mode: StepMode::Instance,
};
const SHAPE_LAYOUT: VertexLayout = VertexLayout {
    stride: 48,
    attributes: &SHAPE_ATTRS,
    step_mode: StepMode::Instance,
};
const GRADIENT_LAYOUT: VertexLayout = VertexLayout {
    stride: 96,
    attributes: &GRADIENT_ATTRS,
    step_mode: StepMode::Instance,
};
const IMAGE_LAYOUT: VertexLayout = VertexLayout {
    stride: 96,
    attributes: &IMAGE_ATTRS,
    step_mode: StepMode::Instance,
};
const IMAGE_ARRAY_LAYOUT: VertexLayout = VertexLayout {
    stride: 96,
    attributes: &IMAGE_ARRAY_ATTRS,
    step_mode: StepMode::Instance,
};
const TEXT_LAYOUT: VertexLayout = VertexLayout {
    stride: 64,
    attributes: &TEXT_ATTRS,
    step_mode: StepMode::Instance,
};

type PipelineSpec<'s> = (
    &'s ZslShader,
    &'s ZslShader,
    &'s [VertexLayout<'s>],
    BlendMode,
);

/// The pipelines the painter draws with. Each is created the first frame that needs it.
#[derive(Clone, Copy, Default)]
pub struct Pipelines {
    pub clip_mask: Option<PipelineHandle>,
    pub rect: Option<PipelineHandle>,
    pub shape: Option<PipelineHandle>,
    pub gradient: Option<PipelineHandle>,
    pub image: Option<PipelineHandle>,
    /// Draws images from the layers of array textures.
    pub image_array: Option<PipelineHandle>,
    /// Draws YUV pictures.
    pub image_yuv: Option<PipelineHandle>,
    pub text: Option<PipelineHandle>,
    /// Backdrop blur passes, and the copy of a scene onto a window it was drawn off.
    pub box_blur: Option<PipelineHandle>,
    /// Draws a backdrop's result over its shape.
    pub backdrop: Option<PipelineHandle>,
    /// Blends an item drawn alone onto what is under it, for blend modes other than normal.
    pub composite: Option<PipelineHandle>,
}

/// The compute kernel that builds an image's mips on the GPU. The caller owns the handle.
pub fn create_mip_down(device: &NativeDevice) -> Result<PipelineHandle> {
    let (shader, entry) = MIP_DOWN.create(device)?;
    let pipeline = device.create_compute_pipeline(ComputePipelineDesc {
        shader,
        entry,
        block: [8, 8, 1],
    });
    device.destroy_shader(shader);
    pipeline
}

impl Pipelines {
    pub fn ensure_clip_mask(&mut self, device: &NativeDevice) -> Result<PipelineHandle> {
        if let Some(pipeline) = self.clip_mask {
            return Ok(pipeline);
        }
        let (shader, entry) = CLIP_MASK.create(device)?;
        let result = device.create_compute_pipeline(ComputePipelineDesc {
            shader,
            entry,
            block: [8, 8, 1],
        });
        device.destroy_shader(shader);
        let pipeline = result?;
        self.clip_mask = Some(pipeline);
        Ok(pipeline)
    }
    /// Creates the pipeline that draws array layers if it is not there yet.
    pub fn ensure_image_array(
        &mut self,
        device: &NativeDevice,
        color_format: Format,
    ) -> Result<()> {
        if self.image_array.is_none() {
            self.image_array = Some(create_pipeline(
                device,
                &IMAGE_ARRAY_VERT,
                &IMAGE_ARRAY_FRAG,
                &[IMAGE_ARRAY_LAYOUT],
                BlendMode::AlphaBlend,
                color_format,
            )?);
        }
        Ok(())
    }

    /// Creates the pipeline that draws YUV pictures if it is not there yet.
    pub fn ensure_image_yuv(&mut self, device: &NativeDevice, color_format: Format) -> Result<()> {
        if self.image_yuv.is_none() {
            self.image_yuv = Some(create_pipeline(
                device,
                &IMAGE_VERT,
                &IMAGE_YUV_FRAG,
                &[IMAGE_LAYOUT],
                BlendMode::AlphaBlend,
                color_format,
            )?);
        }
        Ok(())
    }

    /// Creates the blend mode pipeline if it is not there yet.
    pub fn ensure_composite(&mut self, device: &NativeDevice, color_format: Format) -> Result<()> {
        if self.composite.is_none() {
            self.composite = Some(create_pipeline(
                device,
                &BOX_VERT,
                &COMPOSITE_FRAG,
                &[],
                BlendMode::Opaque,
                color_format,
            )?);
        }
        Ok(())
    }

    /// Create only the pipeline kinds used by this order, keeping successful creations for future
    /// frames and retries.
    pub fn ensure(
        &mut self,
        device: &NativeDevice,
        color_format: Format,
        order: &[DrawRef],
    ) -> Result<()> {
        let (text_frag, backdrop_frag, two_source) = if device.supports_dual_source_blending() {
            (
                &TEXT_DUAL_SOURCE_FRAG,
                &BACKDROP_REPLACE_FRAG,
                BlendMode::DualSourceAlpha,
            )
        } else {
            (&TEXT_FRAG, &BACKDROP_FRAG, BlendMode::AlphaBlend)
        };

        for draw in order {
            let (slot, spec): (&mut Option<PipelineHandle>, PipelineSpec<'_>) = match draw {
                DrawRef::Rect(_) => (
                    &mut self.rect,
                    (
                        &RECT_VERT,
                        &RECT_FRAG,
                        &[RECT_LAYOUT],
                        BlendMode::AlphaBlend,
                    ),
                ),
                DrawRef::Shape(_) => (
                    &mut self.shape,
                    (
                        &SHAPE_VERT,
                        &SHAPE_FRAG,
                        &[SHAPE_LAYOUT],
                        BlendMode::AlphaBlend,
                    ),
                ),
                DrawRef::Gradient(_) => (
                    &mut self.gradient,
                    (
                        &GRADIENT_VERT,
                        &GRADIENT_FRAG,
                        &[GRADIENT_LAYOUT],
                        BlendMode::AlphaBlend,
                    ),
                ),
                DrawRef::Image(_) => (
                    &mut self.image,
                    (
                        &IMAGE_VERT,
                        &IMAGE_FRAG,
                        &[IMAGE_LAYOUT],
                        BlendMode::AlphaBlend,
                    ),
                ),
                DrawRef::Text(_) => (
                    &mut self.text,
                    (&TEXT_VERT, text_frag, &[TEXT_LAYOUT], two_source),
                ),
                // a backdrop blurs with box passes, then draws its result
                DrawRef::Backdrop(_) => {
                    if self.box_blur.is_none() {
                        self.box_blur = Some(create_pipeline(
                            device,
                            &BOX_VERT,
                            &BOX_FRAG,
                            &[],
                            BlendMode::Opaque,
                            color_format,
                        )?);
                    }
                    (
                        &mut self.backdrop,
                        (&IMAGE_VERT, backdrop_frag, &[IMAGE_LAYOUT], two_source),
                    )
                }
            };
            if slot.is_none() {
                let (vert, frag, layouts, blend) = spec;
                *slot = Some(create_pipeline(
                    device,
                    vert,
                    frag,
                    layouts,
                    blend,
                    color_format,
                )?);
            }
        }
        Ok(())
    }

    pub fn destroy(&self, device: &NativeDevice) {
        for pipeline in [
            self.rect,
            self.shape,
            self.gradient,
            self.image,
            self.image_array,
            self.image_yuv,
            self.text,
            self.clip_mask,
            self.box_blur,
            self.backdrop,
            self.composite,
        ]
        .into_iter()
        .flatten()
        {
            device.destroy_pipeline(pipeline);
        }
    }
}

fn create_pipeline(
    device: &NativeDevice,
    vert: &ZslShader,
    frag: &ZslShader,
    vertex_layouts: &[VertexLayout],
    blend: BlendMode,
    color_format: Format,
) -> Result<PipelineHandle> {
    let (vert, frag) = (shader(vert)?, shader(frag)?);
    let vertex_shader = device.create_shader(vert)?;
    let fragment_shader = match device.create_shader(frag) {
        Ok(shader) => shader,
        Err(e) => {
            device.destroy_shader(vertex_shader);
            return Err(e);
        }
    };
    let blend = match blend {
        BlendMode::Opaque => None,
        BlendMode::AlphaBlend => Some(BlendState::ALPHA_BLEND),
        BlendMode::DualSourceAlpha => Some(BlendState::DUAL_SOURCE_ALPHA),
    };
    let pipeline = device.create_graphics_pipeline(GraphicsPipelineDesc {
        vertex_shader,
        fragment_shader,
        vertex_layouts,
        topology: PrimitiveTopology::TriangleList,
        color_targets: &[ColorTargetState {
            format: color_format,
            blend,
        }],
        depth_format: None,
        depth: DepthState::default(),
        stencil: None,
        raster: RasterState::default(),
        samples: 1,
    });
    device.destroy_shader(vertex_shader);
    device.destroy_shader(fragment_shader);
    pipeline
}
