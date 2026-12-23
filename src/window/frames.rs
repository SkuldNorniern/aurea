//! Frame requests and the damage a window has to redraw.

use super::Window;
use crate::AureaResult;
use crate::platform::ui_thread;
use crate::registry::window::process_window_updates;
use crate::render::Rect;
use aurea_runtime::FrameScheduler;
use std::sync::PoisonError;

impl Window {
    /// Schedules a frame to be drawn.
    pub fn schedule_frame(&self) {
        FrameScheduler::schedule();
    }

    /// Adds `rect` to the window's damage and schedules a frame. Nothing draws from this damage;
    /// to repaint part of a canvas use [`Canvas::add_damage`](crate::Canvas::add_damage).
    #[deprecated(
        since = "0.2.0",
        note = "use `Canvas::add_damage`; nothing draws from a window's damage"
    )]
    pub fn add_damage(&self, rect: Rect) {
        let mut damage = self.damage.lock().unwrap_or_else(PoisonError::into_inner);
        damage.add(rect);
        self.schedule_frame();
    }

    /// Takes the rectangle around everything `add_damage` added, `None` when there is none.
    #[deprecated(
        since = "0.2.0",
        note = "use `Canvas::add_damage`; nothing draws from a window's damage"
    )]
    pub fn take_damage(&self) -> Option<Rect> {
        let mut damage = self.damage.lock().unwrap_or_else(PoisonError::into_inner);
        damage.take()
    }

    /// Runs the work queued for this window: calls from its
    /// [`WindowProxy`](crate::window::WindowProxy), UI-thread tasks, the
    /// update callbacks from [`Self::on_update`], then the scheduled frame, which advances the
    /// frame clock, the tickers and the canvas redraws. Call it on the UI thread. Canvas redraw
    /// errors are logged, not returned.
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let window = Window::new("App", (800, 600))?;
    /// window.show();
    /// loop {
    ///     for event in window.poll_events() {
    ///         println!("{event:?}");
    ///     }
    ///     window.process_frames()?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn process_frames(&self) -> AureaResult<()> {
        ui_thread::check("Window::process_frames");
        self.drain_shared();
        process_window_updates(self.handle);
        FrameScheduler::process_frames()
    }
}
