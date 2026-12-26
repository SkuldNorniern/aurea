//! The textures YUV pictures are drawn from. A playing video draws a new picture each frame, so a
//! texture whose picture is no longer drawn takes the next one of its size.

use alloc::vec::Vec;

use aurea_foundation::AureaResult;

use super::backend::Gpu2dBackend;
use crate::yuv::YuvImage;

struct Entry {
    image: YuvImage,
    slot: u32,
    /// The last frame that drew it.
    frame: u64,
}

/// Whether one picture fits the texture of the other.
fn is_alike(one: &YuvImage, other: &YuvImage) -> bool {
    one.size() == other.size() && one.is_deep() == other.is_deep()
}

/// One texture for each YUV picture on screen.
#[derive(Default)]
pub struct YuvCache {
    entries: Vec<Entry>,
}

impl YuvCache {
    /// Marks `image` as drawn in `frame`, so its texture is not taken. For every picture of the
    /// frame before the first [`resolve`](Self::resolve).
    pub fn pin(&mut self, image: &YuvImage, frame: u64) {
        if let Some(entry) = self.find(image) {
            entry.frame = frame;
        }
    }

    fn find(&mut self, image: &YuvImage) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| e.image.id() == image.id())
    }

    /// The shader slot of `image`, uploading it when it has none.
    pub fn resolve<B: Gpu2dBackend>(
        &mut self,
        image: &YuvImage,
        backend: &mut B,
        frame: u64,
    ) -> AureaResult<u32> {
        if let Some(slot) = backend.device_yuv(image) {
            return Ok(slot);
        }
        if let Some(entry) = self.find(image) {
            entry.frame = frame;
            return Ok(entry.slot);
        }
        let free = self
            .entries
            .iter_mut()
            .find(|e| e.frame != frame && is_alike(&e.image, image));
        if let Some(entry) = free {
            backend.write_yuv(entry.slot, image)?;
            entry.image = image.clone();
            entry.frame = frame;
            return Ok(entry.slot);
        }
        let slot = backend.create_yuv(image)?;
        self.entries.push(Entry {
            image: image.clone(),
            slot,
            frame,
        });
        Ok(slot)
    }

    /// Frees the textures `frame` did not draw, but for pictures held elsewhere, which a partial
    /// redraw leaves out.
    pub fn finish_frame<B: Gpu2dBackend>(&mut self, backend: &mut B, frame: u64) {
        self.free(backend, |e| e.frame == frame || e.image.is_shared());
    }

    /// Frees the textures `frame` did not draw.
    pub fn trim<B: Gpu2dBackend>(&mut self, backend: &mut B, frame: u64) {
        self.free(backend, |e| e.frame == frame);
    }

    fn free<B: Gpu2dBackend>(&mut self, backend: &mut B, keep: impl Fn(&Entry) -> bool) {
        self.entries.retain(|entry| {
            let kept = keep(entry);
            if !kept {
                backend.evict_image(entry.slot);
            }
            kept
        });
    }
}
