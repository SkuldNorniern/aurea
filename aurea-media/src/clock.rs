//! Between times and counts of samples.

use core::time::Duration;

/// When the sample after `count` others plays.
pub(crate) fn time_of(count: u64, rate: u32) -> Duration {
    let rate = u64::from(rate);
    Duration::from_secs(count / rate) + Duration::from_nanos(count % rate * 1_000_000_000 / rate)
}

/// The sample that plays nearest to `time`, up to a place no file reaches.
pub(crate) fn sample_at(time: Duration, rate: u32) -> u64 {
    let sample = (time.as_nanos() * u128::from(rate) + 500_000_000) / 1_000_000_000;
    u64::try_from(sample)
        .unwrap_or(u64::MAX)
        .min(u64::MAX >> 20)
}
