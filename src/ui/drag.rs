//! Typed drag and drop between widgets: a source starts a drag with a payload, a target of that
//! payload's type says it takes it and receives it on release.

use std::any::Any;
use std::fmt;
use std::mem;

use crate::AureaResult;
use crate::CursorIcon;
use crate::render::{Point, Rect};
use crate::ui::component::card;
use crate::ui::frame::Ui;
use crate::ui::paint::{Component, Label};
use crate::ui::state::{Key, WidgetId};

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
}

struct Session<Id> {
    payload: Box<dyn Any>,
    source: Key<Id>,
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
        }
    }
}

impl<Id: WidgetId> Drag<Id> {
    pub(crate) fn live(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.phase == Phase::Live)
    }

    pub(crate) fn begin_frame(&mut self) {
        if let Some(session) = &mut self.session {
            session.accepted = false;
        }
    }

    pub(crate) fn release(&mut self, at: Point) {
        if let Some(session) = &mut self.session
            && session.phase == Phase::Live
        {
            session.phase = Phase::Released(at);
        }
    }

    pub(crate) fn cancel(&mut self) {
        if let Some(session) = &mut self.session {
            session.phase = Phase::Cancelled;
        }
    }

    /// Whether the pointer shows a drop: `Some(accepted)` while a drag is live.
    pub(crate) fn accepted(&self) -> Option<bool> {
        self.session
            .as_ref()
            .filter(|session| session.phase == Phase::Live)
            .map(|session| session.accepted)
    }

    /// Ends a drag that was let go or cancelled, and forgets the end before it.
    pub(crate) fn finish_frame(&mut self) -> bool {
        self.ended = None;
        let over = self
            .session
            .as_ref()
            .is_some_and(|session| session.phase != Phase::Live);
        if !over {
            return false;
        }
        if let Some(session) = self.session.take() {
            let end = if session.taken {
                DragEnd::Dropped
            } else {
                DragEnd::Cancelled
            };
            self.ended = Some((session.source, end));
        }
        true
    }
}

impl<Id: WidgetId> Ui<'_, Id> {
    /// Starts dragging `payload` from that part, once the press on it is held. Call it where
    /// [`Ui::press_drag`] says `Drag`; a drag already going makes it a no-op. Returns whether it
    /// started.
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
            payload: Box::new(payload),
            source: key,
            phase: Phase::Live,
            taken: false,
            accepted: false,
            label: String::new(),
        });
        self.state.changed = true;
        true
    }

    /// A label the library draws as a chip by the pointer while the drag is live. Without one
    /// nothing is drawn: read [`Self::drag_payload`] and [`Self::pointer`] to draw your own.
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
        self.state
            .drag
            .session
            .as_ref()
            .is_some_and(|session| session.source == key && session.phase == Phase::Live)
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
        session.payload.downcast_ref()
    }

    /// The payload of the drag going, when it is a `T` and the pointer is over `rect`: what a
    /// target asks to know whether it could take the drop. Answer with [`Self::accept_drop`].
    pub fn drag_over<T: Any>(&self, rect: Rect) -> Option<&T> {
        let at = self.pointer()?;
        if !rect.contains(at) {
            return None;
        }
        self.drag_payload()
    }

    /// Says `rect` takes what is over it: it gets the accent outline and the pointer shows a
    /// move. Only counts with the pointer inside `rect`. Drops that nothing accepts show a
    /// not-allowed pointer. Draws on top, so call it after the target's own drawing.
    pub fn accept_drop(&mut self, rect: Rect) -> AureaResult<()> {
        let inside = self.pointer().is_some_and(|at| rect.contains(at));
        let Some(session) = &mut self.state.drag.session else {
            return Ok(());
        };
        if session.phase != Phase::Live || !inside {
            return Ok(());
        }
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
        if session.taken || !rect.contains(at) || !session.payload.is::<T>() {
            return None;
        }
        session.taken = true;
        let payload = mem::replace(&mut session.payload, Box::new(()));
        payload.downcast().ok().map(|payload| *payload)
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
    if ui.state.drag.accepted().is_none() {
        return Ok(());
    }
    let Some(at) = ui.pointer() else {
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
        let mut rig = Rig::new(200, 60).still();
        frame(&mut rig, accepts);
        rig.button(20, 20, true);
        frame(&mut rig, accepts);
        rig.drag_to(120, 20);
        assert!(frame(&mut rig, accepts).started);
        rig
    }

    #[test]
    fn a_drag_starts_past_the_slop_only() {
        let mut rig = Rig::new(200, 60).still();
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
}
