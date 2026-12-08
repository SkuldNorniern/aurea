//! Pen sample batching and the pen source.

use super::Window;
use crate::input::pen;
use crate::input::pen::{PenSource, PenStatus, pen_source, pen_status};
use crate::platform::ui_thread;

impl Window {
    /// Delivers new consecutive pen samples as `WindowEvent::PenBatch`, at most
    /// 64 samples per event. Input ordering and sample timestamps are preserved.
    /// Disabled by default; applies to the desktop event queue on every platform.
    pub fn set_pen_batching(&self, enabled: bool) {
        ui_thread::check("Window::set_pen_batching");
        pen::set_batching(&self.event_queue, enabled);
    }

    /// Groups consecutive native pen readings into events of up to `size`
    /// samples (maximum 256). Zero restores individual `Pen` events. A batch is
    /// delivered on the next event drain even when not full; this adds no timer
    /// or sample-rate limit. Applies to the desktop queue on every platform.
    /// Use [`PenSampler`](crate::window::PenSampler) for per-tool rate limits and stabilization
    /// while keeping
    /// the original events available to other consumers.
    ///
    /// ```rust,no_run
    /// use aurea::{PenSampler, PenSampling, Window, WindowEvent};
    /// use std::time::Duration;
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = Window::new("Brush input", 800, 600)?;
    /// window.set_pen_batch_size(64);
    /// let mut brush = PenSampler::new(PenSampling {
    ///     position_smoothing: Duration::from_millis(20),
    ///     pressure_smoothing: Duration::from_millis(8),
    ///     reset_after: Duration::from_millis(250),
    ///     ..PenSampling::at_hz(240)
    /// });
    /// for event in window.poll_events() {
    ///     if matches!(event, WindowEvent::Unfocused) {
    ///         brush.reset();
    ///     }
    ///     for raw in event.pen_samples() {
    ///         if let Some(sample) = brush.sample(*raw) {
    ///             // Send `sample` to the brush; retain `raw` for stroke recording.
    ///             # let _ = sample;
    ///         }
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_pen_batch_size(&self, size: usize) {
        ui_thread::check("Window::set_pen_batch_size");
        pen::set_batch_size(&self.event_queue, size);
    }

    /// Which source the latest pen sample came from, so an app can show it; see
    /// [`crate::set_pen_mode`] to choose one.
    pub fn pen_source(&self) -> PenSource {
        pen_source()
    }

    /// Whether Wintab is open and sending, and why it is not; see [`crate::pen_status`].
    pub fn pen_status(&self) -> PenStatus {
        pen_status()
    }

    /// Current pen batch limit, or zero for individual pen events.
    pub fn pen_batch_size(&self) -> usize {
        ui_thread::check("Window::pen_batch_size");
        pen::batch_size(&self.event_queue)
    }
}
