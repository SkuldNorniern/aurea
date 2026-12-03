//! Small text and path masks packed into shared pages, so the runs that use one page draw
//! together instead of one draw a mask.

use crate::collections::HashMap;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cmp::Reverse;

use aurea_foundation::AureaResult;

use super::backend::Gpu2dBackend;

/// Side of a page, in texels.
pub(super) const PAGE: u32 = 512;
/// Pages of one kind kept at once, made as needed: 8 MiB of R8 and 32 MiB of RGBA at most.
const MAX_PAGES: usize = 32;
/// Empty texels kept right of and below each mask, so filtering at its edge reads no neighbour.
const GUTTER: u32 = 1;

/// Where a placed mask is: its page's shader slot and its rect there in 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Placed {
    pub slot: u32,
    pub uv: [f32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    data: usize,
    len: usize,
    width: u32,
    height: u32,
}

impl Key {
    fn of(mask: &Arc<[u8]>, width: u32, height: u32) -> Self {
        Self {
            data: mask.as_ptr() as usize,
            len: mask.len(),
            width,
            height,
        }
    }
}

struct Entry {
    page: usize,
    at: (u32, u32),
    size: (u32, u32),
    /// Holds the bytes, so no other mask takes their address while the key stands.
    keepalive: Arc<[u8]>,
}

/// A row of masks: `height` texels tall from `y`, filled up to `x`.
struct Shelf {
    y: u32,
    height: u32,
    x: u32,
}

struct Page {
    slot: u32,
    mono: bool,
    shelves: Vec<Shelf>,
    /// First row no shelf holds.
    top: u32,
    /// Frame that last drew from it.
    used: u64,
    /// Masks placed on it that are still held.
    live: usize,
    /// Texels those masks take, gutters included.
    live_area: u64,
}

impl Page {
    fn new(slot: u32, mono: bool) -> Self {
        Self {
            slot,
            mono,
            shelves: Vec::new(),
            top: 0,
            used: 0,
            live: 0,
            live_area: 0,
        }
    }

    /// Whether masks that went left more than half of what its shelves hold unused.
    fn fragmented(&self) -> bool {
        self.top >= PAGE / 2 && self.live_area * 2 < u64::from(self.top) * u64::from(PAGE)
    }

    /// Room for `width` by `height`, on the snuggest shelf that fits or a new one.
    fn allocate(&mut self, width: u32, height: u32) -> Option<(u32, u32)> {
        let (w, h) = (width + GUTTER, height + GUTTER);
        // a shelf much taller than the mask would waste its height
        let fits = |s: &Shelf| s.height >= h && s.height * 3 <= h * 4 && s.x + w <= PAGE;
        if let Some(shelf) = self
            .shelves
            .iter_mut()
            .filter(|s| fits(s))
            .min_by_key(|s| s.height)
        {
            let at = (shelf.x, shelf.y);
            shelf.x += w;
            return Some(at);
        }
        if self.top + h > PAGE || w > PAGE {
            return None;
        }
        self.shelves.push(Shelf {
            y: self.top,
            height: h,
            x: w,
        });
        let at = (0, self.top);
        self.top += h;
        Some(at)
    }

    fn reset(&mut self) {
        self.shelves.clear();
        self.top = 0;
        self.live = 0;
        self.live_area = 0;
    }
}

/// A mask a frame placed, waiting for its page write.
struct Pending {
    page: usize,
    at: (u32, u32),
    size: (u32, u32),
    data: Arc<[u8]>,
}

/// Text and path masks small enough to share pages. A backend that has no pages leaves every
/// mask to a texture of its own.
#[derive(Default)]
pub struct MaskAtlas {
    pages: Vec<Page>,
    entries: HashMap<Key, Entry>,
    pending: Vec<Pending>,
    /// The backend made no page when asked, so the atlas stays out of the way.
    unsupported: bool,
}

impl MaskAtlas {
    /// Places `mask`, `width` by `height`, one byte a pixel when `mono` and RGBA otherwise, and
    /// returns where. `None` leaves it to a texture of its own: too big, the backend has no
    /// pages, or every page is in use this frame.
    pub fn place<B: Gpu2dBackend>(
        &mut self,
        mask: &Arc<[u8]>,
        (width, height): (u32, u32),
        mono: bool,
        backend: &mut B,
        frame: u64,
    ) -> AureaResult<Option<Placed>> {
        if self.unsupported || width == 0 || height == 0 || width >= PAGE || height > PAGE / 2 {
            return Ok(None);
        }
        let key = Key::of(mask, width, height);
        if let Some(entry) = self.entries.get(&key) {
            let page = &mut self.pages[entry.page];
            page.used = frame;
            return Ok(Some(placed(page.slot, entry.at, entry.size)));
        }
        let Some((index, at)) = self.room(width, height, mono, backend, frame)? else {
            return Ok(None);
        };
        let page = &mut self.pages[index];
        page.used = frame;
        page.live += 1;
        page.live_area += area(width, height);
        let slot = page.slot;
        self.entries.insert(
            key,
            Entry {
                page: index,
                at,
                size: (width, height),
                keepalive: Arc::clone(mask),
            },
        );
        self.pending.push(Pending {
            page: index,
            at,
            size: (width, height),
            data: Arc::clone(mask),
        });
        Ok(Some(placed(slot, at, (width, height))))
    }

    /// Lets go of the masks nothing else holds any more, and starts over each page that leaves
    /// empty. Run before placing a frame's masks.
    pub fn prune(&mut self) {
        let pages = &mut self.pages;
        self.entries.retain(|_, e| {
            if Arc::strong_count(&e.keepalive) > 1 {
                return true;
            }
            let page = &mut pages[e.page];
            page.live -= 1;
            page.live_area -= area(e.size.0, e.size.1);
            if page.live == 0 {
                page.reset();
            }
            false
        });
        // masks that change every frame leave holes in a page held by ones that stay; packing
        // what is left keeps such a page from spilling into new ones
        for index in 0..self.pages.len() {
            if self.pages[index].fragmented() {
                self.repack(index);
            }
        }
    }

    /// Lays the live masks of page `index` out again from its top, and writes them there.
    fn repack(&mut self, index: usize) {
        let mut moving: Vec<(Key, Pending)> = self
            .entries
            .iter()
            .filter(|(_, e)| e.page == index)
            .map(|(key, e)| {
                let mask = Pending {
                    page: index,
                    at: e.at,
                    size: e.size,
                    data: Arc::clone(&e.keepalive),
                };
                (*key, mask)
            })
            .collect();
        moving.sort_unstable_by_key(|(_, m)| Reverse(m.size.1));
        self.pending.retain(|p| p.page != index);
        let page = &mut self.pages[index];
        page.reset();
        for (key, mut mask) in moving {
            let (w, h) = mask.size;
            match page.allocate(w, h) {
                Some(at) => {
                    page.live += 1;
                    page.live_area += area(w, h);
                    if let Some(entry) = self.entries.get_mut(&key) {
                        entry.at = at;
                    }
                    mask.at = at;
                    self.pending.push(mask);
                }
                // placed again on whatever page has room when next drawn
                None => {
                    self.entries.remove(&key);
                }
            }
        }
    }

    /// Writes this frame's new masks into their pages, one backend call a page.
    pub fn flush<B: Gpu2dBackend>(&mut self, backend: &mut B) -> AureaResult<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        self.pending.sort_by_key(|p| p.page);
        let mut start = 0;
        while start < self.pending.len() {
            let page = self.pending[start].page;
            let end = start
                + self.pending[start..]
                    .iter()
                    .take_while(|p| p.page == page)
                    .count();
            let writes: Vec<(u32, u32, u32, u32, &[u8])> = self.pending[start..end]
                .iter()
                .map(|p| (p.at.0, p.at.1, p.size.0, p.size.1, &p.data[..]))
                .collect();
            backend.write_mask_page(self.pages[page].slot, &writes)?;
            start = end;
        }
        self.pending.clear();
        Ok(())
    }

    /// Frees the pages `frame` did not draw from, for memory pressure. Their masks are placed
    /// again when next drawn.
    pub fn release<B: Gpu2dBackend>(&mut self, backend: &mut B, frame: u64) {
        let mut kept = Vec::with_capacity(self.pages.len());
        let mut moved = Vec::with_capacity(self.pages.len());
        for page in self.pages.drain(..) {
            if page.used == frame {
                moved.push(Some(kept.len()));
                kept.push(page);
            } else {
                moved.push(None);
                backend.evict_image(page.slot);
            }
        }
        self.pages = kept;
        self.entries.retain(|_, e| match moved[e.page] {
            Some(page) => {
                e.page = page;
                true
            }
            None => false,
        });
        self.pending.clear();
    }

    /// A page of the kind with room, made or reset when none has any.
    fn room<B: Gpu2dBackend>(
        &mut self,
        width: u32,
        height: u32,
        mono: bool,
        backend: &mut B,
        frame: u64,
    ) -> AureaResult<Option<(usize, (u32, u32))>> {
        for (index, page) in self.pages.iter_mut().enumerate() {
            if page.mono == mono
                && let Some(at) = page.allocate(width, height)
            {
                return Ok(Some((index, at)));
            }
        }
        let kind = self.pages.iter().filter(|p| p.mono == mono).count();
        if kind < MAX_PAGES {
            let Some(slot) = backend.create_mask_page(PAGE, mono)? else {
                self.unsupported = true;
                return Ok(None);
            };
            self.pages.push(Page::new(slot, mono));
            let index = self.pages.len() - 1;
            return Ok(self.pages[index]
                .allocate(width, height)
                .map(|at| (index, at)));
        }
        // the page of the kind this frame has not drawn from, idle the longest, starts over
        let Some(index) = self
            .pages
            .iter()
            .enumerate()
            .filter(|(_, p)| p.mono == mono && p.used < frame)
            .min_by_key(|(_, p)| p.used)
            .map(|(i, _)| i)
        else {
            return Ok(None);
        };
        self.entries.retain(|_, e| e.page != index);
        self.pending.retain(|p| p.page != index);
        let page = &mut self.pages[index];
        page.reset();
        Ok(page.allocate(width, height).map(|at| (index, at)))
    }
}

/// Texels a `width` by `height` mask takes on a page, gutters included.
fn area(width: u32, height: u32) -> u64 {
    u64::from(width + GUTTER) * u64::from(height + GUTTER)
}

#[allow(clippy::cast_precision_loss)]
fn placed(slot: u32, (x, y): (u32, u32), (w, h): (u32, u32)) -> Placed {
    let page = PAGE as f32;
    Placed {
        slot,
        uv: [
            x as f32 / page,
            y as f32 / page,
            (x + w) as f32 / page,
            (y + h) as f32 / page,
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::GpuFeatures;
    use crate::gpu::batch::{RectInstance, ShapeInstance};
    use crate::gpu::frame_plan::FramePlan;
    use crate::renderer::FrameOutcome;
    use alloc::vec;

    /// A backend with pages, counting what it was asked for.
    #[derive(Default)]
    struct Pages {
        made: u32,
        writes: usize,
    }

    impl Gpu2dBackend for Pages {
        fn resize(&mut self, _: u32, _: u32) -> AureaResult<()> {
            Ok(())
        }

        fn upload_image(&mut self, _: u32, _: u32, _: &[u8]) -> AureaResult<u32> {
            Ok(1000)
        }

        fn create_mask_page(&mut self, _: u32, _: bool) -> AureaResult<Option<u32>> {
            self.made += 1;
            Ok(Some(self.made))
        }

        fn write_mask_page(
            &mut self,
            _: u32,
            writes: &[(u32, u32, u32, u32, &[u8])],
        ) -> AureaResult<()> {
            self.writes += writes.len();
            Ok(())
        }

        fn features(&self) -> GpuFeatures {
            GpuFeatures::ALL
        }

        fn evict_image(&mut self, _: u32) {}

        fn present_frame(
            &mut self,
            _: &FramePlan,
            _: &[RectInstance],
            _: &[ShapeInstance],
        ) -> AureaResult<FrameOutcome> {
            Ok(FrameOutcome::Presented)
        }
    }

    fn mask(width: u32, height: u32) -> Arc<[u8]> {
        Arc::from(vec![255u8; (width * height) as usize])
    }

    fn overlap(a: [f32; 4], b: [f32; 4]) -> bool {
        a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
    }

    #[test]
    fn small_masks_share_a_page_without_overlapping() {
        let (mut atlas, mut backend) = (MaskAtlas::default(), Pages::default());
        let masks: Vec<_> = [(40, 12), (90, 30), (7, 7), (200, 100)]
            .into_iter()
            .map(|(w, h)| (mask(w, h), (w, h)))
            .collect();
        let placed: Vec<Placed> = masks
            .iter()
            .map(|(m, size)| {
                atlas
                    .place(m, *size, true, &mut backend, 1)
                    .unwrap()
                    .unwrap()
            })
            .collect();
        assert!(placed.iter().all(|p| p.slot == placed[0].slot), "one page");
        for (i, a) in placed.iter().enumerate() {
            for b in &placed[i + 1..] {
                assert!(!overlap(a.uv, b.uv), "{a:?} and {b:?}");
            }
        }
        atlas.flush(&mut backend).unwrap();
        assert_eq!(backend.writes, masks.len());
        // drawn again, nothing new is written
        for (m, size) in &masks {
            atlas.place(m, *size, true, &mut backend, 2).unwrap();
        }
        atlas.flush(&mut backend).unwrap();
        assert_eq!(backend.writes, masks.len());
    }

    #[test]
    fn a_mask_too_big_for_a_page_stays_out() {
        let (mut atlas, mut backend) = (MaskAtlas::default(), Pages::default());
        let wide = mask(PAGE, 8);
        assert!(
            atlas
                .place(&wide, (PAGE, 8), true, &mut backend, 1)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_page_left_empty_starts_over() {
        let (mut atlas, mut backend) = (MaskAtlas::default(), Pages::default());
        let first = mask(30, 30);
        atlas
            .place(&first, (30, 30), true, &mut backend, 1)
            .unwrap();
        let second = mask(30, 30);
        let later = atlas
            .place(&second, (30, 30), true, &mut backend, 1)
            .unwrap()
            .unwrap();
        assert!(later.uv[0] > 0.0, "beside the first");
        atlas.flush(&mut backend).unwrap();
        drop((first, second));
        atlas.prune();
        let again = mask(30, 30);
        let placed = atlas
            .place(&again, (30, 30), true, &mut backend, 2)
            .unwrap()
            .unwrap();
        assert_eq!(placed.uv[..2], [0.0, 0.0], "from the top again");
        assert_eq!(backend.made, 1, "same page");
    }

    #[test]
    fn a_label_changing_every_frame_beside_steady_ones_keeps_to_one_page() {
        let (mut atlas, mut backend) = (MaskAtlas::default(), Pages::default());
        let steady: Vec<_> = (0..20).map(|_| mask(60, 14)).collect();
        for frame in 1..2000u64 {
            atlas.prune();
            for m in &steady {
                atlas
                    .place(m, (60, 14), false, &mut backend, frame)
                    .unwrap()
                    .unwrap();
            }
            // a new mask each frame, dropped by the next
            let label = mask(70, 14);
            atlas
                .place(&label, (70, 14), false, &mut backend, frame)
                .unwrap()
                .unwrap();
            atlas.flush(&mut backend).unwrap();
        }
        assert_eq!(backend.made, 1);
    }

    #[test]
    fn full_pages_in_use_leave_a_mask_out_and_idle_ones_start_over() {
        let (mut atlas, mut backend) = (MaskAtlas::default(), Pages::default());
        // with the gutter, two masks a shelf and four shelves a page
        let (w, h) = (PAGE / 2 - GUTTER, PAGE / 4 - GUTTER);
        let mut held = Vec::new();
        for _ in 0..MAX_PAGES * 8 {
            let m = mask(w, h);
            assert!(
                atlas
                    .place(&m, (w, h), true, &mut backend, 1)
                    .unwrap()
                    .is_some()
            );
            held.push(m);
        }
        let extra = mask(w, h);
        assert!(
            atlas
                .place(&extra, (w, h), true, &mut backend, 1)
                .unwrap()
                .is_none(),
            "every page drawn from this frame"
        );
        assert!(
            atlas
                .place(&extra, (w, h), true, &mut backend, 2)
                .unwrap()
                .is_some(),
            "next frame an idle page starts over"
        );
        assert_eq!(backend.made as usize, MAX_PAGES);
    }
}
