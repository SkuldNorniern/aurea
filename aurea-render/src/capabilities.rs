//! What a GPU backend draws itself, what a frame asks of it, and what happens when the two do not
//! meet.

/// The kinds of drawing a renderer handles itself. A `true` field is one it draws; the rest
/// fall back, or are left out, as its [`Fallback`] says.
///
/// ```
/// use aurea_render::GpuFeatures;
///
/// let mine = GpuFeatures::NONE.images(true).clips(true);
/// assert!(mine.images && !mine.textures);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct GpuFeatures {
    /// Gradient fills.
    pub gradients: bool,
    /// Images.
    pub images: bool,
    /// Text glyphs.
    pub text: bool,
    /// Rectangular clips, applied as scissors.
    pub clips: bool,
    /// Clips to any path shape, such as a rounded card or an SVG mask.
    pub path_clips: bool,
    /// Rounded rects and shadows.
    pub rounded_rects: bool,
    /// Arbitrary filled and stroked paths, and the older text commands, which only the CPU
    /// rasterizer draws.
    pub paths: bool,
    /// Blend modes other than normal alpha blending.
    pub blend_modes: bool,
    /// Stroked circles, which the instanced circle path cannot draw.
    pub stroked_circles: bool,
    /// App-made GPU textures.
    pub textures: bool,
    /// Backdrops: blur, saturate, brightness and tint of what is drawn under a shape.
    pub backdrops: bool,
    /// Backdrops with an app's own filter, which runs over CPU pixels.
    pub custom_backdrops: bool,
    /// Translucent clears under a clip, which replace pixels instead of blending over them.
    pub clipped_clears: bool,
}

/// Adds a setter named after each listed field.
macro_rules! setters {
    ($($field:ident),+) => {
        impl GpuFeatures {
            $(
                #[doc = concat!("Sets `", stringify!($field), "`.")]
                #[must_use]
                pub const fn $field(mut self, on: bool) -> Self {
                    self.$field = on;
                    self
                }
            )+
        }
    };
}

setters!(
    gradients,
    images,
    text,
    clips,
    path_clips,
    rounded_rects,
    paths,
    blend_modes,
    stroked_circles,
    textures,
    backdrops,
    custom_backdrops,
    clipped_clears
);

impl GpuFeatures {
    /// Nothing at all.
    pub const NONE: Self = Self {
        gradients: false,
        images: false,
        text: false,
        clips: false,
        path_clips: false,
        rounded_rects: false,
        paths: false,
        blend_modes: false,
        stroked_circles: false,
        textures: false,
        backdrops: false,
        custom_backdrops: false,
        clipped_clears: false,
    };

    /// Everything the CPU rasterizer draws.
    pub const ALL: Self = Self {
        gradients: true,
        images: true,
        text: true,
        clips: true,
        path_clips: true,
        rounded_rects: true,
        paths: true,
        blend_modes: true,
        stroked_circles: true,
        textures: false,
        backdrops: true,
        custom_backdrops: true,
        clipped_clears: true,
    };

    /// What `needed` asks for that this set does not have.
    #[must_use]
    pub const fn missing(self, needed: Self) -> Self {
        Self {
            gradients: needed.gradients && !self.gradients,
            images: needed.images && !self.images,
            text: needed.text && !self.text,
            clips: needed.clips && !self.clips,
            path_clips: needed.path_clips && !self.path_clips,
            rounded_rects: needed.rounded_rects && !self.rounded_rects,
            paths: needed.paths && !self.paths,
            blend_modes: needed.blend_modes && !self.blend_modes,
            stroked_circles: needed.stroked_circles && !self.stroked_circles,
            textures: needed.textures && !self.textures,
            backdrops: needed.backdrops && !self.backdrops,
            custom_backdrops: needed.custom_backdrops && !self.custom_backdrops,
            clipped_clears: needed.clipped_clears && !self.clipped_clears,
        }
    }

    /// Both sets together.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self {
            gradients: self.gradients || other.gradients,
            images: self.images || other.images,
            text: self.text || other.text,
            clips: self.clips || other.clips,
            path_clips: self.path_clips || other.path_clips,
            rounded_rects: self.rounded_rects || other.rounded_rects,
            paths: self.paths || other.paths,
            blend_modes: self.blend_modes || other.blend_modes,
            stroked_circles: self.stroked_circles || other.stroked_circles,
            textures: self.textures || other.textures,
            backdrops: self.backdrops || other.backdrops,
            custom_backdrops: self.custom_backdrops || other.custom_backdrops,
            clipped_clears: self.clipped_clears || other.clipped_clears,
        }
    }

    /// True when no kind of drawing is set.
    pub const fn is_empty(self) -> bool {
        !(self.gradients
            || self.images
            || self.text
            || self.clips
            || self.path_clips
            || self.rounded_rects
            || self.paths
            || self.blend_modes
            || self.stroked_circles
            || self.textures
            || self.backdrops
            || self.custom_backdrops
            || self.clipped_clears)
    }
}

/// What a GPU renderer does with a frame its backend cannot draw all of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Fallback {
    /// Rasterize the whole frame on the CPU and present the pixels through the GPU surface.
    #[default]
    CpuFrame,
    /// Draw what the backend can and leave the rest out, saying once what was missing.
    Partial,
}
