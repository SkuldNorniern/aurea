//! The mouse as one finger, through the same state machine the mobile hosts feed.

use std::time::Instant;

use crate::input::touch::{Phase, Touches};
use crate::window::PointerKind;
use crate::{MouseButton, Point, WindowEvent};

/// The finger the mouse is.
const MOUSE: usize = 0;
/// The two fingers of a Ctrl drag.
#[cfg(feature = "gestures")]
const PINCH: [usize; 2] = [1, 2];
/// How far apart the pinch fingers start, each side of the press, in logical pixels.
#[cfg(feature = "gestures")]
const SPREAD: f32 = 40.0;
/// The least a pinch finger gets to the press.
#[cfg(feature = "gestures")]
const CLOSEST: f32 = 4.0;

#[derive(Debug, Default)]
pub(super) struct Input {
    touches: Touches,
    down: bool,
    /// Where a Ctrl press landed, while its two fingers are down.
    #[cfg(feature = "gestures")]
    pinch: Option<Point>,
}

impl Input {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn waiting(&self) -> bool {
        self.touches.waiting()
    }

    pub(super) fn tick(&mut self, now: Instant) -> Vec<WindowEvent> {
        self.touches.tick(now)
    }

    /// The touch events for a mouse event; `None` leaves it as it is, for a pen or a finger.
    /// Moves with no left button held, and the other buttons, make nothing.
    pub(super) fn mouse(&mut self, event: &WindowEvent, now: Instant) -> Option<Vec<WindowEvent>> {
        match event {
            WindowEvent::MouseMove {
                x,
                y,
                buttons,
                pointer: PointerKind::Mouse,
                ..
            } => {
                let held = buttons.contains(MouseButton::Left);
                Some(if self.down && held {
                    self.drag(point(*x, *y), now)
                } else {
                    Vec::new()
                })
            }
            WindowEvent::MouseButton {
                button,
                pressed,
                modifiers,
                x,
                y,
                pointer: PointerKind::Mouse,
                ..
            } => Some(match (button, pressed, self.down) {
                (MouseButton::Left, true, false) => {
                    self.down = true;
                    self.land(point(*x, *y), modifiers.ctrl, now)
                }
                (MouseButton::Left, false, true) => {
                    self.down = false;
                    self.lift(point(*x, *y), now)
                }
                _ => Vec::new(),
            }),
            _ => None,
        }
    }

    fn land(&mut self, at: Point, ctrl: bool, now: Instant) -> Vec<WindowEvent> {
        #[cfg(feature = "gestures")]
        if ctrl {
            self.pinch = Some(at);
            let [a, b] = fingers(at, at);
            let mut out = self.touches.touch(Phase::Down, PINCH[0], a, false, now);
            out.extend(self.touches.touch(Phase::Down, PINCH[1], b, false, now));
            return out;
        }
        let _ = ctrl;
        self.touches.touch(Phase::Down, MOUSE, at, false, now)
    }

    fn drag(&mut self, at: Point, now: Instant) -> Vec<WindowEvent> {
        #[cfg(feature = "gestures")]
        if let Some(anchor) = self.pinch {
            let [a, b] = fingers(anchor, at);
            let mut out = self.touches.touch(Phase::Move, PINCH[0], a, false, now);
            out.extend(self.touches.touch(Phase::Move, PINCH[1], b, false, now));
            return out;
        }
        self.touches.touch(Phase::Move, MOUSE, at, false, now)
    }

    fn lift(&mut self, at: Point, now: Instant) -> Vec<WindowEvent> {
        #[cfg(feature = "gestures")]
        if let Some(anchor) = self.pinch.take() {
            let [a, b] = fingers(anchor, at);
            let mut out = self.touches.touch(Phase::Up, PINCH[0], a, false, now);
            out.extend(self.touches.touch(Phase::Up, PINCH[1], b, false, now));
            return out;
        }
        self.touches.touch(Phase::Up, MOUSE, at, false, now)
    }
}

#[allow(clippy::cast_possible_truncation)] // logical pixels fit an f32
fn point(x: f64, y: f64) -> Point {
    Point::new(x as f32, y as f32)
}

/// Two fingers either side of `anchor`, the pointer `at` pulling them: dragging out spreads them,
/// sideways turns them, and the middle between them stays on the press.
#[cfg(feature = "gestures")]
fn fingers(anchor: Point, at: Point) -> [Point; 2] {
    let (mut x, mut y) = (at.x - anchor.x + SPREAD, at.y - anchor.y);
    let length = x.hypot(y);
    if length < CLOSEST {
        (x, y) = (CLOSEST, 0.0);
    }
    [
        Point::new(anchor.x + x, anchor.y + y),
        Point::new(anchor.x - x, anchor.y - y),
    ]
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::Modifiers;
    use crate::window::MouseButtons;

    fn button(button: MouseButton, pressed: bool, x: f64, y: f64, ctrl: bool) -> WindowEvent {
        WindowEvent::MouseButton {
            button,
            pressed,
            modifiers: Modifiers {
                ctrl,
                ..Modifiers::default()
            },
            x,
            y,
            click_count: 1,
            time: Duration::default(),
            pointer: PointerKind::Mouse,
        }
    }

    fn moved(x: f64, y: f64, left: bool, pointer: PointerKind) -> WindowEvent {
        WindowEvent::MouseMove {
            x,
            y,
            buttons: MouseButtons::from_bits(u32::from(left)),
            modifiers: Modifiers::default(),
            time: Duration::default(),
            pointer,
        }
    }

    fn feed(input: &mut Input, event: &WindowEvent, now: Instant) -> Vec<WindowEvent> {
        input.mouse(event, now).expect("a mouse event")
    }

    #[test]
    fn a_mouse_drag_is_a_finger_and_the_air_is_no_hover() {
        let mut input = Input::new();
        let now = Instant::now();
        assert!(
            feed(&mut input, &moved(5.0, 5.0, false, PointerKind::Mouse), now).is_empty(),
            "no hover"
        );
        assert!(
            feed(
                &mut input,
                &button(MouseButton::Left, true, 10.0, 10.0, false),
                now
            )
            .is_empty(),
            "a finger waits to be told apart"
        );
        let drag = feed(
            &mut input,
            &moved(60.0, 10.0, true, PointerKind::Mouse),
            now,
        );
        assert!(!drag.is_empty());
        for event in &drag {
            match event {
                WindowEvent::MouseMove { pointer, .. }
                | WindowEvent::MouseButton { pointer, .. } => {
                    assert_eq!(*pointer, PointerKind::Touch);
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        assert!(
            drag.iter()
                .any(|e| matches!(e, WindowEvent::MouseButton { pressed: true, .. }))
        );
        let lift = feed(
            &mut input,
            &button(MouseButton::Left, false, 60.0, 10.0, false),
            now,
        );
        assert!(
            lift.iter()
                .any(|e| matches!(e, WindowEvent::MouseButton { pressed: false, .. }))
        );
        assert!(
            lift.iter().any(|e| matches!(e, WindowEvent::MouseExited)),
            "nothing is hot after a lift"
        );
    }

    #[test]
    fn other_buttons_make_nothing_and_pens_and_fingers_pass() {
        let mut input = Input::new();
        let now = Instant::now();
        assert!(
            feed(
                &mut input,
                &button(MouseButton::Right, true, 1.0, 1.0, false),
                now
            )
            .is_empty()
        );
        assert!(
            feed(
                &mut input,
                &button(MouseButton::Middle, false, 1.0, 1.0, false),
                now
            )
            .is_empty()
        );
        assert!(
            input
                .mouse(&moved(1.0, 1.0, false, PointerKind::Pen), now)
                .is_none()
        );
        assert!(
            input
                .mouse(&moved(1.0, 1.0, true, PointerKind::Touch), now)
                .is_none()
        );
        assert!(input.mouse(&WindowEvent::Focused, now).is_none());
    }

    #[cfg(feature = "gestures")]
    #[test]
    fn a_ctrl_drag_pinches_around_the_press() {
        let mut input = Input::new();
        let now = Instant::now();
        feed(
            &mut input,
            &button(MouseButton::Left, true, 100.0, 100.0, true),
            now,
        );
        let mut events = Vec::new();
        for x in [110.0, 140.0, 180.0] {
            events.extend(feed(
                &mut input,
                &moved(x, 100.0, true, PointerKind::Mouse),
                now,
            ));
        }
        let zoomed: f64 = events
            .iter()
            .filter_map(|e| match e {
                WindowEvent::Magnify { factor, .. } => Some(factor.ln()),
                _ => None,
            })
            .sum();
        assert!(zoomed > 0.0, "dragging out zooms in: {events:?}");
        feed(
            &mut input,
            &button(MouseButton::Left, false, 180.0, 100.0, true),
            now,
        );
        assert!(input.pinch.is_none());
    }
}
