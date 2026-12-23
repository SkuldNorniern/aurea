//! Decoded images, shared by every [`AsyncImage`](super::AsyncImage) of one source.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::Hasher;
use std::io::ErrorKind;
use std::mem::take;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use super::ImageState;
use crate::AureaError;
use crate::image::ClipboardImage;
use crate::render::Image;
use crate::task;
use crate::task::WakeHandle;

/// The most a file or its decoded pixels may take.
const MAX_BYTES: usize = 512 << 20;
/// What the cache keeps of images nobody holds, in pixel bytes.
const BUDGET: usize = 64 << 20;

/// Where an image comes from.
#[derive(Clone, Debug)]
pub(super) enum Source {
    Path(PathBuf),
    Bytes(Arc<[u8]>),
}

/// What makes two requests the same image.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Key {
    Path(PathBuf, Option<(u32, u32)>),
    Bytes(u64, usize, Option<(u32, u32)>),
}

impl Source {
    pub(super) fn key(&self, fit: Option<(u32, u32)>) -> Key {
        match self {
            Self::Path(path) => Key::Path(path.clone(), fit),
            Self::Bytes(bytes) => {
                let mut hash = DefaultHasher::new();
                hash.write(bytes);
                Key::Bytes(hash.finish(), bytes.len(), fit)
            }
        }
    }
}

/// One image's state, shared by clones of the handle.
#[derive(Debug)]
pub(super) struct Entry {
    state: Mutex<ImageState>,
    wakes: Mutex<Vec<WakeHandle>>,
}

impl Entry {
    fn loading() -> Self {
        Self {
            state: Mutex::new(ImageState::Loading),
            wakes: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn state(&self) -> ImageState {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Wakes `wake` when the image is done, or at once when it already is.
    pub(super) fn notify(&self, wake: WakeHandle) {
        let mut wakes = self.wakes.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(self.state(), ImageState::Loading) {
            wakes.push(wake);
        } else {
            drop(wakes);
            wake.wake();
        }
    }

    fn finish(&self, state: ImageState) {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = state;
        let wakes = take(&mut *self.wakes.lock().unwrap_or_else(PoisonError::into_inner));
        for wake in wakes {
            wake.wake();
        }
    }

    /// Pixel bytes the entry holds.
    fn bytes(&self) -> usize {
        match &*self.state.lock().unwrap_or_else(PoisonError::into_inner) {
            ImageState::Ready(image) => image.data.len(),
            _ => 0,
        }
    }

    fn failed(&self) -> bool {
        matches!(
            *self.state.lock().unwrap_or_else(PoisonError::into_inner),
            ImageState::Failed(_)
        )
    }
}

struct Slot {
    entry: Arc<Entry>,
    used: u64,
}

pub(super) struct Cache {
    map: HashMap<Key, Slot>,
    tick: u64,
    budget: usize,
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| Mutex::new(Cache::new(BUDGET)));

pub(super) fn lock() -> MutexGuard<'static, Cache> {
    CACHE.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Cache {
    fn new(budget: usize) -> Self {
        Self {
            map: HashMap::new(),
            tick: 0,
            budget,
        }
    }

    pub(super) fn set_budget(&mut self, budget: usize) {
        self.budget = budget;
        self.evict();
    }

    /// The entry for `key`, and whether it is new and still has to be decoded. A failed one nobody
    /// holds is tried again.
    fn find(&mut self, key: &Key) -> (Arc<Entry>, bool) {
        self.tick += 1;
        if let Some(slot) = self.map.get_mut(key) {
            let retry = slot.entry.failed() && Arc::strong_count(&slot.entry) == 1;
            if !retry {
                slot.used = self.tick;
                return (Arc::clone(&slot.entry), false);
            }
        }
        let entry = Arc::new(Entry::loading());
        let slot = Slot {
            entry: Arc::clone(&entry),
            used: self.tick,
        };
        self.map.insert(key.clone(), slot);
        (entry, true)
    }

    /// Drops what nobody holds, least recently used first, while the pixels exceed the budget.
    /// Failures nobody holds go at once.
    fn evict(&mut self) {
        self.map
            .retain(|_, slot| Arc::strong_count(&slot.entry) > 1 || !slot.entry.failed());
        let mut total: usize = self.map.values().map(|slot| slot.entry.bytes()).sum();
        while total > self.budget {
            let oldest = self
                .map
                .iter()
                .filter(|(_, slot)| Arc::strong_count(&slot.entry) == 1)
                .min_by_key(|(_, slot)| slot.used)
                .map(|(key, _)| key.clone());
            let Some(key) = oldest else { break };
            if let Some(slot) = self.map.remove(&key) {
                total -= slot.entry.bytes();
            }
        }
    }
}

/// The entry for `source`, decoding it in the background when no other holds it.
pub(super) fn acquire(source: &Source, fit: Option<(u32, u32)>) -> Arc<Entry> {
    let key = source.key(fit);
    let (entry, fresh) = lock().find(&key);
    if fresh {
        let (source, mine) = (source.clone(), Arc::clone(&entry));
        let job = task::spawn_blocking(move || decode(&source, fit));
        // detached: the entry is what the result goes to
        drop(task::spawn(async move {
            let state = match job.await {
                Ok(image) => ImageState::Ready(image),
                Err(error) => ImageState::Failed(error),
            };
            mine.finish(state);
            lock().evict();
        }));
    }
    entry
}

fn decode(source: &Source, fit: Option<(u32, u32)>) -> Result<Image, AureaError> {
    let read;
    let bytes: &[u8] = match source {
        Source::Path(path) => {
            read = fs::read(path).map_err(|error| match error.kind() {
                ErrorKind::NotFound => AureaError::file_not_found(path),
                _ => AureaError::PlatformError(error.raw_os_error().unwrap_or(-1)),
            })?;
            &read
        }
        Source::Bytes(bytes) => bytes,
    };
    let pixels = ClipboardImage::decode(bytes, MAX_BYTES)?;
    let image = Image::new(pixels.width, pixels.height, pixels.rgba);
    let Some(target) = fit.and_then(|fit| fitted((image.width, image.height), fit)) else {
        return Ok(image);
    };
    // shrunk here, off the UI thread, so the frames draw less
    Ok(image.downsampled_to((target.0, target.1)).unwrap_or(image))
}

/// The size to shrink `from` to so it fits in `fit`, keeping its shape; `None` when it already does.
fn fitted(from: (u32, u32), fit: (u32, u32)) -> Option<(u32, u32)> {
    let (w, h) = (u64::from(from.0), u64::from(from.1));
    let (fw, fh) = (u64::from(fit.0.max(1)), u64::from(fit.1.max(1)));
    if w <= fw && h <= fh {
        return None;
    }
    // the tighter side decides
    let (tw, th) = if w * fh >= h * fw {
        (fw, (h * fw).div_ceil(w).max(1))
    } else {
        ((w * fh).div_ceil(h).max(1), fh)
    };
    Some((u32::try_from(tw).ok()?, u32::try_from(th).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready(side: u32) -> Arc<Entry> {
        let entry = Arc::new(Entry::loading());
        let pixels = vec![0; (side * side * 4) as usize];
        entry.finish(ImageState::Ready(Image::new(side, side, pixels)));
        entry
    }

    fn put(cache: &mut Cache, name: &str, entry: &Arc<Entry>) {
        let key = Key::Path(name.into(), None);
        cache.tick += 1;
        let used = cache.tick;
        let entry = Arc::clone(entry);
        cache.map.insert(key, Slot { entry, used });
    }

    #[test]
    fn what_nobody_holds_goes_oldest_first_when_over_budget() {
        let mut cache = Cache::new(2 * 100 * 100 * 4);
        let held = ready(100);
        put(&mut cache, "held", &held);
        for name in ["a", "b", "c"] {
            put(&mut cache, name, &ready(100));
        }
        cache.evict();
        let mut left: Vec<_> = cache
            .map
            .keys()
            .map(|key| match key {
                Key::Path(path, _) => path.to_string_lossy().into_owned(),
                Key::Bytes(..) => unreachable!(),
            })
            .collect();
        left.sort();
        assert_eq!(left, ["c", "held"], "the held one stays, then the newest");
    }

    #[test]
    fn what_is_held_stays_over_budget() {
        let mut cache = Cache::new(0);
        let held = ready(10);
        put(&mut cache, "held", &held);
        cache.evict();
        assert_eq!(cache.map.len(), 1);
        drop(held);
        cache.evict();
        assert!(cache.map.is_empty());
    }

    #[test]
    fn a_failure_nobody_holds_is_tried_again() {
        let mut cache = Cache::new(BUDGET);
        let key = Key::Path("x".into(), None);
        let (first, fresh) = cache.find(&key);
        assert!(fresh);
        first.finish(ImageState::Failed(AureaError::ElementOperationFailed));
        let (again, fresh) = cache.find(&key);
        assert!(!fresh, "someone holds the failure");
        drop((first, again));
        let (_, fresh) = cache.find(&key);
        assert!(fresh);
    }

    #[test]
    fn a_big_image_shrinks_to_fit_keeping_its_shape() {
        assert_eq!(fitted((400, 200), (100, 100)), Some((100, 50)));
        assert_eq!(fitted((200, 400), (100, 100)), Some((50, 100)));
        assert_eq!(fitted((100, 100), (100, 100)), None);
        assert_eq!(fitted((50, 10), (100, 100)), None);
    }
}
