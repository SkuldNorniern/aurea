//! The resolved draw list a backend gets for one frame: texture slots filled in, painter order
//! kept.

use alloc::vec::Vec;
use aurea_raster::paint::color::Color;

use crate::gpu::batch::{BackdropDraw, BlendRun, DrawRef};
use alloc::sync::Arc;
use aurea_raster::geometry::path::Path;
use aurea_raster::geometry::rect::Rect;

/// A gradient to draw, with its colour table's texture slot.
#[derive(Clone, Copy, Debug, Default)]
pub struct GradientPlanEntry {
    /// Destination rectangle, `[x, y, width, height]` in physical pixels.
    pub rect: [f32; 4],
    /// As the batch's `GradientInstance`: pixel to the gradient's x, then kind, spread and table
    /// size in one number.
    pub across: [f32; 4],
    /// Pixel to the gradient's y, then the opacity.
    pub down: [f32; 4],
    /// The arguments of its kind.
    pub args: [f32; 4],
    /// Slot of the colour table.
    pub slot: u32,
    /// Index into `texts` of the coverage mask.
    pub cover: Option<u32>,
}

/// An image to draw, with its texture slot. Its UV rect is in 0 to 1.
#[derive(Clone, Copy, Debug, Default)]
pub struct ImagePlanEntry {
    /// Skew of a quad draw: the y term of the x edge, then the x term of the y edge. Zero for a
    /// plain rect.
    pub affine: [f32; 4],
    /// Destination rectangle. For a quad, its origin, then the x and y edge spans.
    pub rect: [f32; 4],
    /// Source rectangle as min x, min y, max x, max y, in 0 to 1.
    pub uv: [f32; 4],
    /// Tint colour, RGBA, each channel in `0.0..=1.0`.
    pub tint: [f32; 4],
    /// Source width and height in texels, then 1 for nearest filtering else 0, then 1 for smooth
    /// else 0. For a YUV picture the last two are the texels a pixel covers, across and down.
    pub sampling: [f32; 4],
    /// Texture slot.
    pub slot: u32,
}

/// A text run to draw, with its coverage mask's texture slot.
#[derive(Clone, Copy, Debug, Default)]
pub struct TextPlanEntry {
    /// Destination rectangle, `[x, y, width, height]` in physical pixels.
    pub rect: [f32; 4],
    /// Text colour, RGBA, each channel in `0.0..=1.0`.
    pub color: [f32; 4],
    /// Mask texture slot.
    pub slot: u32,
    /// The mask's rect in its texture, min x, min y, max x, max y, in 0 to 1.
    pub uv: [f32; 4],
    /// Whether the mask has one channel, a path's coverage, rather than text's RGBA.
    pub mono: bool,
}

/// One frame, resolved and ready for a backend to draw. Rects and shapes are not here: the
/// backend gets them beside the plan.
#[derive(Debug, Default)]
pub struct FramePlan {
    /// Gradient instances, with their colour table slots.
    pub gradients: Vec<GradientPlanEntry>,
    /// Image instances, with their texture slots.
    pub images: Vec<ImagePlanEntry>,
    /// Text instances, with their mask texture slots. Also the masks of gradients.
    pub texts: Vec<TextPlanEntry>,
    /// Backdrops, which `order` names by index.
    pub backdrops: Vec<BackdropDraw>,
    /// Items with a blend mode other than normal: their draws in `order`, the mode and bounds.
    pub blends: Vec<BlendRun>,
    /// Draws in painter order. Each names an index into the array of its kind: `gradients`,
    /// `images`, `texts`, `backdrops`, or the rect and shape arrays the backend gets beside this
    /// plan.
    pub order: Vec<DrawRef>,
    /// The clip for each entry in [`Self::order`], in physical pixels.
    pub clips: Vec<Option<Rect>>,
    /// Device-space path clips aligned with [`Self::order`].
    pub path_clips: Vec<Option<Arc<[Path]>>>,
    /// Background clear colour, if any.
    pub clear: Option<Color>,
    /// Physical width of the target, for viewport setup.
    pub viewport_width: u32,
    /// Physical height of the target, for viewport setup.
    pub viewport_height: u32,
    /// The regions this frame redraws over the last one, which the target kept; the whole frame
    /// when empty.
    pub damage: Vec<Rect>,
    /// Whether the target should keep this frame for the next to redraw only a region of.
    pub keep: bool,
}

impl FramePlan {
    /// Creates an empty plan.
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears all per-frame data. Keeps the heap allocations for the next frame.
    pub fn reset(&mut self) {
        self.gradients.clear();
        self.images.clear();
        self.texts.clear();
        self.backdrops.clear();
        self.blends.clear();
        self.order.clear();
        self.clips.clear();
        self.path_clips.clear();
        self.clear = None;
        self.damage.clear();
    }
}
