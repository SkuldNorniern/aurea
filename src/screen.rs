//! The shape of the screen around the UI: what a touch host knows and a desktop has none of.

use std::sync::Mutex;
use std::sync::PoisonError;

use crate::render::{Insets, Rect};

const MOST_CUTOUTS: usize = 4;

/// What cuts into the screen, in logical pixels. All zero on the desktop.
///
/// The UI's origin is the safe area's top left, and everything here is measured from the UI, so an
/// app reads it against the size it was given.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Screen {
    /// The bars and cutouts the UI is already kept inside of.
    pub safe_area: Insets,
    /// How far past the safe area the system takes swipes. The UI still draws there, so a canvas
    /// keeps the room and a control stays out. Android only; on iOS the safe area covers them.
    pub gestures: Insets,
    /// The screen's corner radii: top left, top right, bottom right, bottom left. Android 12 and
    /// later; iOS has no public way to ask, and its safe area keeps clear of most of them.
    pub corners: [f32; 4],
    cutouts: [Rect; MOST_CUTOUTS],
    cutout_count: usize,
}

impl Screen {
    /// A screen with only `safe_area`.
    pub(crate) fn safe(safe_area: Insets) -> Self {
        Self {
            safe_area,
            ..Self::default()
        }
    }

    /// From device pixels measured from the screen's top left, at `scale` pixels per logical one.
    /// `cutouts` are x, y, width and height, one after another.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn from_pixels(
        scale: f32,
        insets: [f32; 4],
        gestures: [f32; 4],
        corners: [f32; 4],
        cutouts: &[f32],
    ) -> Self {
        let scale = if scale > 0.0 { scale } else { 1.0 };
        let safe_area = Insets::from(insets.map(|v| v.max(0.0) / scale));
        let mut past = [0.0; 4];
        for (i, out) in past.iter_mut().enumerate() {
            *out = (gestures[i] - insets[i]).max(0.0) / scale;
        }
        let mut out = Self {
            safe_area,
            gestures: Insets::from(past),
            corners: corners.map(|v| v.max(0.0) / scale),
            ..Self::default()
        };
        for [x, y, width, height] in cutouts.as_chunks::<4>().0.iter().take(MOST_CUTOUTS) {
            out.cutouts[out.cutout_count] = Rect::new(
                x / scale - safe_area.left,
                y / scale - safe_area.top,
                width / scale,
                height / scale,
            );
            out.cutout_count += 1;
        }
        out
    }

    /// The camera holes and notches, as rects the UI may overlap.
    pub fn cutouts(&self) -> &[Rect] {
        &self.cutouts[..self.cutout_count]
    }

    /// For each of the UI's corners, in [`Self::corners`]' order, how far in along both edges a
    /// control has to start for its corner to be on the screen. 0 where the safe area is enough.
    pub fn corner_clearance(&self) -> [f32; 4] {
        let Insets {
            left,
            top,
            right,
            bottom,
        } = self.safe_area;
        let sides = [(left, top), (right, top), (right, bottom), (left, bottom)];
        let mut out = [0.0; 4];
        for (i, (x, y)) in sides.into_iter().enumerate() {
            out[i] = clearance(self.corners[i], x, y);
        }
        out
    }
}

/// How far along the diagonal from a point `x` and `y` in from the screen's corner it takes to get
/// inside a corner of radius `radius`.
fn clearance(radius: f32, x: f32, y: f32) -> f32 {
    let (a, b) = (radius - x, radius - y);
    if a <= 0.0 || b <= 0.0 || a * a + b * b <= radius * radius {
        return 0.0;
    }
    let sum = a + b;
    let root = (sum * sum - 2.0 * (a * a + b * b - radius * radius)).max(0.0);
    ((sum - root.sqrt()) / 2.0).max(0.0)
}

static SCREEN: Mutex<Screen> = Mutex::new(Screen {
    safe_area: Insets::uniform(0.0),
    gestures: Insets::uniform(0.0),
    corners: [0.0; 4],
    cutouts: [Rect::new(0.0, 0.0, 0.0, 0.0); MOST_CUTOUTS],
    cutout_count: 0,
});

/// Pretends the screen is `screen`, for trying a phone's insets on the desktop. A real touch host
/// sets its own.
///
/// ```
/// use aurea::platform::Screen;
///
/// let mut phone = Screen::default();
/// phone.safe_area = aurea::Insets::new(0.0, 44.0, 0.0, 34.0);
/// aurea::platform::simulate_screen(phone);
/// assert_eq!(aurea::platform::screen().safe_area, [0.0, 44.0, 0.0, 34.0]);
/// aurea::platform::simulate_screen(Screen::default());
/// ```
pub fn simulate_screen(screen: Screen) {
    *SCREEN.lock().unwrap_or_else(PoisonError::into_inner) = screen;
}

/// The screen as the host last reported it. All zero on the desktop, unless [`simulate_screen`]
/// set one.
pub fn screen() -> Screen {
    *SCREEN.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(any(target_os = "ios", target_os = "android"))]
pub(crate) fn set(screen: Screen) {
    *SCREEN.lock().unwrap_or_else(PoisonError::into_inner) = screen;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_scale_is_taken_as_one() {
        let screen = Screen::from_pixels(0.0, [10.0, 20.0, 0.0, 0.0], [0.0; 4], [0.0; 4], &[]);
        assert_eq!(screen.safe_area, [10.0, 20.0, 0.0, 0.0]);
        let screen = Screen::from_pixels(f32::NAN, [10.0; 4], [0.0; 4], [0.0; 4], &[]);
        assert_eq!(screen.safe_area, [10.0; 4]);
    }

    #[test]
    fn extra_cutouts_are_dropped_and_a_bad_count_ignored() {
        let values = [1.0; 26];
        let screen = Screen::from_pixels(1.0, [0.0; 4], [0.0; 4], [0.0; 4], &values);
        assert_eq!(screen.cutouts().len(), MOST_CUTOUTS);
    }
}
