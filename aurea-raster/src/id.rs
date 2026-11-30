//! Process-wide ids for cache keys.

#[cfg(not(target_has_atomic = "64"))]
use core::sync::atomic::AtomicU32;
#[cfg(target_has_atomic = "64")]
use core::sync::atomic::AtomicU64;
use core::sync::atomic::Ordering;

/// A new id, never returned before in this process.
///
/// Targets without 64-bit atomics count in 32 bits, so ids repeat after 2^32 allocations.
#[cfg(target_has_atomic = "64")]
pub(crate) fn next() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A new id, never returned before in this process; see the 64-bit variant.
#[cfg(not(target_has_atomic = "64"))]
pub(crate) fn next() -> u64 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    u64::from(NEXT.fetch_add(1, Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_distinct_and_increase() {
        let a = next();
        let b = next();
        assert!(b > a);
    }
}
