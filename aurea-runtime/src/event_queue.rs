//! Holds a window's native events until the UI loop takes them.

use aurea_foundation::{ScrollEvent, ScrollPhase, WindowEvent};
use std::mem::{discriminant, take};
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A window's pending native events. The platform layer pushes, and the UI loop takes them with
/// [`EventQueue::pop_all`]. Locks internally, so a shared reference is enough.
///
/// ```
/// use aurea_foundation::WindowEvent;
/// use aurea_runtime::EventQueue;
///
/// let queue = EventQueue::new();
/// queue.push(WindowEvent::RawMouseMotion { delta_x: 1.0, delta_y: 0.0 });
/// queue.push(WindowEvent::RawMouseMotion { delta_x: 2.0, delta_y: -1.0 });
/// // Raw motion adds up, so the loop gets one event.
/// let events = queue.pop_all();
/// assert_eq!(events.len(), 1);
/// ```
pub struct EventQueue {
    events: Mutex<Vec<WindowEvent>>,
    pen_batch_size: AtomicUsize,
    /// Last mouse position. Wheel events carry none, so scrolls take it from here.
    pointer: Mutex<(f64, f64)>,
}

impl EventQueue {
    /// Creates an empty queue.
    pub fn new() -> Self {
        Self {
            events: Mutex::new(Vec::new()),
            pen_batch_size: AtomicUsize::new(0),
            pointer: Mutex::new((0.0, 0.0)),
        }
    }

    /// Turns pen batching on (up to 64 readings per batch) or off. Events already queued are
    /// unchanged. Off by default.
    ///
    /// ```
    /// use aurea_runtime::EventQueue;
    ///
    /// let queue = EventQueue::new();
    /// queue.set_pen_batching(true);
    /// assert_eq!(queue.pen_batch_size(), 64);
    /// queue.set_pen_batching(false);
    /// assert_eq!(queue.pen_batch_size(), 0);
    /// ```
    pub fn set_pen_batching(&self, enabled: bool) {
        self.set_pen_batch_size(if enabled { 64 } else { 0 });
    }

    /// Max readings per new pen batch, capped at 256. Zero queues each reading as a `Pen`
    /// event. A partial batch waits in the queue until the next `pop_all`.
    ///
    /// ```
    /// use aurea_runtime::EventQueue;
    ///
    /// let queue = EventQueue::new();
    /// queue.set_pen_batch_size(1000);
    /// assert_eq!(queue.pen_batch_size(), 256);
    /// ```
    pub fn set_pen_batch_size(&self, size: usize) {
        self.pen_batch_size.store(size.min(256), Ordering::Release);
    }

    /// Current batch limit. Zero means individual pen events.
    pub fn pen_batch_size(&self) -> usize {
        self.pen_batch_size.load(Ordering::Acquire)
    }

    /// Queues `event`. Some events merge into one already queued, so a busy stream stays short:
    /// mouse moves keep the newest position, raw motion and scrolls add up, and resizes and moves
    /// keep the latest. A scroll takes its position from the last mouse event.
    pub fn push(&self, mut event: WindowEvent) {
        let mut events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        match &mut event {
            WindowEvent::MouseMove { x, y, .. } | WindowEvent::MouseButton { x, y, .. } => {
                *self.pointer.lock().unwrap_or_else(PoisonError::into_inner) = (*x, *y);
            }
            WindowEvent::Scroll(scroll) => {
                (scroll.x, scroll.y) = *self.pointer.lock().unwrap_or_else(PoisonError::into_inner)
            }
            _ => {}
        }
        let pen_batch_size = self.pen_batch_size();
        if pen_batch_size > 0
            && let WindowEvent::Pen(sample) = event
        {
            if let Some(WindowEvent::PenBatch(samples)) = events.last_mut()
                && samples.len() < pen_batch_size
            {
                samples.push(sample);
            } else {
                events.push(WindowEvent::PenBatch(vec![sample]));
            }
            return;
        }
        match &event {
            WindowEvent::MouseMove { .. } => {
                if let Some(last) = trailing_motion(&mut events)
                    .find(|e| discriminant(&**e) == discriminant(&event))
                {
                    *last = event;
                    return;
                }
            }
            WindowEvent::RawMouseMotion { delta_x, delta_y } => {
                if let Some(WindowEvent::RawMouseMotion {
                    delta_x: last_x,
                    delta_y: last_y,
                }) = trailing_motion(&mut events)
                    .find(|e| matches!(e, WindowEvent::RawMouseMotion { .. }))
                {
                    *last_x += delta_x;
                    *last_y += delta_y;
                    return;
                }
            }
            WindowEvent::Scroll(scroll) => {
                if let Some(WindowEvent::Scroll(last)) = events.last_mut()
                    && merges(last, scroll)
                {
                    last.delta_x += scroll.delta_x;
                    last.delta_y += scroll.delta_y;
                    last.clicks = match (last.clicks, scroll.clicks) {
                        (Some((ax, ay)), Some((bx, by))) => Some((ax + bx, ay + by)),
                        (a, b) => a.or(b),
                    };
                    return;
                }
            }
            WindowEvent::Resized { .. } | WindowEvent::Moved { .. } => {
                if let Some(last) = events
                    .iter_mut()
                    .rev()
                    .take_while(|e| {
                        matches!(e, WindowEvent::Resized { .. } | WindowEvent::Moved { .. })
                    })
                    .find(|e| discriminant(&**e) == discriminant(&event))
                {
                    *last = event;
                    return;
                }
            }
            _ => {}
        }
        events.push(event);
    }

    /// Takes every queued event, leaving the queue empty.
    pub fn pop_all(&self) -> Vec<WindowEvent> {
        let mut events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        take(&mut *events)
    }
}

fn trailing_motion(events: &mut [WindowEvent]) -> impl Iterator<Item = &mut WindowEvent> {
    events.iter_mut().rev().take_while(|e| {
        matches!(
            e,
            WindowEvent::MouseMove { .. } | WindowEvent::RawMouseMotion { .. }
        )
    })
}

impl Default for EventQueue {
    fn default() -> Self {
        Self::new()
    }
}

/// Two scrolls add up when source, phase, modifiers and inversion match, and the phase is one
/// inside a gesture (`Discrete`, `Moved` or `Momentum`). Gesture start and end stay their own
/// events.
fn merges(last: &ScrollEvent, next: &ScrollEvent) -> bool {
    last.source == next.source
        && last.phase == next.phase
        && last.modifiers == next.modifiers
        && last.inverted == next.inverted
        && matches!(
            next.phase,
            ScrollPhase::Discrete | ScrollPhase::Moved | ScrollPhase::Momentum
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use aurea_foundation::{Modifiers, MouseButtons, PointerKind};
    use aurea_foundation::{PenPhase, PenSample, ScrollSource};
    use std::time::Duration;

    fn scroll(phase: ScrollPhase, dy: f64) -> WindowEvent {
        WindowEvent::Scroll(ScrollEvent {
            delta_y: dy,
            phase,
            source: ScrollSource::Trackpad,
            ..ScrollEvent::wheel(0.0, 0.0, 0.0, Modifiers::default())
        })
    }

    fn scroll_deltas(events: &[WindowEvent]) -> Vec<(ScrollPhase, f64)> {
        events
            .iter()
            .filter_map(|e| match e {
                WindowEvent::Scroll(s) => Some((s.phase, s.delta_y)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn scrolls_add_up_inside_a_step_but_keep_the_gesture_edges() {
        let queue = EventQueue::new();
        for event in [
            scroll(ScrollPhase::Began, 1.0),
            scroll(ScrollPhase::Moved, 2.0),
            scroll(ScrollPhase::Moved, 3.0),
            scroll(ScrollPhase::Ended, 0.0),
            scroll(ScrollPhase::Momentum, 4.0),
            scroll(ScrollPhase::Momentum, 5.0),
            scroll(ScrollPhase::MomentumEnded, 0.0),
        ] {
            queue.push(event);
        }
        assert_eq!(
            scroll_deltas(&queue.pop_all()),
            [
                (ScrollPhase::Began, 1.0),
                (ScrollPhase::Moved, 5.0),
                (ScrollPhase::Ended, 0.0),
                (ScrollPhase::Momentum, 9.0),
                (ScrollPhase::MomentumEnded, 0.0),
            ]
        );
    }

    #[test]
    fn wheel_clicks_add_up_with_their_pixels() {
        let queue = EventQueue::new();
        queue.push(WindowEvent::Scroll(ScrollEvent::wheel(
            0.0,
            1.0,
            16.0,
            Modifiers::default(),
        )));
        queue.push(WindowEvent::Scroll(ScrollEvent::wheel(
            0.5,
            1.0,
            16.0,
            Modifiers::default(),
        )));
        let out = queue.pop_all();
        assert_eq!(out.len(), 1);
        let WindowEvent::Scroll(s) = &out[0] else {
            panic!("a scroll");
        };
        assert_eq!(
            (s.delta_x, s.delta_y, s.clicks),
            (8.0, 32.0, Some((0.5, 2.0)))
        );
    }

    #[test]
    fn pen_batch_limit_changes_without_waiting_for_a_full_batch() {
        let queue = EventQueue::new();
        assert_eq!(queue.pen_batch_size(), 0);
        queue.set_pen_batch_size(3);
        for i in 0..8 {
            queue.push(WindowEvent::Pen(PenSample {
                x: f64::from(i),
                ..PenSample::default()
            }));
        }
        let events = queue.pop_all();
        assert_eq!(
            events
                .iter()
                .map(|e| e.pen_samples().len())
                .collect::<Vec<_>>(),
            [3, 3, 2]
        );
        assert_eq!(
            events
                .iter()
                .flat_map(WindowEvent::pen_samples)
                .map(|s| s.x)
                .collect::<Vec<_>>(),
            (0..8).map(f64::from).collect::<Vec<_>>()
        );
    }

    #[test]
    fn changing_pen_batch_size_preserves_queued_readings() {
        let queue = EventQueue::new();
        queue.set_pen_batch_size(usize::MAX);
        assert_eq!(queue.pen_batch_size(), 256);
        queue.push(WindowEvent::Pen(PenSample::default()));
        queue.set_pen_batch_size(0);
        queue.push(WindowEvent::Pen(PenSample::default()));
        let events = queue.pop_all();
        assert!(matches!(&events[0], WindowEvent::PenBatch(samples) if samples.len() == 1));
        assert!(matches!(&events[1], WindowEvent::Pen(_)));
        queue.set_pen_batching(true);
        assert_eq!(queue.pen_batch_size(), 64);
    }

    #[test]
    fn pen_batches_preserve_every_reading_and_stop_at_input_boundaries() {
        let queue = EventQueue::new();
        queue.set_pen_batching(true);
        let samples: Vec<_> = (0..130u32)
            .map(|i| PenSample {
                x: f64::from(i) * 0.25,
                pressure: i as f32 / 130.0,
                time: Duration::from_micros(u64::from(i)),
                phase: if i == 0 {
                    PenPhase::Down
                } else if i == 129 {
                    PenPhase::Up
                } else {
                    PenPhase::Move
                },
                ..PenSample::default()
            })
            .collect();
        for sample in &samples[..65] {
            queue.push(WindowEvent::Pen(*sample));
        }
        queue.push(WindowEvent::Focused);
        for sample in &samples[65..] {
            queue.push(WindowEvent::Pen(*sample));
        }
        let events = queue.pop_all();
        assert_eq!(
            events
                .iter()
                .map(|e| e.pen_samples().len())
                .collect::<Vec<_>>(),
            [64, 1, 0, 64, 1]
        );
        assert!(matches!(events[2], WindowEvent::Focused));
        let got: Vec<_> = events
            .iter()
            .flat_map(|e| e.pen_samples().iter().copied())
            .collect();
        assert_eq!(got, samples);
        queue.set_pen_batching(false);
        queue.push(WindowEvent::Pen(samples[0]));
        queue.push(WindowEvent::Pen(samples[1]));
        assert!(
            queue
                .pop_all()
                .iter()
                .all(|e| matches!(e, WindowEvent::Pen(_)))
        );
    }

    fn wheel(clicks: f64, modifiers: Modifiers) -> WindowEvent {
        WindowEvent::Scroll(ScrollEvent::wheel(0.0, clicks, 1.0, modifiers))
    }

    #[test]
    fn wheel_takes_the_last_pointer_position() {
        let q = EventQueue::new();
        q.push(WindowEvent::MouseMove {
            x: 12.0,
            y: 34.0,
            buttons: MouseButtons::default(),
            modifiers: Modifiers::new(),
            time: Duration::ZERO,
            pointer: PointerKind::default(),
        });
        q.push(wheel(1.0, Modifiers::new()));
        let events = q.pop_all();
        assert!(matches!(
            events[1],
            WindowEvent::Scroll(ScrollEvent { x, y, .. }) if (x, y) == (12.0, 34.0)
        ));
    }

    #[test]
    fn wheel_deltas_accumulate() {
        let q = EventQueue::new();
        q.push(wheel(3.0, Modifiers::new()));
        q.push(wheel(4.0, Modifiers::new()));
        q.push(wheel(5.0, Modifiers::new()));

        let events = q.pop_all();
        assert_eq!(events.len(), 1);
        match events[0] {
            WindowEvent::Scroll(ScrollEvent { delta_y, .. }) => {
                assert!((delta_y - 12.0).abs() < 1e-9)
            }
            ref other => panic!("expected Scroll, got {other:?}"),
        }
    }

    #[test]
    fn wheel_with_different_modifiers_is_not_merged() {
        let q = EventQueue::new();
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::new()
        };
        q.push(wheel(3.0, Modifiers::new()));
        q.push(wheel(4.0, ctrl));

        assert_eq!(q.pop_all().len(), 2);
    }

    fn motion(x: f64) -> WindowEvent {
        WindowEvent::MouseMove {
            x,
            y: 0.0,
            buttons: MouseButtons::default(),
            modifiers: Modifiers::new(),
            time: Default::default(),
            pointer: PointerKind::Mouse,
        }
    }

    fn raw(dx: f64) -> WindowEvent {
        WindowEvent::RawMouseMotion {
            delta_x: dx,
            delta_y: 0.0,
        }
    }

    #[test]
    fn alternating_moves_and_raw_motion_still_merge() {
        let q = EventQueue::new();
        for i in 0..1000 {
            q.push(motion(f64::from(i)));
            q.push(raw(1.0));
        }

        let events = q.pop_all();
        assert_eq!(events.len(), 2, "{events:?}");
        assert!(matches!(events[0], WindowEvent::MouseMove { x, .. } if x == 999.0));
        assert!(
            matches!(events[1], WindowEvent::RawMouseMotion { delta_x, .. } if delta_x == 1000.0)
        );
    }

    #[test]
    fn motion_does_not_merge_past_other_events() {
        let q = EventQueue::new();
        q.push(motion(1.0));
        q.push(WindowEvent::Focused);
        q.push(motion(2.0));
        q.push(raw(1.0));
        q.push(motion(3.0));

        let events = q.pop_all();
        assert_eq!(events.len(), 4, "{events:?}");
        assert!(matches!(events[0], WindowEvent::MouseMove { x, .. } if x == 1.0));
        assert!(matches!(events[2], WindowEvent::MouseMove { x, .. } if x == 3.0));
    }

    fn drag_left_edge(q: &EventQueue, steps: i32) {
        for step in 0..steps {
            q.push(WindowEvent::Moved { x: -step, y: 0 });
            let width = 800 + step.cast_unsigned();
            q.push(WindowEvent::Resized {
                width,
                height: 600,
                scale: 2.0,
                canvas_width: width * 2,
                canvas_height: 1200,
            });
        }
    }

    #[test]
    fn a_live_resize_leaves_the_latest_size_and_position() {
        let q = EventQueue::new();
        drag_left_edge(&q, 500);
        q.push(WindowEvent::Focused);
        q.push(WindowEvent::Resized {
            width: 1,
            height: 1,
            scale: 1.0,
            canvas_width: 1,
            canvas_height: 1,
        });

        let events = q.pop_all();
        assert_eq!(events.len(), 4, "{events:?}");
        assert!(matches!(events[0], WindowEvent::Moved { x: -499, .. }));
        assert!(matches!(
            events[1],
            WindowEvent::Resized {
                width: 1299,
                height: 600,
                canvas_width: 2598,
                ..
            }
        ));
        assert!(matches!(events[2], WindowEvent::Focused));
        assert!(matches!(events[3], WindowEvent::Resized { width: 1, .. }));
    }

    #[test]
    fn raw_motion_deltas_accumulate() {
        let q = EventQueue::new();
        q.push(WindowEvent::RawMouseMotion {
            delta_x: 1.0,
            delta_y: -2.0,
        });
        q.push(WindowEvent::RawMouseMotion {
            delta_x: 4.0,
            delta_y: 2.0,
        });

        let events = q.pop_all();
        assert_eq!(events.len(), 1);
        match events[0] {
            WindowEvent::RawMouseMotion { delta_x, delta_y } => {
                assert!((delta_x - 5.0).abs() < 1e-9);
                assert!(delta_y.abs() < 1e-9);
            }
            ref other => panic!("expected RawMouseMotion, got {other:?}"),
        }
    }

    #[test]
    fn mouse_move_keeps_newest_position() {
        let q = EventQueue::new();
        q.push(WindowEvent::MouseMove {
            x: 1.0,
            y: 1.0,
            buttons: MouseButtons::default(),
            modifiers: Modifiers::default(),
            time: Default::default(),
            pointer: PointerKind::Mouse,
        });
        q.push(WindowEvent::MouseMove {
            x: 9.0,
            y: 7.0,
            buttons: MouseButtons::default(),
            modifiers: Modifiers::default(),
            time: Default::default(),
            pointer: PointerKind::Mouse,
        });

        let events = q.pop_all();
        assert_eq!(events.len(), 1);
        match events[0] {
            WindowEvent::MouseMove { x, y, .. } => {
                assert!((x - 9.0).abs() < 1e-9 && (y - 7.0).abs() < 1e-9);
            }
            ref other => panic!("expected MouseMove, got {other:?}"),
        }
    }
}
