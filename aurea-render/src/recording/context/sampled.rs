//! The images `draw_sampled` bakes, kept for the next frame: the same picture comes back as the
//! same image, so its display item keeps its key and is not sampled again.

use crate::geometry::Transform;
use alloc::vec::Vec;
use aurea_foundation::FastHasher;
use aurea_foundation::sync::{LazyLock, Mutex, PoisonError};
use aurea_raster::geometry::rect::Rect;
use aurea_raster::image::Image;
use core::hash::Hash;

/// Pixels the kept images may hold together; a bigger one is not kept.
const BUDGET: u64 = 4 * 1024 * 1024;

static KEPT: LazyLock<Mutex<Vec<(u64, Image)>>> = LazyLock::new(Mutex::default);

/// What a baked image depends on: `what` the caller sampled, the transform and scale it is
/// sampled under, and the device `area` it covers.
pub(super) fn key(what: u64, transform: Transform, scale: f32, area: Rect) -> u64 {
    let mut h = FastHasher::default();
    what.hash(&mut h);
    for v in [
        transform.m11,
        transform.m12,
        transform.m13,
        transform.m21,
        transform.m22,
        transform.m23,
        transform.m31,
        transform.m32,
        transform.m33,
        scale,
        area.x,
        area.y,
        area.width,
        area.height,
    ] {
        v.to_bits().hash(&mut h);
    }
    h.finish_mixed()
}

pub(super) fn get(key: u64) -> Option<Image> {
    let kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    kept.iter()
        .find(|(k, _)| *k == key)
        .map(|(_, image)| image.clone())
}

pub(super) fn put(key: u64, image: &Image) {
    let size = |image: &Image| u64::from(image.width) * u64::from(image.height);
    if size(image) > BUDGET {
        return;
    }
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    kept.push((key, image.clone()));
    while kept.iter().map(|(_, image)| size(image)).sum::<u64>() > BUDGET {
        kept.remove(0);
    }
}
