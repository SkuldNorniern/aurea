//! Pen sample batching, the pen source and touch mode.

use super::Window;
use crate::input::pen;
use crate::input::pen::{PenSource, PenStatus, pen_source, pen_status};
use crate::input::touch_mode::{self, TouchMode};
use crate::platform::ui_thread;
use crate::screen;
use crate::set_high_frame_rate;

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

    /// Asks for frames at the screen's top rate while `high`, and the system's pacing after; see
    /// [`crate::set_high_frame_rate`]. Whether the host honours it: false on every desktop, where
    /// frames already follow the screen.
    pub fn set_high_frame_rate(&self, high: bool) -> bool {
        set_high_frame_rate(high)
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

    /// Makes the window act like a tablet, or like a desktop window again with `None`, to try a
    /// mobile layout and its gestures at a desk. Call on the UI thread, any time.
    ///
    /// - The window reports [`TouchMode::scale`] as its scale factor, whatever its monitor says:
    ///   the logical size follows, and drawing stays sharp. Windows only; elsewhere the scale
    ///   stays the monitor's.
    /// - [`Self::safe_area`] and [`crate::screen`] give [`TouchMode::safe_area`]. The window is
    ///   not cropped to it: events and drawing keep the window's own origin.
    /// - The mouse is one finger, through the state machine the phones use: the UI gets touch
    ///   pointers, taps and long presses, and no hover. Right and middle buttons do nothing.
    ///   Holding Ctrl as the left button goes down makes it two fingers either side of the
    ///   press: dragging out zooms, dragging around turns. Needs the `touch` feature, and
    ///   `gestures` for the pinch.
    /// - Pen events from a tablet stay pens, and scroll wheels still scroll.
    ///
    /// [`crate::touch_active`] says whether any window is in it, for a theme to pick
    /// [`Theme::touch`](crate::ui::Theme::touch).
    ///
    /// ```rust,no_run
    /// use aurea::{TouchMode, Window};
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = Window::new("Tablet", 1024, 768)?;
    /// window.set_touch_mode(TouchMode::default());
    /// assert_eq!(window.safe_area(), [0.0, 24.0, 0.0, 20.0]);
    /// window.set_touch_mode(None);
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_touch_mode(&self, mode: impl Into<Option<TouchMode>>) {
        ui_thread::check("Window::set_touch_mode");
        touch_mode::set(self.handle, mode.into());
        self.update_scale_factor();
    }

    /// What [`Self::set_touch_mode`] set, `None` for a plain desktop window.
    pub fn touch_mode(&self) -> Option<TouchMode> {
        touch_mode::get(self.handle)
    }

    /// The insets the UI keeps clear of, left, top, right and bottom, in logical pixels: touch
    /// mode's, else [`crate::screen`]'s, which is all zero on the desktop.
    pub fn safe_area(&self) -> [f32; 4] {
        touch_mode::get(self.handle).map_or_else(|| screen().safe_area, |mode| mode.safe_area)
    }
}
