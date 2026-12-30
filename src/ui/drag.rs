//! Typed drag and drop between widgets: a source starts a drag with a payload, a target of that
//! payload's type accepts it and gets it on release. They can be in different windows of the app.

mod across;

use std::any::Any;
use std::fmt;
use std::rc::{Rc, Weak};

use crate::AureaResult;
use crate::CursorIcon;
use crate::render::{Point, Rect};
use crate::ui::component::card;
use crate::ui::frame::Ui;
use crate::ui::paint::{Component, Label};
use crate::ui::state::{Key, WidgetId};
use across::{Handle, Link, Note};

/// How a drag that began on a part ended, from [`Ui::drag_ended`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DragEnd {
    /// A target took the payload.
    Dropped,
    /// Nothing took it: let go elsewhere, Escape, or the window lost focus. The source restores.
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Live,
    /// Let go at the point; targets may take the payload this frame.
    Released(Point),
    Cancelled,
    /// Let go over another window, which has not said yet whether it took it.
    Handed,
}

/// The app's window a drag that began in this one is over.
#[derive(Clone, Copy, Debug)]
struct Away {
    window: Handle,
    at: Point,
    accepted: bool,
}

#[derive(Debug)]
enum Place<Id> {
    Home {
        source: Key<Id>,
        away: Option<Away>,
    },
    /// It began in the window `home`, whose pointer is `at` here. `told` is the answer it has.
    Guest {
        home: Handle,
        at: Point,
        told: bool,
        lent: Weak<dyn Any>,
    },
}

struct Session<Id> {
    /// The window it began in owns it until it is let go. A guest holds it only while it draws a
    /// frame, so whoever takes the drop has the only one.
    payload: Option<Rc<dyn Any>>,
    place: Place<Id>,
    phase: Phase,
    taken: bool,
    accepted: bool,
    label: String,
}

/// The drag in progress, and how the last one ended.
pub(crate) struct Drag<Id> {
    session: Option<Session<Id>>,
    /// How a drag ended, kept for the frame after.
    ended: Option<(Key<Id>, DragEnd)>,
    link: Link,
}

impl<Id> fmt::Debug for Drag<Id> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Drag")
            .field("live", &self.session.is_some())
            .finish()
    }
}

impl<Id> Default for Drag<Id> {
    fn default() -> Self {
        Self {
            session: None,
            ended: None,
            link: Link::default(),
        }
    }
}

impl<Id: WidgetId> Drag<Id> {
    /// The drag that began in this window, with the other one it is over.
    fn home(&self) -> Option<(&Session<Id>, Option<Away>)> {
        let session = self.session.as_ref()?;
        match session.place {
            Place::Home { away, .. } => Some((session, away)),
            Place::Guest { .. } => None,
        }
    }

    pub(crate) fn live(&self) -> bool {
        self.home()
            .is_some_and(|(session, _)| session.phase == Phase::Live)
    }

    pub(crate) fn begin_frame(&mut self) {
        // let go last frame, and no window was synced to say what it was over
        if let Some((session, _)) = self.home()
            && matches!(session.phase, Phase::Released(_))
        {
            self.end(DragEnd::Cancelled);
        }
        if let Some(session) = &mut self.session {
            session.accepted = false;
        }
        for note in self.link.take() {
            self.hear(note);
        }
        self.borrow_payload();
    }

    /// Holds a guest's payload for this frame. The drag is gone if its window is.
    fn borrow_payload(&mut self) {
        if let Some(session) = &mut self.session
            && let Place::Guest { lent, .. } = &session.place
            && session.payload.is_none()
        {
            session.payload = lent.upgrade();
            if session.payload.is_none() {
                self.session = None;
            }
        }
    }

    fn hear(&mut self, note: Note) {
        match (note, &mut self.session) {
            (
                Note::Over {
                    payload,
                    label,
                    at,
                    home,
                },
                None,
            ) => {
                self.session = Some(Session {
                    payload: None,
                    place: Place::Guest {
                        home,
                        at,
                        told: false,
                        lent: payload,
                    },
                    phase: Phase::Live,
                    taken: false,
                    accepted: false,
                    label,
                });
            }
            (Note::Over { label, at: to, .. }, Some(session)) => {
                if let Place::Guest { at, .. } = &mut session.place {
                    *at = to;
                    session.label = label;
                }
            }
            (Note::Left, Some(session)) => {
                if matches!(session.place, Place::Guest { .. }) {
                    self.session = None;
                }
            }
            (Note::LetGo(at, payload), Some(session)) => {
                if matches!(session.place, Place::Guest { .. }) {
                    session.payload = Some(payload);
                    session.phase = Phase::Released(at);
                }
            }
            (Note::Answer(answer), Some(session)) => {
                if let Place::Home {
                    away: Some(away), ..
                } = &mut session.place
                {
                    away.accepted = answer;
                }
            }
            (Note::Ended(end), Some(session)) => {
                if session.phase == Phase::Handed {
                    self.end(end);
                }
            }
            (_, None) => {}
        }
    }

    /// Ends a drag that began here.
    fn end(&mut self, end: DragEnd) {
        if let Some(Session {
            place: Place::Home { source, .. },
            ..
        }) = self.session.take()
        {
            self.ended = Some((source, end));
        }
    }

    pub(crate) fn release(&mut self, at: Point) {
        if self.live()
            && let Some(session) = &mut self.session
        {
            session.phase = Phase::Released(at);
        }
    }

    pub(crate) fn cancel(&mut self) {
        if let Some((session, _)) = self.home()
            && session.phase != Phase::Handed
            && let Some(session) = &mut self.session
        {
            session.phase = Phase::Cancelled;
        }
    }

    /// Whether the pointer shows a drop: `Some(accepted)` while a drag of this window is live.
    pub(crate) fn accepted(&self) -> Option<bool> {
        self.home()
            .filter(|(session, _)| session.phase == Phase::Live)
            .map(|(session, away)| away.map_or(session.accepted, |away| away.accepted))
    }

    /// Where the live drag is in this window, `pointer` being the window's own: nowhere while it
    /// is over another.
    fn point(&self, pointer: Option<Point>) -> Option<Point> {
        let session = self.session.as_ref()?;
        if session.phase != Phase::Live {
            return None;
        }
        match session.place {
            Place::Home { away: None, .. } => pointer,
            Place::Home { .. } => None,
            Place::Guest { at, .. } => Some(at),
        }
    }

    /// Ends a drag that was let go or cancelled, and forgets the end before it. Whether anything
    /// ended.
    pub(crate) fn finish_frame(&mut self) -> bool {
        self.ended = None;
        let linked = self.link.window.is_some();
        let Some(session) = &mut self.session else {
            return false;
        };
        let end = if session.taken {
            DragEnd::Dropped
        } else {
            DragEnd::Cancelled
        };
        match (&mut session.place, session.phase) {
            (Place::Guest { home, told, .. }, Phase::Live) => {
                session.payload = None;
                if *told != session.accepted {
                    *told = session.accepted;
                    across::send(*home, Note::Answer(session.accepted));
                }
                false
            }
            (Place::Guest { home, .. }, _) => {
                across::send(*home, Note::Ended(end));
                self.session = None;
                true
            }
            (Place::Home { .. }, Phase::Live | Phase::Handed) => false,
            // another window may be under the pointer: `carry` finds out
            (Place::Home { .. }, Phase::Released(_)) if linked && !session.taken => false,
            (Place::Home { away, .. }, _) => {
                if let Some(away) = away {
                    across::send(away.window, Note::Left);
                }
                self.end(end);
                true
            }
        }
    }

    /// Takes part in drags between windows from here on, as `window`.
    pub(crate) fn join(&mut self, window: Handle) {
        self.link.join(window);
    }

    /// Whether a drag of this window needs to know what is under the pointer.
    pub(crate) fn is_carried(&self) -> bool {
        self.home().is_some()
    }

    /// Tells the window `under` the pointer, at a place in it, of this window's drag, and the one
    /// it left. Whether the drag ended.
    pub(crate) fn carry(&mut self, under: Option<(Handle, Point)>) -> bool {
        let own = self.link.window;
        let Some(session) = &mut self.session else {
            return false;
        };
        let Place::Home { away, .. } = &mut session.place else {
            return false;
        };
        let was = *away;
        if session.phase == Phase::Handed {
            let waiting = was.is_some_and(|away| across::is_open(away.window));
            if !waiting {
                self.end(DragEnd::Cancelled);
            }
            return !waiting;
        }
        *away = under
            .filter(|(window, _)| Some(*window) != own && across::is_open(*window))
            .map(|(window, at)| Away {
                window,
                at,
                accepted: was.is_some_and(|was| was.window == window && was.accepted),
            });
        if let Some(was) = was
            && away.is_none_or(|away| away.window != was.window)
        {
            across::send(was.window, Note::Left);
        }
        let let_go = matches!(session.phase, Phase::Released(_));
        let (Some(away), Some(home)) = (*away, own) else {
            if let_go {
                self.end(DragEnd::Cancelled);
            }
            return let_go;
        };
        let moved = was.is_none_or(|was| was.window != away.window || was.at != away.at);
        if moved && let Some(payload) = &session.payload {
            across::send(
                away.window,
                Note::Over {
                    payload: Rc::downgrade(payload),
                    label: session.label.clone(),
                    at: away.at,
                    home,
                },
            );
        }
        if let_go {
            session.phase = Phase::Handed;
            if let Some(payload) = session.payload.take() {
                across::send(away.window, Note::LetGo(away.at, payload));
            }
        }
        false
    }
}

impl<Id: WidgetId> Ui<'_, Id> {
    /// Starts dragging `payload` from that part, once the press on it is held. Call it where
    /// [`Ui::press_drag`] returns `Drag`. Does nothing while another drag is going,
    /// or was let go over another window that has not said yet whether it took it. Returns whether
    /// it started.
    ///
    /// A target in another of the app's windows can take it too, where both windows call
    /// [`UiState::sync_window`](crate::ui::UiState::sync_window) after each frame, as
    /// [`app::run`](crate::app::run) does. Not on Wayland, where a window can not tell what is
    /// under the pointer outside it.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{PressDrag, Sense, Ui};
    /// # fn f(ui: &mut Ui<'_, u8>) {
    /// let row = aurea::Rect::new(0.0, 0.0, 200.0, 24.0);
    /// let input = ui.interact(1, 0, row, Sense::Click, true);
    /// if let Some(PressDrag::Drag(_)) = ui.press_drag(1, 0, input, None) {
    ///     ui.start_drag(1, 0, 7_usize);
    ///     ui.drag_label("Row 7");
    /// }
    /// # }
    /// ```
    pub fn start_drag<T: Any>(&mut self, id: Id, part: u16, payload: T) -> bool {
        let key = Key::new(id, part);
        if self.state.drag.session.is_some() || self.state.active != Some(key) {
            return false;
        }
        self.state.drag.session = Some(Session {
            payload: Some(Rc::new(payload)),
            place: Place::Home {
                source: key,
                away: None,
            },
            phase: Phase::Live,
            taken: false,
            accepted: false,
            label: String::new(),
        });
        self.state.changed = true;
        true
    }

    /// A label the library draws as a chip by the pointer while the drag is live. Without one
    /// nothing is drawn: read [`Self::drag_payload`] and [`Self::drag_point`] to draw your own.
    /// Does nothing without a drag going, so call it after [`Self::start_drag`].
    pub fn drag_label(&mut self, text: &str) {
        if let Some(session) = &mut self.state.drag.session
            && session.label != text
        {
            session.label.clear();
            session.label.push_str(text);
        }
    }

    /// Whether a drag that began on that part is going and the pointer still holds it.
    pub fn is_dragging(&self, id: Id, part: u16) -> bool {
        let key = Key::new(id, part);
        self.state.drag.session.as_ref().is_some_and(|session| {
            session.phase == Phase::Live
                && matches!(session.place, Place::Home { source, .. } if source == key)
        })
    }

    /// See [`is_dragging`](Self::is_dragging).
    #[deprecated(since = "0.2.0", note = "use `is_dragging`")]
    pub fn dragging(&self, id: Id, part: u16) -> bool {
        self.is_dragging(id, part)
    }

    /// The payload of the drag going, when it is a `T`.
    pub fn drag_payload<T: Any>(&self) -> Option<&T> {
        let session = self.state.drag.session.as_ref()?;
        if session.phase != Phase::Live {
            return None;
        }
        session.payload.as_ref()?.downcast_ref()
    }

    /// Where the drag going is in this window, also one that began in another of the app's windows,
    /// which leaves [`Self::pointer`] alone. `None` while it is over another window.
    pub fn drag_point(&self) -> Option<Point> {
        self.state.drag.point(self.pointer())
    }

    /// The payload of the drag going, when it is a `T` and the pointer is over `rect`: what a
    /// target asks to know whether it could take the drop. Answer with [`Self::accept_drop`].
    pub fn drag_over<T: Any>(&self, rect: Rect) -> Option<&T> {
        if !rect.contains(self.drag_point()?) {
            return None;
        }
        self.drag_payload()
    }

    /// Says `rect` takes what is over it: it gets the accent outline and the pointer shows a
    /// move. Only counts with the pointer inside `rect`. Drops that nothing accepts show a
    /// not-allowed pointer. Draws on top, so call it after the target's own drawing.
    pub fn accept_drop(&mut self, rect: Rect) -> AureaResult<()> {
        if !self.drag_point().is_some_and(|at| rect.contains(at)) {
            return Ok(());
        }
        let Some(session) = &mut self.state.drag.session else {
            return Ok(());
        };
        session.accepted = true;
        let accent = self.theme.palette.accent;
        self.border(
            rect,
            self.theme.radius,
            self.theme.border_width.max(2.0),
            accent,
        )
    }

    /// The payload, when the drag was let go over `rect` and is a `T`. Hands it out once; a
    /// target calls this only for a drop it accepts. A drag nobody takes ends
    /// [`DragEnd::Cancelled`].
    #[must_use = "the payload is handed out once"]
    pub fn take_drop<T: Any>(&mut self, rect: Rect) -> Option<T> {
        let session = self.state.drag.session.as_mut()?;
        let Phase::Released(at) = session.phase else {
            return None;
        };
        let elsewhere = matches!(session.place, Place::Home { away: Some(_), .. });
        if elsewhere || !rect.contains(at) {
            return None;
        }
        let payload = match session.payload.take()?.downcast().map(Rc::try_unwrap) {
            Ok(Ok(payload)) => payload,
            Ok(Err(shared)) => {
                session.payload = Some(shared);
                return None;
            }
            Err(other) => {
                session.payload = Some(other);
                return None;
            }
        };
        session.taken = true;
        Some(payload)
    }

    /// How a drag that began on that part ended, on the frame after it did: the source puts back
    /// what it lifted on [`DragEnd::Cancelled`].
    pub fn drag_ended(&self, id: Id, part: u16) -> Option<DragEnd> {
        let key = Key::new(id, part);
        self.state
            .drag
            .ended
            .filter(|(source, _)| *source == key)
            .map(|(_, end)| end)
    }
}

/// The label chip by the pointer, drawn over everything as the frame ends.
pub(crate) fn draw<Id: WidgetId>(ui: &mut Ui<'_, Id>) -> AureaResult<()> {
    let Some(at) = ui.drag_point() else {
        return Ok(());
    };
    let text = match &ui.state.drag.session {
        Some(session) if !session.label.is_empty() => session.label.clone(),
        _ => return Ok(()),
    };
    let label = Label::new(&text, ui.theme.palette.text).small();
    let pad = 8.0;
    let width = label.width(ui) + pad * 2.0;
    let chip = Rect::new(at.x + 12.0, at.y + 8.0, width, 24.0);
    card(ui.theme).paint(ui, chip)?;
    label.centered().paint(ui, chip.inset_xy(pad, 0.0))
}

/// The pointer shape for a live drag.
pub(crate) fn cursor(accepted: bool) -> CursorIcon {
    if accepted {
        CursorIcon::Move
    } else {
        CursorIcon::NotAllowed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::rig::Rig;
    use crate::ui::{PressDrag, Sense};
    use crate::window::{KeyCode, WindowEvent};

    const SOURCE: Rect = Rect::new(10.0, 10.0, 60.0, 30.0);
    const TARGET: Rect = Rect::new(100.0, 10.0, 60.0, 30.0);

    #[derive(Default)]
    struct Seen {
        started: bool,
        over_number: bool,
        over_text: bool,
        dropped: Option<u32>,
        ended: Option<DragEnd>,
    }

    fn frame(rig: &mut Rig, accepts: bool) -> Seen {
        rig.frame(|ui| {
            let input = ui.interact(1, 0, SOURCE, Sense::Click, true);
            ui.interact(2, 0, TARGET, Sense::Click, true);
            let mut seen = Seen::default();
            if let Some(PressDrag::Drag(_)) = ui.press_drag(1, 0, input, None) {
                seen.started = ui.start_drag(1, 0, 7_u32);
            }
            seen.over_number = ui.drag_over::<u32>(TARGET).is_some();
            seen.over_text = ui.drag_over::<&str>(TARGET).is_some();
            if accepts {
                if seen.over_number {
                    ui.accept_drop(TARGET).expect("outline");
                }
                seen.dropped = ui.take_drop::<u32>(TARGET);
            }
            seen.ended = ui.drag_ended(1, 0);
            seen
        })
    }

    /// Pressed on the source and moved onto the target, drag started.
    fn dragging(accepts: bool) -> Rig {
        let mut rig = Rig::new((200, 60)).still();
        frame(&mut rig, accepts);
        rig.button(20, 20, true);
        frame(&mut rig, accepts);
        rig.drag_to(120, 20);
        assert!(frame(&mut rig, accepts).started);
        rig
    }

    #[test]
    fn a_drag_starts_past_the_slop_only() {
        let mut rig = Rig::new((200, 60)).still();
        frame(&mut rig, true);
        rig.button(20, 20, true);
        frame(&mut rig, true);
        rig.drag_to(22, 20);
        assert!(!frame(&mut rig, true).started);
        assert!(!rig.state.drag.live());
        rig.drag_to(60, 20);
        assert!(frame(&mut rig, true).started);
        assert!(rig.state.drag.live());
    }

    #[test]
    fn a_target_sees_its_own_type_only() {
        let mut rig = dragging(true);
        let seen = frame(&mut rig, true);
        assert!(seen.over_number);
        assert!(!seen.over_text);
        rig.drag_to(20, 20);
        assert!(!frame(&mut rig, true).over_number, "pointer off the target");
    }

    #[test]
    fn a_drop_the_target_takes_arrives_once() {
        let mut rig = dragging(true);
        assert_eq!(rig.state.cursor(), CursorIcon::Move);
        rig.button(120, 20, false);
        assert_eq!(frame(&mut rig, true).dropped, Some(7));
        let after = frame(&mut rig, true);
        assert_eq!(after.dropped, None);
        assert_eq!(after.ended, Some(DragEnd::Dropped));
        assert_eq!(frame(&mut rig, true).ended, None);
    }

    #[test]
    fn a_drop_nobody_takes_cancels() {
        let mut rig = dragging(false);
        assert_eq!(rig.state.cursor(), CursorIcon::NotAllowed);
        rig.button(120, 20, false);
        assert_eq!(frame(&mut rig, false).dropped, None);
        assert_eq!(frame(&mut rig, false).ended, Some(DragEnd::Cancelled));

        let mut rig = dragging(true);
        rig.drag_to(180, 50);
        rig.button(180, 50, false);
        assert_eq!(frame(&mut rig, true).dropped, None);
        assert_eq!(frame(&mut rig, true).ended, Some(DragEnd::Cancelled));
    }

    #[test]
    fn escape_cancels_without_touching_focus() {
        let mut rig = dragging(true);
        assert!(rig.state.focus.is_some());
        rig.key(KeyCode::Escape);
        let seen = frame(&mut rig, true);
        assert!(!rig.state.escaped, "Escape was the drag's");
        assert!(rig.state.focus.is_some());
        assert_eq!(seen.dropped, None);
        rig.drag_to(125, 20);
        let seen = frame(&mut rig, true);
        assert_eq!(seen.ended, Some(DragEnd::Cancelled));
        assert!(!seen.started, "the held press does not start another");
        rig.button(125, 20, false);
        assert_eq!(frame(&mut rig, true).dropped, None);
    }

    #[test]
    fn losing_the_window_cancels() {
        let mut rig = dragging(true);
        rig.send(WindowEvent::Unfocused);
        frame(&mut rig, true);
        assert_eq!(frame(&mut rig, true).ended, Some(DragEnd::Cancelled));
    }

    /// Two windows: the first holds the source, the second the target.
    struct Pair {
        source: Rig,
        target: Rig,
    }

    const FIRST: Handle = 0x10 as Handle;
    const SECOND: Handle = 0x20 as Handle;
    const THIRD: Handle = 0x30 as Handle;

    impl Pair {
        fn dragging() -> Self {
            let mut target = Rig::new((200, 60)).still();
            target.state.drag.join(SECOND);
            let mut source = Rig::new((200, 60)).still();
            source.state.drag.join(FIRST);
            frame(&mut source, false);
            source.button(20, 20, true);
            frame(&mut source, false);
            source.drag_to(60, 20);
            assert!(frame(&mut source, false).started);
            Self { source, target }
        }

        fn over(&mut self, at: Point) -> Seen {
            self.source.state.drag.carry(Some((SECOND, at)));
            frame(&mut self.target, true)
        }
    }

    #[test]
    fn a_target_in_another_window_takes_the_drop() {
        let mut pair = Pair::dragging();
        let seen = pair.over(Point::new(120.0, 20.0));
        assert!(seen.over_number);
        frame(&mut pair.source, false);
        assert_eq!(pair.source.state.cursor(), CursorIcon::Move);

        pair.source.button(300, 20, false);
        frame(&mut pair.source, true);
        let seen = pair.over(Point::new(120.0, 20.0));
        assert_eq!(seen.dropped, Some(7));
        assert_eq!(frame(&mut pair.source, false).ended, Some(DragEnd::Dropped));
        assert!(!frame(&mut pair.target, true).over_number);
    }

    #[test]
    fn a_second_drag_waits_for_the_other_window_to_answer() {
        let mut pair = Pair::dragging();
        let at = Point::new(120.0, 20.0);
        pair.over(at);
        pair.source.button(300, 20, false);
        frame(&mut pair.source, false);
        pair.source.state.drag.carry(Some((SECOND, at)));
        pair.source.button(20, 20, true);
        frame(&mut pair.source, false);
        pair.source.drag_to(60, 20);
        assert!(!frame(&mut pair.source, false).started);
        assert_eq!(frame(&mut pair.target, true).dropped, Some(7));
        let seen = frame(&mut pair.source, false);
        assert_eq!(seen.ended, Some(DragEnd::Dropped));
    }

    #[test]
    fn a_drag_that_leaves_the_other_window_is_gone_from_it() {
        let mut pair = Pair::dragging();
        pair.over(Point::new(120.0, 20.0));
        pair.source.state.drag.carry(None);
        assert!(!frame(&mut pair.target, true).over_number);
        pair.source.button(300, 20, false);
        frame(&mut pair.source, false);
        assert!(pair.source.state.drag.carry(None));
        assert_eq!(
            frame(&mut pair.source, false).ended,
            Some(DragEnd::Cancelled)
        );
    }

    #[test]
    fn a_window_closed_after_the_drop_cancels_it() {
        let mut pair = Pair::dragging();
        pair.over(Point::new(120.0, 20.0));
        pair.source.button(300, 20, false);
        frame(&mut pair.source, false);
        pair.source
            .state
            .drag
            .carry(Some((SECOND, Point::new(120.0, 20.0))));
        drop(pair.target);
        assert!(pair.source.state.drag.carry(None));
        assert_eq!(
            frame(&mut pair.source, false).ended,
            Some(DragEnd::Cancelled)
        );
    }

    #[test]
    fn a_drag_brought_back_home_is_taken_at_home() {
        let mut pair = Pair::dragging();
        assert!(pair.over(Point::new(120.0, 20.0)).over_number);
        // let go at home before the other window draws again
        pair.source.state.drag.carry(None);
        pair.source.drag_to(120, 20);
        frame(&mut pair.source, true);
        pair.source.button(120, 20, false);
        assert_eq!(frame(&mut pair.source, true).dropped, Some(7));
        assert_eq!(frame(&mut pair.source, true).ended, Some(DragEnd::Dropped));
    }

    #[test]
    fn a_drag_passed_on_to_a_third_window_is_taken_there() {
        let mut pair = Pair::dragging();
        let mut third = Rig::new((200, 60)).still();
        third.state.drag.join(THIRD);
        let at = Point::new(120.0, 20.0);
        assert!(pair.over(at).over_number);
        // let go over the third window before the second draws again
        pair.source.button(300, 20, false);
        frame(&mut pair.source, false);
        pair.source.state.drag.carry(Some((THIRD, at)));
        assert_eq!(frame(&mut third, true).dropped, Some(7));
        assert_eq!(frame(&mut pair.source, false).ended, Some(DragEnd::Dropped));
    }
}
