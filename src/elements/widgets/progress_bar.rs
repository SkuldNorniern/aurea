use crate::elements::native::NativeElement;
use crate::elements::traits::Element;
use crate::window::require_ui;
use crate::{AureaError, AureaResult, ffi::*};
use aurea_runtime::{FrameInfo, FrameScheduler, TickerId};
use std::sync::PoisonError;
use std::{
    os::raw::c_void,
    sync::{Arc, Mutex},
};

const DEFAULT_SPEED: f64 = 0.6;

struct AnimationState {
    current_value: f64,
    target_value: f64,
    speed: f64,
    increasing: bool,
    enabled: bool,
}

impl AnimationState {
    fn new() -> Self {
        Self {
            current_value: 0.0,
            target_value: 1.0,
            speed: DEFAULT_SPEED,
            increasing: true,
            enabled: false,
        }
    }

    fn update(&mut self, delta: f64) -> Option<f64> {
        if !self.enabled {
            return None;
        }

        let step = self.speed * delta;

        if self.increasing {
            self.current_value += step;
            if self.current_value >= self.target_value {
                self.current_value = self.target_value;
                self.increasing = false;
                self.target_value = 0.0;
            }
        } else {
            self.current_value -= step;
            if self.current_value <= self.target_value {
                self.current_value = self.target_value;
                self.increasing = true;
                self.target_value = 1.0;
            }
        }

        Some(self.current_value)
    }
}

/// A progress bar: a value, a busy state or a sweep back and forth.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::ProgressBar;
///
/// let mut upload = ProgressBar::new()?.initial_value(0.25)?;
/// upload.set_value(0.8)?;
/// let busy = ProgressBar::new()?.indeterminate(true)?;
/// # let _ = busy;
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct ProgressBar {
    handle: NativeElement,
    animation_state: Arc<Mutex<AnimationState>>,
    ticker: Arc<Mutex<Option<TickerId>>>,
}

impl ProgressBar {
    /// A bar at zero. Errors off the UI thread or when the platform makes none.
    pub fn new() -> AureaResult<Self> {
        require_ui()?;
        let handle = unsafe { ng_platform_create_progress_bar() };

        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(Self {
            handle: NativeElement::new(handle)
                .redraws(|h, _| unsafe { ng_platform_progress_bar_invalidate(h) }),
            animation_state: Arc::new(Mutex::new(AnimationState::new())),
            ticker: Arc::new(Mutex::new(None)),
        })
    }

    /// Builder form of [`Self::set_value`].
    pub fn initial_value(mut self, value: f64) -> AureaResult<Self> {
        self.set_value(value)?;
        Ok(self)
    }

    /// Builder form of [`Self::set_percent`].
    pub fn percent(mut self, percent: u8) -> AureaResult<Self> {
        self.set_percent(percent)?;
        Ok(self)
    }

    /// Builder form of [`Self::set_indeterminate`].
    pub fn indeterminate(mut self, indeterminate: bool) -> AureaResult<Self> {
        self.set_indeterminate(indeterminate)?;
        Ok(self)
    }

    /// A bar at `value`.
    #[deprecated(since = "0.2.0", note = "use `ProgressBar::new()?.initial_value(v)`")]
    pub fn with_value(value: f64) -> AureaResult<Self> {
        Self::new()?.initial_value(value)
    }

    /// A bar in indeterminate mode or not.
    #[deprecated(since = "0.2.0", note = "use `ProgressBar::new()?.indeterminate(b)`")]
    pub fn with_indeterminate(indeterminate: bool) -> AureaResult<Self> {
        Self::new()?.indeterminate(indeterminate)
    }

    fn start_ticker(&self) {
        let mut ticker = self.ticker.lock().unwrap_or_else(PoisonError::into_inner);
        if ticker.is_some() {
            return;
        }

        let handle = self.handle.handle() as usize;
        let animation_state = self.animation_state.clone();
        let slot = Arc::clone(&self.ticker);

        let id = FrameScheduler::register_ticker(move |info: FrameInfo| {
            let advanced = {
                let mut state = animation_state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                state.update(info.delta.as_secs_f64())
            };

            match advanced {
                Some(value) => {
                    unsafe {
                        ng_platform_progress_bar_set_value(handle as *mut c_void, value);
                        ng_platform_progress_bar_invalidate(handle as *mut c_void);
                    }
                    true
                }
                None => {
                    *slot.lock().unwrap_or_else(PoisonError::into_inner) = None;
                    false
                }
            }
        });

        *ticker = Some(id);
    }

    fn stop_ticker(&self) {
        if let Some(id) = self
            .ticker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            FrameScheduler::unregister_ticker(id);
        }
    }

    /// Sets the value, clamped to 0 to 1. Leaves indeterminate mode and stops any animation.
    pub fn set_value(&mut self, value: f64) -> AureaResult<()> {
        {
            let mut state = self
                .animation_state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.enabled = false;
        }

        let result = unsafe { ng_platform_progress_bar_set_value(self.handle.handle(), value) };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }

    /// Sets progress from a percent, clamped to 100.
    pub fn set_percent(&mut self, percent: u8) -> AureaResult<()> {
        let normalized = f64::from(percent.min(100)) / 100.0;
        self.set_value(normalized)
    }

    /// Sweeps between 0 and 1 until [`Self::stop_animation`] or a new value.
    pub fn start_animation(&self) -> AureaResult<()> {
        {
            let mut state = self
                .animation_state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.enabled = true;
            state.current_value = 0.0;
            state.target_value = 1.0;
            state.increasing = true;
        }

        self.start_ticker();

        self.invalidate_all();

        Ok(())
    }

    /// Stops the sweep where it is.
    pub fn stop_animation(&self) -> AureaResult<()> {
        self.animation_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .enabled = false;
        self.stop_ticker();
        Ok(())
    }

    /// Sets the sweep speed, as progress per second, clamped to 0.03 to 3.0.
    pub fn set_animation_speed(&self, speed: f64) -> AureaResult<()> {
        let mut state = self
            .animation_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.speed = speed.clamp(0.03, 3.0);
        Ok(())
    }

    /// Switches between showing a value and showing that work goes on.
    pub fn set_indeterminate(&mut self, indeterminate: bool) -> AureaResult<()> {
        {
            let mut state = self
                .animation_state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.enabled = false;
        }

        let result = unsafe {
            ng_platform_progress_bar_set_indeterminate(
                self.handle.handle(),
                if indeterminate { 1 } else { 0 },
            )
        };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }

    /// Greys the bar out, or brings it back.
    pub fn set_enabled(&self, enabled: bool) -> AureaResult<()> {
        let result = unsafe {
            ng_platform_progress_bar_set_enabled(self.handle.handle(), if enabled { 1 } else { 0 })
        };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }
}

impl Element for ProgressBar {
    fn native(&self) -> &NativeElement {
        &self.handle
    }
}

impl Drop for ProgressBar {
    fn drop(&mut self) {
        self.stop_ticker();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweep_advances_by_real_time_not_by_frame_count() {
        let mut state = AnimationState::new();
        state.enabled = true;
        state.speed = 1.0;

        let one_step = state.update(0.5).expect("enabled");

        let mut state = AnimationState::new();
        state.enabled = true;
        state.speed = 1.0;
        let mut many_steps = 0.0;
        for _ in 0..10 {
            many_steps = state.update(0.05).expect("enabled");
        }

        assert!(
            (one_step - many_steps).abs() < 1e-9,
            "{one_step} vs {many_steps}"
        );
    }

    #[test]
    fn the_sweep_turns_around_at_both_ends() {
        let mut state = AnimationState::new();
        state.enabled = true;
        state.speed = 10.0;

        assert_eq!(state.update(1.0), Some(1.0), "clamped at the top");
        assert!(!state.increasing, "and turned around");
        assert_eq!(state.update(1.0), Some(0.0), "clamped at the bottom");
        assert!(state.increasing);
    }
}
