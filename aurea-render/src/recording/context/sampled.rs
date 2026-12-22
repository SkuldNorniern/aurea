//! The images `draw_sampled` bakes, kept for the next frame: the same picture comes back as the
//! same image, so its display item keeps its key and is not sampled again.

use crate::geometry::Transform;
use alloc::sync::Arc;
use alloc::vec::Vec;
use aurea_foundation::FastHasher;
use aurea_foundation::sync::{LazyLock, Mutex, PoisonError};
use aurea_raster::geometry::rect::Rect;
use aurea_raster::image::Image;
use core::hash::Hash;

/// Pixels the images no frame shows may hold, together with the shown ones.
const BUDGET: u64 = 4 * 1024 * 1024;

/// The images by key, the one used last at the end.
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
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let at = kept.iter().position(|(k, _)| *k == key)?;
    kept[at..].rotate_left(1);
    kept.last().map(|(_, image)| image.clone())
}

pub(super) fn put(key: u64, image: &Image) {
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    kept.push((key, image.clone()));
    trim(&mut kept, BUDGET);
}

/// Drops the images no display list shows, for a renderer that frees memory.
pub(crate) fn release() {
    trim(&mut KEPT.lock().unwrap_or_else(PoisonError::into_inner), 0);
}

/// Drops images, least recently used first, until the rest fit `budget` pixels. One a display list
/// holds stays: dropping it frees nothing and has the next frame bake it again.
fn trim(kept: &mut Vec<(u64, Image)>, budget: u64) {
    let size = |image: &Image| u64::from(image.width) * u64::from(image.height);
    let mut total: u64 = kept.iter().map(|(_, image)| size(image)).sum();
    kept.retain(|(_, image)| {
        let drop = total > budget && Arc::strong_count(&image.data) == 1;
        if drop {
            total -= size(image);
        }
        !drop
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_images_stay_past_the_budget_and_the_oldest_others_go() {
        let image = || Image::new(10, 10, vec![0; 400]);
        let shown = image();
        let mut kept = vec![(1, shown.clone()), (2, image()), (3, image())];
        trim(&mut kept, 200);
        assert_eq!(kept.iter().map(|(k, _)| *k).collect::<Vec<_>>(), [1, 3]);
        trim(&mut kept, 0);
        assert_eq!(kept.iter().map(|(k, _)| *k).collect::<Vec<_>>(), [1]);
    }
}
