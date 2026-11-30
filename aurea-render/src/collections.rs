//! The maps and sets the caches key with: hashbrown with the foundation's fast hasher, the same with
//! and without `std`.

use aurea_foundation::FastBuild;
use hashbrown::{HashMap as Map, HashSet as Set};

pub(crate) type HashMap<K, V> = Map<K, V, FastBuild>;
pub(crate) type HashSet<K> = Set<K, FastBuild>;
