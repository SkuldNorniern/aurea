//! Which source pen input comes from, and the pen mode an app sets. Pen events arrive as
//! `WindowEvent::Pen` and `WindowEvent::PenBatch`; without the `pen` feature none are sent.

use std::sync::atomic::{AtomicU8, Ordering};

use crate::platform::ui_thread;

#[cfg(not(feature = "pen"))]
mod off;
#[cfg(feature = "pen")]
mod on;
mod predict;

pub(crate) use predict::Predictor;

// The mobile builders are each used by one or two of the hosts, not on every target.
#[allow(unused_imports)]
#[cfg(not(feature = "pen"))]
pub(crate) use off::{
    batch_size, deliver, hover, predict, predicted, sample, set_batch_size, set_batching, set_mode,
    status, tap,
};
#[allow(unused_imports)]
#[cfg(feature = "pen")]
pub(crate) use on::{
    batch_size, deliver, hover, predict, predicted, sample, set_batch_size, set_batching, set_mode,
    status, tap,
};

/// Which source pens may use, as a paint app's tablet setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PenMode {
    /// Windows Ink while it sends the pen, Wintab while it does not.
    #[default]
    Auto,
    /// Windows Ink only.
    System,
    /// Wintab only, when the tablet's driver has it.
    Wintab,
}

/// Which source the latest pen sample came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PenSource {
    /// No sample yet.
    #[default]
    None,
    /// The system's own pen input: Windows Ink, on Windows.
    System,
    /// A Wintab driver.
    Wintab,
}

static MODE: AtomicU8 = AtomicU8::new(0);
static SOURCE: AtomicU8 = AtomicU8::new(0);

/// Chooses the source pens use, for the whole app; Windows only, others have one. A stroke being
/// drawn by the source that stops is cancelled. Call on the UI thread.
pub fn set_pen_mode(mode: PenMode) {
    if ui_thread::allowed("set_pen_mode") {
        set_mode(mode);
    }
}

/// Turns on or off the `WindowEvent::PenPredicted` points the desktop and Android make from a
/// stroke's last samples, for the whole app. On by default, as iOS always sends its own; hosts
/// that predict themselves are not affected. Call on the UI thread.
pub fn set_pen_prediction(on: bool) {
    predict::set_enabled(on);
}

/// Whether desktop and Android pen prediction is on; see [`set_pen_prediction`].
pub fn is_pen_prediction_on() -> bool {
    predict::enabled()
}

/// The old name of [`is_pen_prediction_on`].
#[deprecated(since = "0.2.0", note = "use `is_pen_prediction_on`")]
pub fn pen_prediction() -> bool {
    is_pen_prediction_on()
}

/// The source chosen with [`set_pen_mode`], on every platform, even where it changes nothing.
pub fn pen_mode() -> PenMode {
    match MODE.load(Ordering::Relaxed) {
        1 => PenMode::System,
        2 => PenMode::Wintab,
        _ => PenMode::Auto,
    }
}

/// The source the latest pen sample came from, for an app to show which one is live. It stays
/// [`PenSource::None`] while nothing sends the pen, as when Windows Ink is off and the driver has
/// no Wintab, or the tablet is only a mouse.
pub fn pen_source() -> PenSource {
    match SOURCE.load(Ordering::Relaxed) {
        1 => PenSource::System,
        2 => PenSource::Wintab,
        _ => PenSource::None,
    }
}

/// Why Wintab is not in use, as the last attempt to open it ended.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WintabError {
    /// No Wintab driver on the machine.
    Unavailable,
    /// The driver would not open a context; it is tried again when a pen is about.
    OpenFailed,
    /// The tablet reports no pressure range, so Wintab is left unused.
    NoPressure,
}

/// The state of Wintab, for an app that shows why a tablet has no pressure.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PenStatus {
    /// A Wintab context is open.
    pub open: bool,
    /// Wintab packets came within the last second.
    pub packets: bool,
    /// The last failure to open; cleared by a success.
    pub error: Option<WintabError>,
}

impl PenStatus {
    /// The native word: bit 0 open, bit 1 packets, the failure code from bit 8.
    #[cfg_attr(not(all(windows, feature = "pen")), allow(dead_code))]
    fn from_bits(bits: u32) -> Self {
        Self {
            open: bits & 1 != 0,
            packets: bits & 2 != 0,
            error: match bits >> 8 {
                1 => Some(WintabError::Unavailable),
                2 => Some(WintabError::OpenFailed),
                3 => Some(WintabError::NoPressure),
                _ => None,
            },
        }
    }
}

/// Whether Wintab is open and sending, and the last failure to open it. Everything is off or
/// `None` where there is no Wintab. Call on the UI thread.
pub fn pen_status() -> PenStatus {
    if !ui_thread::allowed("pen_status") {
        return PenStatus::default();
    }
    status()
}

/// Whether pen input is built in.
pub(crate) const fn built() -> bool {
    cfg!(feature = "pen")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_bits_read_open_packets_and_error() {
        assert_eq!(PenStatus::from_bits(0), PenStatus::default());
        let status = PenStatus::from_bits(1 | 2 | (2 << 8));
        assert!(status.open && status.packets);
        assert_eq!(status.error, Some(WintabError::OpenFailed));
        assert_eq!(
            PenStatus::from_bits(3 << 8).error,
            Some(WintabError::NoPressure)
        );
    }
}
