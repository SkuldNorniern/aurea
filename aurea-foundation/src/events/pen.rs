//! Pen readings, pen phases and pen tap actions, plus the pen batch read from a window event.

use super::key::Modifiers;
use super::window::WindowEvent;
use core::slice;
use core::time::Duration;

impl WindowEvent {
    /// Actual pen readings carried by this event, for code accepting both single
    /// readings and batches. Returns an empty slice for other events, including
    /// predictions, which must be handled separately.
    ///
    /// ```
    /// use aurea_foundation::{PenPhase, PenSample, WindowEvent};
    ///
    /// let reading = PenSample::at(0.0, 0.0).phase(PenPhase::Down);
    /// assert_eq!(WindowEvent::Pen(reading).pen_samples().len(), 1);
    /// assert_eq!(WindowEvent::PenBatch(vec![reading; 3]).pen_samples().len(), 3);
    /// assert!(WindowEvent::Focused.pen_samples().is_empty());
    /// ```
    pub fn pen_samples(&self) -> &[PenSample] {
        match self {
            Self::Pen(sample) => slice::from_ref(sample),
            Self::PenBatch(samples) => samples,
            _ => &[],
        }
    }
}

/// One pen reading: position, pressure, tilt, phase and time.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub struct PenSample {
    /// Position in logical pixels, like [`WindowEvent::MouseMove`], but not rounded to whole pixels
    /// where the tablet reports finer.
    pub x: f64,
    /// Vertical position, as for `x`.
    pub y: f64,
    /// How hard the pen presses, from 0.0 to 1.0. 0.0 while hovering; 1.0 on touch for a pen that
    /// does not report pressure.
    pub pressure: f32,
    /// Lean in degrees, -90 to 90: positive `tilt_x` toward the right, positive `tilt_y` toward the
    /// user.
    pub tilt_x: f32,
    /// Lean in degrees, as for `tilt_x`.
    pub tilt_y: f32,
    /// Rotation about the pen's own axis in degrees, 0 to 360.
    pub twist: f32,
    /// Where the pen is in its stroke.
    pub phase: PenPhase,
    /// Which end of the pen is in use.
    pub tool: PenTool,
    /// The barrel button is held.
    pub barrel: bool,
    /// Modifier keys held down.
    pub modifiers: Modifiers,
    /// When the pen was read, as time since a fixed point early in the process, on the host's
    /// monotonic clock.
    pub time: Duration,
}

impl PenSample {
    /// A reading at `x`, `y` with the other fields at their defaults, for a host or a test to
    /// fill in.
    pub fn at(x: f64, y: f64) -> Self {
        Self {
            x,
            y,
            ..Self::default()
        }
    }

    /// Sets the pressure, 0.0 to 1.0.
    #[must_use]
    pub fn pressure(mut self, pressure: f32) -> Self {
        self.pressure = pressure;
        self
    }

    /// Sets the lean in degrees, `x` toward the right and `y` toward the user.
    #[must_use]
    pub fn tilt(mut self, x: f32, y: f32) -> Self {
        self.tilt_x = x;
        self.tilt_y = y;
        self
    }

    /// Sets the rotation about the pen's own axis in degrees.
    #[must_use]
    pub fn twist(mut self, twist: f32) -> Self {
        self.twist = twist;
        self
    }

    /// Sets where the pen is in its stroke.
    #[must_use]
    pub fn phase(mut self, phase: PenPhase) -> Self {
        self.phase = phase;
        self
    }

    /// Sets which end of the pen is in use.
    #[must_use]
    pub fn tool(mut self, tool: PenTool) -> Self {
        self.tool = tool;
        self
    }

    /// Sets whether the barrel button is held.
    #[must_use]
    pub fn barrel(mut self, barrel: bool) -> Self {
        self.barrel = barrel;
        self
    }

    /// Sets the modifier keys held down.
    #[must_use]
    pub fn modifiers(mut self, modifiers: Modifiers) -> Self {
        self.modifiers = modifiers;
        self
    }

    /// Sets when the pen was read, on the host's monotonic clock.
    #[must_use]
    pub fn time(mut self, time: Duration) -> Self {
        self.time = time;
        self
    }
}

/// Where a [`PenSample`] falls in a stroke.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum PenPhase {
    /// In range but not touching.
    #[default]
    Hover,
    /// Touched down; a stroke starts.
    Down,
    /// Moving while touching.
    Move,
    /// Lifted; the stroke ends.
    Up,
    /// The system took the pen back, such as for a palm or a gesture: drop the stroke.
    Cancel,
}

/// What the user set a pen's tap or squeeze to do; see [`WindowEvent::PenTap`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum PenTapAction {
    /// Nothing: the app should ignore it.
    Ignore,
    /// Switch between the current tool and the eraser.
    #[default]
    SwitchEraser,
    /// Switch between the current tool and the one before.
    SwitchPrevious,
    /// Show the colour or tool palette.
    ShowPalette,
    /// Something the system does itself, such as a shortcut.
    System,
}

impl PenTapAction {
    /// The number the platform layer hands over for this action.
    ///
    /// ```
    /// use aurea_foundation::PenTapAction;
    ///
    /// assert_eq!(PenTapAction::from_raw(0), PenTapAction::Ignore);
    /// assert_eq!(PenTapAction::from_raw(3), PenTapAction::ShowPalette);
    /// ```
    pub fn from_raw(action: u32) -> Self {
        match action {
            0 => Self::Ignore,
            1 => Self::SwitchEraser,
            2 => Self::SwitchPrevious,
            3 => Self::ShowPalette,
            _ => Self::System,
        }
    }
}

/// Which end of the pen is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum PenTool {
    /// The writing tip.
    #[default]
    Tip,
    /// The eraser end, or the tip turned to erase.
    Eraser,
}

impl PenPhase {
    /// The number the platform layer hands over for this phase.
    ///
    /// ```
    /// use aurea_foundation::PenPhase;
    ///
    /// assert_eq!(PenPhase::from_raw(1), PenPhase::Down);
    /// assert_eq!(PenPhase::from_raw(0), PenPhase::Hover);
    /// ```
    pub fn from_raw(phase: u32) -> Self {
        match phase {
            1 => Self::Down,
            2 => Self::Move,
            3 => Self::Up,
            5 => Self::Cancel,
            _ => Self::Hover,
        }
    }

    /// Whether the pen touches the surface.
    ///
    /// ```
    /// use aurea_foundation::PenPhase;
    ///
    /// assert!(PenPhase::Move.touching());
    /// assert!(!PenPhase::Hover.touching());
    /// assert!(!PenPhase::Up.touching());
    /// ```
    pub fn touching(self) -> bool {
        matches!(self, Self::Down | Self::Move)
    }
}
