//! The local time zone's offset from UTC, from the system.

/// Seconds east of UTC at `unix` seconds since 1970.
#[cfg(unix)]
pub(super) fn offset(unix: i64) -> Option<i32> {
    use std::mem::MaybeUninit;
    use std::os::raw::{c_char, c_int, c_long};

    /// `struct tm`, the same on Linux, macOS, iOS, Android and the BSDs.
    #[repr(C)]
    struct Tm {
        fields: [c_int; 9],
        gmtoff: c_long,
        zone: *const c_char,
    }

    // `time_t`: 64 bits but on 32-bit Android and glibc, where it is a `long`
    #[cfg(target_pointer_width = "64")]
    type Time = i64;
    #[cfg(not(target_pointer_width = "64"))]
    type Time = c_long;

    unsafe extern "C" {
        fn tzset();
        fn localtime_r(time: *const Time, out: *mut Tm) -> *mut Tm;
    }

    let time = Time::try_from(unix).ok()?;
    let mut tm = MaybeUninit::<Tm>::zeroed();
    // SAFETY: `time` is a `time_t` and `tm` is room for a `struct tm`; zeroes are a valid one.
    let tm = unsafe {
        tzset();
        if localtime_r(&raw const time, tm.as_mut_ptr()).is_null() {
            return None;
        }
        tm.assume_init()
    };
    i32::try_from(tm.gmtoff).ok()
}

/// Seconds east of UTC at `unix` seconds since 1970.
#[cfg(windows)]
pub(super) fn offset(unix: i64) -> Option<i32> {
    use std::ptr::null;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    /// `SYSTEMTIME`.
    type Parts = [u16; 8];

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FileTimeToSystemTime(time: *const FileTime, out: *mut Parts) -> i32;
        fn SystemTimeToFileTime(time: *const Parts, out: *mut FileTime) -> i32;
        fn SystemTimeToTzSpecificLocalTimeEx(
            zone: *const u8,
            utc: *const Parts,
            local: *mut Parts,
        ) -> i32;
    }

    /// Seconds from 1601, where file times start, to 1970.
    const TO_1970: i64 = 11_644_473_600;
    /// File time ticks a second.
    const TICKS: u64 = 10_000_000;

    let seconds = u64::try_from(unix.checked_add(TO_1970)?).ok()?;
    let ticks = seconds.checked_mul(TICKS)?;
    #[allow(clippy::cast_possible_truncation)]
    let utc = FileTime {
        low: ticks as u32,
        high: (ticks >> 32) as u32,
    };
    let (mut parts, mut moved) = (Parts::default(), Parts::default());
    let mut local = FileTime::default();
    // SAFETY: every pointer is to a live local of the type the call fills or reads, and a null
    // zone asks for the one in use.
    let done = unsafe {
        FileTimeToSystemTime(&raw const utc, &raw mut parts) != 0
            && SystemTimeToTzSpecificLocalTimeEx(null(), &raw const parts, &raw mut moved) != 0
            && SystemTimeToFileTime(&raw const moved, &raw mut local) != 0
    };
    if !done {
        return None;
    }
    let there = (u64::from(local.high) << 32 | u64::from(local.low)) / TICKS;
    i32::try_from(there.cast_signed() - seconds.cast_signed()).ok()
}

#[cfg(not(any(unix, windows)))]
pub(super) fn offset(_: i64) -> Option<i32> {
    None
}
