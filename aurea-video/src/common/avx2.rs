//! Whether AVX2 can be used.

use core::arch::x86_64::{__cpuid, __cpuid_count, _xgetbv};
use core::sync::atomic::{AtomicU8, Ordering};

/// Made only where AVX2 is there.
#[derive(Clone, Copy)]
pub(crate) struct Here(());

impl Here {
    #[inline]
    pub(crate) fn find() -> Option<Self> {
        is_there().then_some(Self(()))
    }
}

/// Whether the processor and the system have AVX2.
#[inline]
pub(crate) fn is_there() -> bool {
    const UNKNOWN: u8 = 2;
    static FOUND: AtomicU8 = AtomicU8::new(UNKNOWN);
    let found = FOUND.load(Ordering::Relaxed);
    if found != UNKNOWN {
        return found == 1;
    }
    let found = find();
    FOUND.store(u8::from(found), Ordering::Relaxed);
    found
}

#[cold]
// not all supported compilers have these as safe
#[allow(unused_unsafe)]
fn find() -> bool {
    /// XSAVE in use by the system, and AVX.
    const AVX: u32 = 1 << 27 | 1 << 28;
    const AVX2: u32 = 1 << 5;
    /// The registers that the system keeps.
    const KEPT: u64 = 0b110;
    #[target_feature(enable = "xsave")]
    fn kept() -> u64 {
        // SAFETY: XSAVE is there and in use.
        unsafe { _xgetbv(0) }
    }
    // SAFETY: every `x86_64` processor has CPUID.
    let (most, first) = unsafe { (__cpuid(0).eax, __cpuid(1).ecx) };
    if most < 7 || first & AVX != AVX {
        return false;
    }
    // SAFETY: as above, and there is a leaf 7.
    let seventh = unsafe { __cpuid_count(7, 0).ebx };
    // SAFETY: the system has XSAVE in use, as asked above.
    seventh & AVX2 != 0 && unsafe { kept() } & KEPT == KEPT
}
