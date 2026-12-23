//! Scrolling: [`ScrollArea`] moves taller content through a rect, and [`ListView`] draws only the
//! rows of a long list that are in sight.

use crate::keyboard::keyboard_height;
use std::fmt;
use std::ops::Range;
use std::thread;
use std::time::Duration;

use super::Widget;
use crate::AureaResult;
#[cfg(target_os = "android")]
use crate::android::pointer_is_pencil;
use crate::clock;
#[cfg(target_os = "ios")]
use crate::ios::pointer_is_pencil;
use crate::platform::{WheelScroll, wheel_scroll};
use crate::render::{Color, Point, Rect};
use crate::ui::accessibility::{Role, set_numeric};
use crate::ui::component::FocusRing;
use crate::ui::fling::Throw;
use crate::ui::frame::{PressAt, Response, Ui};
use crate::ui::paint::Component;
use crate::ui::state::ScrollDrag;
use crate::ui::state::{Channel, Interaction, Key, Sense, WidgetId};
use crate::ui::theme::Theme;
use crate::window::{KeyCode, Modifiers};

mod picks;
mod variable;

pub use picks::Picks;
pub use variable::{RowHeights, VariableList, VariableRows};

/// How far a finger travels before a press is a scroll; a finger wobbles more than the pointer's
/// shared `DRAG_SLOP`.
const TOUCH_SLOP: f32 = 8.0;

const THUMB_PART: u16 = 0xE000;
const THUMB_X_PART: u16 = 0xE001;
const SHOWN: Channel = Channel::Custom(0xE001);
const OFFSET: Channel = Channel::Custom(0xE002);
const SHOWN_X: Channel = Channel::Custom(0xE004);
const OFFSET_X: Channel = Channel::Custom(0xE005);
const PULL: Channel = Channel::Custom(0xE008);

/// When an area's bar shows.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Reveal {
    /// How long it stays after the content stops.
    linger: Duration,
    /// Shown whenever there is more to see.
    always: bool,
}

impl Default for Reveal {
    fn default() -> Self {
        Self {
            linger: Duration::from_millis(900),
            always: false,
        }
    }
}

/// How an area's bar looks and how far the wheel moves it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ScrollStyle {
    /// Bar colour.
    pub thumb: Color,
    /// Bar colour under the pointer.
    pub thumb_hover: Color,
    /// Bar width.
    pub width: f32,
    /// Pixels a wheel notch scrolls; infinite scrolls a whole view, 0 not at all.
    pub step: f32,
    /// Scrolling eases instead of jumping.
    pub smooth: bool,
}

crate::ui::builders::builders!(ScrollStyle {
    thumb: Color,
    thumb_hover: Color,
    width: f32,
    step: f32,
    smooth: bool,
});

impl ScrollStyle {
    /// Default style from the theme.
    pub fn new(theme: &Theme) -> Self {
        let p = theme.palette;
        Self {
            thumb: p.faint.fade(0.55),
            thumb_hover: p.dim.fade(0.85),
            width: 6.0,
            step: wheel_step(),
            smooth: true,
        }
    }
}

/// Pixels a wheel click scrolls by default, from the user's setting: 16 px a line, or a whole
/// view. Trackpads scroll their own pixels whatever this is.
fn wheel_step() -> f32 {
    match wheel_scroll() {
        WheelScroll::Lines(_) => wheel_line_pixels(),
        WheelScroll::Page => f32::INFINITY,
    }
}

pub(crate) use crate::platform::wheel_line_pixels;

/// Zoom exponent and pan distance per pixel of scroll: a 16 px wheel click zooms by e^0.16. Wheel
/// events already carry pixels scaled by the user's line setting, so this stays per pixel.
pub fn wheel_steps() -> (f32, f32) {
    (0.01, 1.0)
}

/// Keeps the larger axis of a scroll move; an even move keeps y.
pub fn dominant_axis(delta: Point) -> Point {
    if delta.x.abs() > delta.y.abs() {
        Point::new(delta.x, 0.0)
    } else {
        Point::new(0.0, delta.y)
    }
}

/// Old form of [`dominant_axis`].
#[deprecated(since = "0.2.0", note = "use `dominant_axis`")]
pub fn wheel_axis(dx: f32, dy: f32) -> (f32, f32) {
    let kept = dominant_axis(Point::new(dx, dy));
    (kept.x, kept.y)
}

/// A content size the scrolling maths can use.
fn extent(size: f32) -> f32 {
    if size.is_finite() { size.max(0.0) } else { 0.0 }
}

/// A NaN offset never clamps back.
fn finite_offset(offset: &mut f32) {
    if !offset.is_finite() {
        *offset = 0.0;
    }
}

/// Content `content_height` tall, shown through a rect from `offset` down, and with
/// [`Self::sideways`] wider content too. A content size that is NaN, infinite or negative is
/// zero, and a NaN or infinite offset goes back to 0.
///
/// ```rust,no_run
/// # use aurea::ui::{Button, ScrollArea, Ui};
/// # fn f(ui: &mut Ui<'_>, offset: &mut f32) -> aurea::AureaResult<()> {
/// let view = aurea::Rect::new(0.0, 0.0, 200.0, 300.0);
/// let mut area = ScrollArea::new(offset, 900.0).begin(ui, 1, view)?;
/// let content = area.content();
/// let ok = aurea::Rect::new(8.0, content.y + 8.0, 80.0, 32.0);
/// Button::new("Ok").show(area.ui(), 2, ok)?;
/// area.end()?;
/// # Ok(())
/// # }
/// ```
#[must_use = "a widget does nothing until it is shown"]
pub struct ScrollArea<'v> {
    offset: &'v mut f32,
    content: f32,
    sideways: Option<(&'v mut f32, f32)>,
    style: Option<ScrollStyle>,
    jump: bool,
    reveal: Reveal,
}

impl<'v> ScrollArea<'v> {
    /// Creates an area showing `offset` of content `content_height` tall.
    pub fn new(offset: &'v mut f32, content_height: f32) -> Self {
        finite_offset(offset);
        Self {
            offset,
            content: extent(content_height),
            sideways: None,
            style: None,
            jump: false,
            reveal: Reveal::default(),
        }
    }

    /// Sets the look; defaults to the theme's.
    pub fn style(mut self, style: ScrollStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// How long the bar stays after the content stops moving; 0.9 seconds by default.
    pub fn linger(mut self, linger: Duration) -> Self {
        self.reveal.linger = linger;
        self
    }

    /// Shows the bar whenever the content is taller than the area, not only while it moves.
    pub fn always_show_bar(mut self, always: bool) -> Self {
        self.reveal.always = always;
        self
    }

    /// Scrolls sideways too, through content `content_width` wide from `offset` across. The
    /// horizontal part of the wheel moves it, with a bar along the bottom.
    pub fn sideways(mut self, offset: &'v mut f32, content_width: f32) -> Self {
        finite_offset(offset);
        self.sideways = Some((offset, extent(content_width)));
        self
    }

    /// The offset lands this frame with no easing, for a go-to-line.
    pub fn jump(mut self) -> Self {
        self.jump = true;
        self
    }

    /// Moves the offset by `by` and its eased value with it, so what is on screen stays put, for
    /// content that scrolls off the top. Call before [`Self::show`] with the same `id`.
    pub fn shift<Id: WidgetId>(ui: &mut Ui<'_, Id>, id: Id, offset: &mut f32, by: f32) {
        *offset += by;
        if let Some(now) = ui.state.tweens.get((Key::new(id, 0), OFFSET)) {
            ui.set_animated(id, 0, OFFSET, now + by);
        }
    }

    /// Creates an area whose content height comes after it begins, from [`Self::begin_measured`].
    pub fn measured(offset: &'v mut f32) -> Self {
        Self::new(offset, 0.0)
    }

    /// For content that is measured at the width it gets. Nothing is drawn until
    /// [`ScrollMeasure::height`] is given.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{ScrollArea, Ui};
    /// # use aurea::render::{Font, LayoutOptions, Paint, Point, Rect, layout_text};
    /// # fn paragraph(ui: &mut Ui<'_>, offset: &mut f32, text: &str) -> aurea::AureaResult<()> {
    /// let font = Font::new("sans-serif", 14.0);
    /// let color = ui.theme.palette.text;
    /// let view = Rect::new(0.0, 0.0, 200.0, 100.0);
    /// let measure = ScrollArea::measured(offset).begin_measured(ui, 1, view);
    /// let options = LayoutOptions::default().max_width(Some(measure.width()));
    /// let layout = layout_text(text, &font, options)?;
    /// let mut area = measure.height(layout.height)?;
    /// let at = Point::new(area.content().x, area.content().y);
    /// area.ui().ctx.draw_text_layout(&layout, at, &font, &Paint::new().color(color))?;
    /// area.end()?;
    /// # Ok(()) }
    /// ```
    pub fn begin_measured<'u, 'a, Id: WidgetId>(
        self,
        ui: &'u mut Ui<'a, Id>,
        id: Id,
        rect: Rect,
    ) -> ScrollMeasure<'u, 'a, 'v, Id> {
        ScrollMeasure {
            ui,
            area: self,
            id,
            rect,
        }
    }

    /// [`Self::begin_measured`] with closures.
    pub fn show_measured<Id: WidgetId, L, R>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
        measure: impl FnOnce(&mut Ui<'_, Id>, f32) -> AureaResult<(f32, L)>,
        body: impl FnOnce(&mut Ui<'_, Id>, Rect, Rect, L) -> AureaResult<R>,
    ) -> AureaResult<(Response, R)> {
        let mut held = self.begin_measured(ui, id, rect);
        let width = held.width();
        let (height, layout) = measure(held.ui(), width)?;
        let mut area = held.height(height)?;
        let (content, view) = (area.content(), area.view());
        let out = body(area.ui(), content, view, layout)?;
        Ok((area.end()?, out))
    }

    /// [`Self::begin`] around `body`, which gets the content's rect and the view.
    pub fn show<Id: WidgetId, R>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
        body: impl FnOnce(&mut Ui<'_, Id>, Rect, Rect) -> AureaResult<R>,
    ) -> AureaResult<(Response, R)> {
        let mut area = self.begin(ui, id, rect)?;
        let (content, view) = (area.content(), area.view());
        let out = body(area.ui(), content, view)?;
        Ok((area.end()?, out))
    }

    /// Clips to the area and hands back a [`Scroll`] to draw the content through;
    /// [`Scroll::end`] then routes unused wheel movement and draws the bar. A drag that began
    /// inside pulls the area while the pointer is past an edge. A widget inside that pulls too
    /// checks [`crate::ui::Ui::is_scroll_pulling`] and skips its own pull while it is true.
    pub fn begin<'u, 'a, Id: WidgetId>(
        mut self,
        ui: &'u mut Ui<'a, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<Scroll<'u, 'a, 'v, Id>> {
        let style = self.style.unwrap_or_else(|| ScrollStyle::new(ui.theme));
        let start = ui.state.scroll_begin();
        let input = ui.interact(id, 0, rect, Sense::Hover, true);
        let over = ui
            .pointer()
            .is_some_and(|at| rect.contains(at) && ui.state.hovers(Key::new(id, 0), at));
        let wheel_here = ui
            .pointer()
            .is_some_and(|at| over && ui.state.wheel_reaches(Key::new(id, 0), at));
        let room = (self.content - rect.height).max(0.0);
        let touched = touch_drag(ui, id, rect, room, self.offset);
        // a trackpad is smooth already; easing it again only lags
        let smooth_input = wheel_here && ui.is_scroll_smooth();
        let ease = style.smooth && !self.jump && !touched && !smooth_input;
        let (pull_y, pull_x) = pull(ui, id, rect, self.sideways.is_some());
        if pull_y != 0.0 || pull_x != 0.0 {
            ui.state.pulling = true;
        }
        let down = Axis::DOWN;
        let pulled_y = down.pulled(rect, self.content, self.offset, pull_y);
        let y = down.begin(ui, id, rect, self.content, self.offset, ease && !pulled_y);
        let pulled_x = match &mut self.sideways {
            Some((offset, width)) => Axis::ACROSS.pulled(rect, *width, offset, pull_x),
            None => false,
        };
        let (x, width) = match self.sideways {
            Some((offset, width)) => {
                let x = Axis::ACROSS.begin(ui, id, rect, width, offset, ease && !pulled_x);
                (Some((x, offset)), width.max(rect.width))
            }
            None => (None, rect.width),
        };
        let shown_x = x.as_ref().map_or(0.0, |(x, _)| x.shown);
        let content = Rect::new(rect.x - shown_x, rect.y - y.shown, width, self.content);
        let outer = ui.push_clip(rect)?;
        Ok(Scroll {
            ui,
            offset: self.offset,
            outer: Some(outer),
            id,
            rect,
            content,
            input,
            style,
            reveal: self.reveal,
            over,
            wheel_here,
            smooth_input,
            touched,
            pulled: (pulled_y, pulled_x),
            scrolls: room > 0.0 || width > rect.width,
            start,
            y,
            x,
        })
    }
}

/// A [`ScrollArea`] waiting for its content's height, from [`ScrollArea::begin_measured`].
/// Dropping it draws nothing and leaves the offset alone.
#[must_use = "nothing is scrolled until `height` is given"]
pub struct ScrollMeasure<'u, 'a, 'v, Id: WidgetId = u32> {
    ui: &'u mut Ui<'a, Id>,
    area: ScrollArea<'v>,
    id: Id,
    rect: Rect,
}

impl<Id: WidgetId> fmt::Debug for ScrollMeasure<'_, '_, '_, Id> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScrollMeasure").finish_non_exhaustive()
    }
}

impl<'u, 'a, 'v, Id: WidgetId> ScrollMeasure<'u, 'a, 'v, Id> {
    /// The [`Ui`], for measuring.
    pub fn ui(&mut self) -> &mut Ui<'a, Id> {
        self.ui
    }

    /// The width the content gets.
    pub fn width(&self) -> f32 {
        self.rect.width
    }

    /// Begins the area with content `height` tall.
    pub fn height(mut self, height: f32) -> AureaResult<Scroll<'u, 'a, 'v, Id>> {
        self.area.content = extent(height);
        self.area.begin(self.ui, self.id, self.rect)
    }
}

/// A scroll area being drawn, from [`ScrollArea::begin`]. Draw the content through
/// [`Self::ui`].
///
/// [`Self::end`] routes the wheel, draws the bar and lifts the clip. Dropping it, as an early `?`
/// does, does the same and only loses the [`Response`].
#[must_use = "the area ends as soon as this is dropped"]
pub struct Scroll<'u, 'a, 'v, Id: WidgetId = u32> {
    ui: &'u mut Ui<'a, Id>,
    offset: &'v mut f32,
    /// The clip from before; `None` once ended.
    outer: Option<Option<Rect>>,
    id: Id,
    rect: Rect,
    content: Rect,
    input: Interaction,
    style: ScrollStyle,
    reveal: Reveal,
    over: bool,
    wheel_here: bool,
    smooth_input: bool,
    touched: bool,
    /// Pulled down and across.
    pulled: (bool, bool),
    scrolls: bool,
    start: usize,
    y: Scrolled,
    x: Option<(Scrolled, &'v mut f32)>,
}

impl<'a, Id: WidgetId> Scroll<'_, 'a, '_, Id> {
    /// The [`Ui`], clipped to the view.
    pub fn ui(&mut self) -> &mut Ui<'a, Id> {
        self.ui
    }

    /// The content's rect, moved by the offsets.
    pub fn content(&self) -> Rect {
        self.content
    }

    /// The area's rect, which the content shows through.
    pub fn view(&self) -> Rect {
        self.rect
    }

    /// Ends the area. `changed` is set when it scrolled.
    pub fn end(mut self) -> AureaResult<Response> {
        self.finish()
    }

    fn finish(&mut self) -> AureaResult<Response> {
        let mut response = Response::new(self.rect, self.input);
        let Some(outer) = self.outer.take() else {
            return Ok(response);
        };
        let Self {
            ui,
            offset,
            x,
            y,
            id,
            rect,
            content,
            style,
            reveal,
            over,
            wheel_here,
            smooth_input,
            touched,
            pulled: (pulled_y, pulled_x),
            scrolls,
            start,
            ..
        } = self;
        let (id, rect) = (*id, *rect);
        ui.pop_clip(outer)?;
        let canvas = ui.ctx.height() as f32;
        if let Some(by) = ui.state.keyboard_lift(rect, canvas, keyboard_height()) {
            **offset += by;
            ui.keep_animating();
        }
        let step = if style.step == f32::INFINITY {
            rect.height
        } else {
            style.step
        };
        if *wheel_here && step.is_finite() && step > 0.0 {
            scroll_both(ui, id, (step, *smooth_input), (y, offset), x.as_mut());
        }
        y.end(ui, id, rect, content.height, *over, *style, *reveal)?;
        response.changed = y.moved || *pulled_y || *touched;
        response.held = y.dragged || *touched;
        if let Some((x, _)) = x {
            x.end(ui, id, rect, content.width, *over, *style, *reveal)?;
            response.changed |= x.moved || *pulled_x;
            response.held |= x.dragged;
        }
        if *scrolls {
            ui.state.scroll_end(Key::new(id, 0), *start);
        }
        if *pulled_y || *pulled_x {
            ui.keep_animating();
        }
        Ok(response)
    }
}

impl<Id: WidgetId> fmt::Debug for Scroll<'_, '_, '_, Id> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scroll").finish_non_exhaustive()
    }
}

impl<Id: WidgetId> Drop for Scroll<'_, '_, '_, Id> {
    fn drop(&mut self) {
        if thread::panicking() {
            if let Some(outer) = self.outer.take() {
                let _ = self.ui.pop_clip(outer);
            }
        } else if let Err(e) = self.finish() {
            log::warn!("scroll area: {e}");
        }
    }
}

fn touch_drag<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    rect: Rect,
    room: f32,
    offset: &mut f32,
) -> bool {
    if !ui.state.touch_scrolling || room <= 0.0 || ui.state.popup.is_open() {
        return false;
    }
    #[cfg(any(target_os = "ios", target_os = "android"))]
    if pointer_is_pencil() {
        return false;
    }
    let key = Key::new(id, 0);
    if ui.state.active == Some(Key::new(id, THUMB_PART)) {
        return false;
    }
    if let Some(at) = ui.state.scroll_origin(key, rect) {
        // a press catches a flick
        ui.state.scroll_fling = None;
        ui.state.scroll_drag = Some(ScrollDrag {
            owner: key,
            start: at,
            last: at,
            dragging: false,
            seen: true,
            throw: Throw::new(clock::now()),
        });
    }
    let Some(mut drag) = ui.state.scroll_drag.filter(|d| d.owner == key) else {
        return fling(ui, key, room, offset);
    };
    drag.seen = true;
    if let Some(at) = ui.pointer() {
        let dy = at.y - drag.start.y;
        if !drag.dragging && dy.abs() > TOUCH_SLOP && dy.abs() > (at.x - drag.start.x).abs() {
            drag.dragging = true;
        }
        if drag.dragging && at != drag.last {
            let moved = drag.last.y - at.y;
            *offset = (*offset + moved).clamp(0.0, room);
            drag.throw.moved(moved, clock::now());
            drag.last = at;
            ui.mark_changed();
        }
    }
    if drag.dragging {
        ui.state.active = None;
        ui.state.press = None;
        ui.state.clicked.clear();
    }
    ui.state.scroll_drag = Some(drag);
    drag.dragging
}

/// Moves `offset` on with the flick `key` was left with, slowing it. True while it moves.
fn fling<Id: WidgetId>(ui: &mut Ui<'_, Id>, key: Key<Id>, room: f32, offset: &mut f32) -> bool {
    let Some(mut thrown) = ui.state.scroll_fling.filter(|f| f.owner == key) else {
        return false;
    };
    thrown.seen = true;
    let (travel, going) = thrown.fling.step(clock::now());
    let next = (*offset + travel).clamp(0.0, room);
    let blocked = next != *offset + travel;
    *offset = next;
    ui.state.scroll_fling = (going && !blocked).then_some(thrown);
    if going && !blocked {
        ui.keep_animating();
    }
    ui.mark_changed();
    true
}

/// One way an area scrolls: down its height or across its width.
#[derive(Clone, Copy)]
struct Axis {
    vertical: bool,
    part: u16,
    offset: Channel,
    shown: Channel,
    linger: Channel,
}

impl Axis {
    const DOWN: Self = Self {
        vertical: true,
        part: THUMB_PART,
        offset: OFFSET,
        shown: SHOWN,
        linger: Channel::Custom(0xE003),
    };
    const ACROSS: Self = Self {
        vertical: false,
        part: THUMB_X_PART,
        offset: OFFSET_X,
        shown: SHOWN_X,
        linger: Channel::Custom(0xE006),
    };

    /// The view's length and start along the axis.
    fn span(self, rect: Rect) -> (f32, f32) {
        if self.vertical {
            (rect.height, rect.y)
        } else {
            (rect.width, rect.x)
        }
    }

    /// Takes a thumb drag, clamps `offset` and eases towards it.
    fn begin<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
        content: f32,
        offset: &mut f32,
        ease: bool,
    ) -> Scrolled {
        let (view, _) = self.span(rect);
        let room = (content - view).max(0.0);
        let before = *offset;
        let dragged = self.thumb_drag(ui, id, rect, room, content, offset);
        *offset = offset.clamp(0.0, room);
        let shown = if ease && !dragged {
            // More than two views behind, the eased value first jumps to one view short of the
            // target.
            if let Some(now) = ui.state.tweens.get((Key::new(id, 0), self.offset)) {
                let gap = *offset - now;
                if gap.abs() > 2.0 * view {
                    ui.set_animated(id, 0, self.offset, *offset - gap.signum() * view);
                }
            }
            ui.animate(id, 0, self.offset, *offset, ui.theme.motion.slide * 1.4)
        } else {
            ui.set_animated(id, 0, self.offset, *offset);
            *offset
        };
        Scrolled {
            axis: self,
            room,
            shown,
            moved: (*offset - before).abs() > f32::EPSILON,
            dragged,
        }
    }

    fn thumb_drag<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
        room: f32,
        content: f32,
        offset: &mut f32,
    ) -> bool {
        if room <= 0.0 || ui.state.active != Some(Key::new(id, self.part)) {
            return false;
        }
        let Some(at) = ui.pointer() else {
            return false;
        };
        let (view, start) = self.span(rect);
        let along = if self.vertical { at.y } else { at.x };
        let thumb = (view * view / content).max(24.0);
        let t = ((along - start - thumb / 2.0) / (view - thumb).max(1.0)).clamp(0.0, 1.0);
        *offset = t * room;
        true
    }

    /// Moves `offset` by `pull` and clamps it to the room. True when it moved.
    fn pulled(self, rect: Rect, content: f32, offset: &mut f32, pull: f32) -> bool {
        if pull == 0.0 {
            return false;
        }
        let (view, _) = self.span(rect);
        let room = (content - view).max(0.0);
        let before = *offset;
        *offset = (before + pull).clamp(0.0, room);
        (*offset - before).abs() > f32::EPSILON
    }

    /// The strip the thumb runs in, which takes the pointer.
    fn track(self, rect: Rect) -> Rect {
        if self.vertical {
            rect.split_right(14.0, 0.0).0
        } else {
            Rect::new(rect.x, rect.bottom() - 14.0, rect.width, 14.0)
        }
    }

    /// Whether the pointer is close to the edge the bar runs along.
    fn near<Id: WidgetId>(self, ui: &Ui<'_, Id>, rect: Rect) -> bool {
        ui.pointer().is_some_and(|at| {
            if self.vertical {
                at.x > rect.right() - 24.0
            } else {
                at.y > rect.bottom() - 24.0
            }
        })
    }
}

/// How far a drag that began inside `rect` pulls the area this frame, down and across (across
/// only when `sideways`). Nothing unless the pointer is past an edge.
fn pull<Id: WidgetId>(ui: &mut Ui<'_, Id>, id: Id, rect: Rect, sideways: bool) -> (f32, f32) {
    if ui.state.active.is_none() {
        return (0.0, 0.0);
    }
    // The flag lapses unless set each frame, so it is kept while the drag is held.
    let press_inside = ui.state.press.is_some_and(|press| {
        rect.contains(press.at)
            && press.key != Key::new(id, THUMB_PART)
            && press.key != Key::new(id, THUMB_X_PART)
    });
    if !press_inside && ui.animated(id, 0, PULL).is_none() {
        return (0.0, 0.0);
    }
    ui.set_animated(id, 0, PULL, 1.0);
    let Some(at) = ui.pointer() else {
        return (0.0, 0.0);
    };
    let down = edge_pull(at.y, rect.y, rect.bottom(), rect.height);
    let across = if sideways {
        edge_pull(at.x, rect.x, rect.right(), rect.width)
    } else {
        0.0
    };
    (down, across)
}

/// A quarter of how far `at` is past `start` or `end`, at most half a view `view` long.
fn edge_pull(at: f32, start: f32, end: f32, view: f32) -> f32 {
    let limit = view * 0.5;
    if at < start {
        -((start - at) * 0.25).min(limit)
    } else if at > end {
        ((at - end) * 0.25).min(limit)
    } else {
        0.0
    }
}

/// An axis's state for one frame.
struct Scrolled {
    axis: Axis,
    room: f32,
    shown: f32,
    moved: bool,
    dragged: bool,
}

/// Moves both offsets by this frame's scroll: a wheel click a `step`, a trackpad its pixels.
/// y is up positive and x right positive: up lowers the offset, right raises it.
fn scroll_both<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    (step, smooth_input): (f32, bool),
    (y, y_offset): (&mut Scrolled, &mut f32),
    x: Option<&mut (Scrolled, &mut f32)>,
) {
    let delta = ui.scroll_delta_stepped(Point::new(step, step));
    let (px, py) = (delta.x, delta.y);
    let dy = y.wheel(y_offset, py);
    let mut dx = 0.0;
    if let Some((x, offset)) = x {
        dx = x.wheel(offset, -px);
        if smooth_input && dx != 0.0 {
            ui.set_animated(id, 0, x.axis.offset, **offset);
        }
    }
    let used = |moved: f32, had: f32| if had == 0.0 { 0.0 } else { moved / had };
    ui.consume_scroll((used(dx, px), used(-dy, py)));
    // fingers already move smoothly: the drawn offset follows them, not a tween
    if smooth_input && dy != 0.0 {
        ui.set_animated(id, 0, y.axis.offset, *y_offset);
    }
    if dx != 0.0 || dy != 0.0 {
        ui.mark_changed();
    }
}

impl Scrolled {
    /// Moves `offset` back by `pixels` along the axis; how far it went.
    fn wheel(&mut self, offset: &mut f32, pixels: f32) -> f32 {
        if self.room <= 0.0 {
            return 0.0;
        }
        let previous = *offset;
        *offset = (previous - pixels).clamp(0.0, self.room);
        let distance = *offset - previous;
        if distance.abs() > f32::EPSILON {
            self.moved = true;
            return distance;
        }
        0.0
    }

    /// Takes the pointer over the track and draws the bar.
    #[allow(clippy::too_many_arguments)]
    fn end<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
        content: f32,
        over: bool,
        style: ScrollStyle,
        reveal: Reveal,
    ) -> AureaResult<()> {
        if self.room <= 0.0 {
            return Ok(());
        }
        let axis = self.axis;
        ui.interact(id, axis.part, axis.track(rect), Sense::Hover, true);
        // the track tells a screen reader how far along the area is
        let (shown, room) = (f64::from(self.shown), f64::from(self.room));
        ui.with_accessible(id, axis.part, |node| {
            node.set_role(Role::ScrollBar);
            set_numeric(node, shown, (0.0, room));
        });
        let rate = 1.0 / reveal.linger.as_secs_f32().max(0.001);
        let since = ui.animate(id, 0, axis.linger, 0.0, rate);
        let moving = self.moved || self.dragged;
        if moving {
            ui.set_animated(id, 0, axis.linger, 1.0);
        }
        let near = over && axis.near(ui, rect);
        let target = if reveal.always || moving || near || since > 0.05 {
            1.0
        } else {
            0.0
        };
        let lit = ui.animate(id, 0, axis.shown, target, ui.theme.motion.hover);
        if lit <= 0.01 {
            return Ok(());
        }
        let (view, start) = axis.span(rect);
        let len = (view * view / content).max(24.0).min(view);
        let at = start + (view - len) * (self.shown / self.room).clamp(0.0, 1.0);
        let w = style.width * if near { 1.4 } else { 1.0 };
        let thumb = if axis.vertical {
            Rect::new(rect.right() - w - 3.0, at + 2.0, w, len - 4.0)
        } else {
            Rect::new(at + 2.0, rect.bottom() - w - 3.0, len - 4.0, w)
        };
        let color = if near { style.thumb_hover } else { style.thumb };
        ui.round(thumb, w / 2.0, color.fade(lit))
    }
}

/// Brings `item`, a span of the content from `top` to `bottom`, into a view `height` tall, moving
/// `offset` as little as it can.
pub fn scroll_into_view(offset: &mut f32, top: f32, bottom: f32, height: f32) {
    if top < *offset {
        *offset = top;
    } else if bottom > *offset + height {
        *offset = bottom - height;
    }
}

/// One row of a [`ListView`], as it is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ListRow {
    /// Index of the item.
    pub index: usize,
    /// Where the row is drawn.
    pub rect: Rect,
    /// It is the list's pick.
    pub picked: bool,
    /// The pointer is over the row.
    pub hovered: bool,
}

/// A long list of rows the same height, only those in sight drawn.
///
/// ```rust,no_run
/// # use aurea::ui::{ListView, Ui};
/// # fn f(ui: &mut Ui<'_>, offset: &mut f32, pick: &mut Option<usize>) -> aurea::AureaResult<()> {
/// let view = aurea::Rect::new(0.0, 0.0, 200.0, 300.0);
/// let mut rows = ListView::new(offset, 1_000, 24.0).selected(pick).begin(ui, 1, view)?;
/// while let Some((ui, row)) = rows.next_row() {
///     let (font, ink) = (ui.theme.font(13.0), ui.theme.palette.text);
///     ui.text_fmt(format_args!("row {}", row.index), row.rect, &font, ink, Default::default())?;
/// }
/// rows.end()?;
/// # Ok(())
/// # }
/// ```
///
/// A pick past the last row goes to the last row.
#[must_use = "a widget does nothing until it is shown"]
pub struct ListView<'v> {
    offset: &'v mut f32,
    count: usize,
    row: f32,
    cell_width: Option<f32>,
    selected: Pick<'v>,
    style: Option<ScrollStyle>,
    reveal: Reveal,
}

/// Where a [`ListView`] keeps what is picked.
enum Pick<'v> {
    None,
    One(&'v mut Option<usize>),
    /// One pick the list holds itself, for a guard that maps it to something else.
    Own(Option<usize>),
    Many(&'v mut Picks),
}

impl Pick<'_> {
    fn contains(&self, index: usize) -> bool {
        match self {
            Self::None => false,
            Self::One(picked) => **picked == Some(index),
            Self::Own(picked) => *picked == Some(index),
            Self::Many(picks) => picks.contains(index),
        }
    }

    fn cursor(&self) -> Option<usize> {
        match self {
            Self::None => None,
            Self::One(picked) => **picked,
            Self::Own(picked) => *picked,
            Self::Many(picks) => picks.cursor(),
        }
    }

    /// A list that shrank: the pick goes to its last row, or none.
    fn keep_below(&mut self, count: usize) {
        match self {
            Self::One(picked) if picked.is_some_and(|at| at >= count) => {
                **picked = count.checked_sub(1);
            }
            Self::Own(picked) if picked.is_some_and(|at| at >= count) => {
                *picked = count.checked_sub(1);
            }
            Self::Many(picks) => picks.keep_below(count),
            _ => {}
        }
    }

    /// Follows the keys; true if the pick changed.
    fn keys<Id: WidgetId>(&mut self, ui: &Ui<'_, Id>, layout: Layout) -> bool {
        match self {
            Self::None => false,
            Self::One(picked) => list_keys(ui, picked, layout),
            Self::Own(picked) => list_keys(ui, picked, layout),
            Self::Many(picks) => many_keys(ui, picks, layout),
        }
    }

    /// Follows a click on `index`; true if the pick changed.
    fn click(&mut self, index: usize, modifiers: Modifiers) -> bool {
        match self {
            Self::None => false,
            Self::One(picked) => picked.replace(index) != Some(index),
            Self::Own(picked) => picked.replace(index) != Some(index),
            Self::Many(picks) => {
                let before = picks.clone();
                if modifiers.shift {
                    picks.extend_to(index);
                } else if modifiers.command() {
                    picks.toggle(index);
                } else {
                    picks.pick(index);
                }
                **picks != before
            }
        }
    }
}

impl<'v> ListView<'v> {
    /// Creates a list of `count` rows, each `row_height` tall. A row is at least one pixel; a NaN
    /// or infinite height counts as one.
    pub fn new(offset: &'v mut f32, count: usize, row_height: f32) -> Self {
        finite_offset(offset);
        Self {
            offset,
            count,
            row: if row_height.is_finite() {
                row_height.max(1.0)
            } else {
                1.0
            },
            cell_width: None,
            selected: Pick::None,
            style: None,
            reveal: Reveal::default(),
        }
    }

    /// How long the bar stays after the content stops moving; 0.9 seconds by default.
    pub fn linger(mut self, linger: Duration) -> Self {
        self.reveal.linger = linger;
        self
    }

    /// Shows the bar whenever the content is taller than the area, not only while it moves.
    pub fn always_show_bar(mut self, always: bool) -> Self {
        self.reveal.always = always;
        self
    }

    /// Lays the items out in cells at least `cell_width` wide, as many to a row as fit, stretched
    /// to fill it.
    pub fn grid(mut self, cell_width: f32) -> Self {
        self.cell_width = Some(cell_width.max(1.0));
        self
    }

    /// Sets the variable that holds the pick.
    pub fn selected(mut self, selected: &'v mut Option<usize>) -> Self {
        self.selected = Pick::One(selected);
        self
    }

    /// [`Self::selected`] with the pick held by the list, read with [`ListRows::picked_index`].
    pub(super) fn own_pick(mut self, picked: Option<usize>) -> Self {
        self.selected = Pick::Own(picked);
        self
    }

    /// Picks several rows into `picks`: a click picks one, shift a range, ctrl or command adds or
    /// takes out one; the arrow keys move with shift, and ctrl or command with A picks all.
    pub fn multi_select(mut self, picks: &'v mut Picks) -> Self {
        self.selected = Pick::Many(picks);
        self
    }

    /// Sets the look; defaults to the theme's.
    pub fn style(mut self, style: ScrollStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// [`Self::begin`] with `row` drawing each row.
    pub fn show<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
        mut row: impl FnMut(&mut Ui<'_, Id>, ListRow) -> AureaResult<()>,
    ) -> AureaResult<Response> {
        let mut rows = self.begin(ui, id, rect)?;
        while let Some((ui, at)) = rows.next_row() {
            row(ui, at)?;
        }
        rows.end()
    }

    /// Begins the list; [`ListRows::next_row`] hands out the rows in sight to draw, and
    /// [`ListRows::end`] takes the clicks.
    pub fn begin<'u, 'a, Id: WidgetId>(
        self,
        ui: &'u mut Ui<'a, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<ListRows<'u, 'a, 'v, Id>> {
        let Self {
            offset,
            count,
            row: height,
            cell_width,
            mut selected,
            style,
            reveal,
        } = self;
        let columns = columns(cell_width, rect.width).min(count.max(1));
        let rows = count.div_ceil(columns);
        selected.keep_below(count);
        let input = ui.interact(id, 1, rect, Sense::Adjust, !matches!(selected, Pick::None));
        let mut changed = false;
        let mut activated = false;
        if input.focused && !matches!(selected, Pick::None) {
            let layout = Layout {
                count,
                columns,
                page: rect.height / height,
            };
            changed |= selected.keys(ui, layout);
            let cursor = selected.cursor();
            activated |= cursor.is_some() && ui.keys().any(|(k, _)| k == KeyCode::Enter);
            if changed && let Some(at) = cursor {
                #[allow(clippy::cast_precision_loss)]
                let top = (at / columns) as f32 * height;
                scroll_into_view(offset, top, top + height, rect.height);
            }
        }
        #[allow(clippy::cast_precision_loss)]
        let content = rows as f32 * height;
        let mut area = ScrollArea::new(offset, content);
        area.reveal = reveal;
        if let Some(style) = style {
            area = area.style(style);
        }
        let ring = ui.eased(id, 1, input).focus;
        // Rows get no hits of their own: a u16 part cannot tell every row apart. The scroll area's
        // part 0 covers the list and is hit over it, so presses and the pointer are read here and
        // matched to rows by position.
        let press = ui.press(id, 0);
        let pointer = ui
            .pointer()
            .filter(|at| ui.state.hovers(Key::new(id, 0), *at));
        let area = area.begin(ui, id, rect)?;
        let seen = visible_rows(area.content, rect, height, rows);
        let mut list = RowList::new(area, selected, press, pointer, ring, input);
        (list.changed, list.activated) = (changed, activated);
        Ok(ListRows {
            list,
            columns,
            height,
            next: seen.start * columns,
            last: count.min(seen.end * columns),
        })
    }
}

/// What the two lists' row guards share: the area, the pick and the press to match to a row.
struct RowList<'u, 'a, 'v, Id: WidgetId> {
    area: Scroll<'u, 'a, 'v, Id>,
    selected: Pick<'v>,
    /// Where the press landed, its click count and modifiers.
    press: Option<(Point, u8, Modifiers)>,
    pointer: Option<Point>,
    ring: f32,
    input: Interaction,
    /// The row under the pointer.
    under: Option<Rect>,
    clicked: Option<(usize, u8, Modifiers)>,
    changed: bool,
    activated: bool,
}

impl<'u, 'a, 'v, Id: WidgetId> RowList<'u, 'a, 'v, Id> {
    fn new(
        area: Scroll<'u, 'a, 'v, Id>,
        selected: Pick<'v>,
        press: Option<PressAt>,
        pointer: Option<Point>,
        ring: f32,
        input: Interaction,
    ) -> Self {
        // a finger selects on the lift, so a drag that scrolls picks nothing
        let press = if area.ui.state.touch_scrolling {
            area.ui
                .state
                .clicked
                .contains(&Key::new(area.id, 0))
                .then_some(area.ui.state.click_at)
                .flatten()
                .map(|at| (at, 1, Modifiers::default()))
        } else {
            press.map(|p| (p.at, p.clicks, p.modifiers))
        };
        Self {
            area,
            selected,
            press,
            pointer,
            ring,
            input,
            under: None,
            clicked: None,
            changed: false,
            activated: false,
        }
    }

    fn row(&mut self, index: usize, at: Rect) -> ListRow {
        ListRow {
            index,
            rect: at,
            picked: self.selected.contains(index),
            hovered: self
                .pointer
                .is_some_and(|p| self.area.rect.contains(p) && at.contains(p)),
        }
    }

    /// Where row `index` ended up, once drawn.
    fn drawn(&mut self, index: usize, at: Rect, hovered: bool) {
        if hovered {
            self.under = Some(at);
        }
        if let Some((point, clicks, modifiers)) = self.press
            && at.contains(point)
        {
            self.clicked = Some((index, clicks, modifiers));
        }
    }

    fn is_open(&self) -> bool {
        self.area.outer.is_some()
    }

    /// Takes the click, after the area ended.
    fn pick(&mut self, mut response: Response) -> AureaResult<Response> {
        let id = self.area.id;
        let rect = self.area.rect;
        let ui = &mut *self.area.ui;
        ui.state.track_rows(Key::new(id, 0), self.under);
        FocusRing::new(ui.theme, ui.theme.radius, self.ring).paint(ui, rect)?;
        let row_clicked = self.clicked.map(|(i, ..)| i);
        if let Some((i, clicks, modifiers)) = self.clicked
            && !matches!(self.selected, Pick::None)
        {
            self.changed |= self.selected.click(i, modifiers);
            self.activated |= clicks >= 2;
            ui.state.give_focus(Some(Key::new(id, 1)));
        }
        response.row_clicked = row_clicked;
        if self.changed {
            ui.mark_changed();
        }
        response.changed |= self.changed;
        response.activated = self.activated;
        response.focused = self.input.focused;
        Ok(response)
    }
}

/// A [`ListView`] being drawn, from [`ListView::begin`].
///
/// ```rust,no_run
/// # use aurea::ui::{Button, ListView, Ui};
/// # fn f(ui: &mut Ui<'_>, offset: &mut f32) -> aurea::AureaResult<()> {
/// let view = aurea::Rect::new(0.0, 0.0, 200.0, 300.0);
/// let mut rows = ListView::new(offset, 1_000, 32.0).begin(ui, 1, view)?;
/// while let Some((ui, row)) = rows.next_row() {
///     if row.hovered {
///         ui.fill(row.rect, ui.theme.palette.hover)?;
///     }
///     let id = 100 + row.index as u32;
///     Button::new("Open").show(ui, id, row.rect.inset(2.0))?;
/// }
/// rows.end()?;
/// # Ok(())
/// # }
/// ```
///
/// [`Self::end`] takes the click and draws the bar. Dropping it, as an early `?` does, does the
/// same and only loses the [`Response`].
#[must_use = "the list ends as soon as this is dropped"]
pub struct ListRows<'u, 'a, 'v, Id: WidgetId = u32> {
    list: RowList<'u, 'a, 'v, Id>,
    columns: usize,
    height: f32,
    next: usize,
    last: usize,
}

impl<'a, Id: WidgetId> ListRows<'_, 'a, '_, Id> {
    /// The next row in sight, and the [`Ui`] to draw it with; `None` after the last.
    pub fn next_row(&mut self) -> Option<(&mut Ui<'a, Id>, ListRow)> {
        if self.next >= self.last {
            return None;
        }
        let index = self.next;
        self.next += 1;
        let content = self.list.area.content;
        #[allow(clippy::cast_precision_loss)]
        let width = content.width / self.columns as f32;
        #[allow(clippy::cast_precision_loss)]
        let at = Rect::new(
            content.x + (index % self.columns) as f32 * width,
            content.y + (index / self.columns) as f32 * self.height,
            width,
            self.height,
        );
        let row = self.list.row(index, at);
        self.list.drawn(index, at, row.hovered);
        Some((self.list.area.ui, row))
    }

    /// Ends the list. A click on a row is taken for the rows handed out so far.
    pub fn end(mut self) -> AureaResult<Response> {
        self.finish()
    }

    pub(super) fn finish(&mut self) -> AureaResult<Response> {
        let response = self.list.area.finish()?;
        self.list.pick(response)
    }

    pub(super) fn ui(&mut self) -> &mut Ui<'a, Id> {
        self.list.area.ui
    }

    /// The pick of an [`ListView::own_pick`] list.
    pub(super) fn picked_index(&self) -> Option<usize> {
        self.list.selected.cursor()
    }
}

impl<Id: WidgetId> fmt::Debug for ListRows<'_, '_, '_, Id> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListRows").finish_non_exhaustive()
    }
}

impl<Id: WidgetId> Drop for ListRows<'_, '_, '_, Id> {
    fn drop(&mut self) {
        // the area lifts its own clip in a panic
        if self.list.is_open()
            && !thread::panicking()
            && let Err(e) = self.finish()
        {
            log::warn!("list: {e}");
        }
    }
}

#[derive(Clone, Copy)]
struct Layout {
    count: usize,
    columns: usize,
    page: f32,
}

fn columns(cell_width: Option<f32>, width: f32) -> usize {
    match cell_width {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Some(cell) => ((width / cell).floor() as usize).max(1),
        None => 1,
    }
}

fn list_keys<Id: WidgetId>(ui: &Ui<'_, Id>, picked: &mut Option<usize>, layout: Layout) -> bool {
    let Layout {
        count,
        columns,
        page,
    } = layout;
    if count == 0 {
        return false;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let page = (page.floor() as usize).max(1) * columns;
    let before = *picked;
    for (key, _) in ui.keys() {
        step_key(key, picked, columns, page, count - 1);
    }
    *picked != before
}

/// Moves the cursor for `key`. Returns whether the key moves a list cursor at all.
fn step_key(
    key: KeyCode,
    picked: &mut Option<usize>,
    columns: usize,
    page: usize,
    last: usize,
) -> bool {
    let at = picked.unwrap_or(0);
    *picked = Some(match key {
        KeyCode::Down | KeyCode::Right if picked.is_none() => 0,
        KeyCode::Down => (at + columns).min(last),
        KeyCode::Up => at.saturating_sub(columns),
        KeyCode::Right if columns > 1 => (at + 1).min(last),
        KeyCode::Left if columns > 1 => at.saturating_sub(1),
        KeyCode::PageDown => (at + page).min(last),
        KeyCode::PageUp => at.saturating_sub(page),
        KeyCode::Home => 0,
        KeyCode::End => last,
        _ => return false,
    });
    true
}

/// The keys of a list that picks several: the arrows move the cursor, picking it alone or, with
/// shift, the rows from the last click to it.
fn many_keys<Id: WidgetId>(ui: &Ui<'_, Id>, picks: &mut Picks, layout: Layout) -> bool {
    let before = picks.clone();
    if ui
        .keys()
        .any(|(key, modifiers)| key == KeyCode::A && modifiers.command())
    {
        picks.pick_all(layout.count);
    }
    let Layout {
        count,
        columns,
        page,
    } = layout;
    if count == 0 {
        return *picks != before;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let page = (page.floor() as usize).max(1) * columns;
    let mut cursor = picks.cursor();
    // Each key picks its row, also when the cursor stays, with its own shift.
    for (key, modifiers) in ui.keys() {
        if step_key(key, &mut cursor, columns, page, count - 1)
            && let Some(at) = cursor
        {
            if ui.state.with_sticky(modifiers).shift {
                picks.extend_to(at);
            } else {
                picks.pick(at);
            }
        }
    }
    *picks != before
}

/// The rows of a list `height` apart, its top at `content`, that meet `view`.
pub fn visible_rows(content: Rect, view: Rect, height: f32, count: usize) -> Range<usize> {
    if count == 0 || height <= 0.0 {
        return 0..0;
    }
    let first = ((view.y - content.y) / height).floor().max(0.0);
    let last = ((view.bottom() - content.y) / height).ceil().max(0.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (first, last) = (first as usize, last as usize);
    first.min(count)..last.min(count)
}

impl<Id: WidgetId> Widget<Id> for ScrollArea<'_> {
    fn show(self, ui: &mut Ui<'_, Id>, id: Id, rect: Rect) -> AureaResult<Response> {
        ScrollArea::show(self, ui, id, rect, |_, _, _| Ok(())).map(|(r, ())| r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::Slider;

    struct Touch {
        rig: Rig,
        offset: f32,
        clicks: usize,
        value: f32,
    }

    impl Touch {
        fn new() -> Self {
            let mut rig = Rig::new(200, 100).still();
            rig.state.touch_scrolling = true;
            let mut touch = Self {
                rig,
                offset: 0.0,
                clicks: 0,
                value: 0.0,
            };
            touch.frame();
            touch
        }

        fn frame(&mut self) {
            self.rig.frame(|ui| {
                ScrollArea::new(&mut self.offset, 500.0)
                    .show(
                        ui,
                        1,
                        Rect::new(0.0, 0.0, 200.0, 100.0),
                        |ui, content, _| {
                            if Button::new("Row")
                                .show(ui, 2, Rect::new(10.0, content.y + 10.0, 100.0, 30.0))?
                                .clicked
                            {
                                self.clicks += 1;
                            }
                            Slider::new(&mut self.value, 0.0..=1.0).show(
                                ui,
                                3,
                                Rect::new(10.0, content.y + 60.0, 100.0, 25.0),
                            )?;
                            Ok(())
                        },
                    )
                    .expect("scroll");
            });
        }

        fn button(&mut self, x: f64, y: f64, pressed: bool) {
            self.rig.button(x, y, pressed);
            if !pressed {
                self.rig.send(WindowEvent::MouseExited);
            }
            self.frame();
        }

        fn drag(&mut self, x: f64, y: f64) {
            self.rig.drag_to(x, y);
            self.frame();
        }
    }

    #[test]
    fn finger_drag_scrolls_without_clicking_a_row() {
        let mut touch = Touch::new();
        touch.button(30.0, 25.0, true);
        touch.drag(30.0, -15.0);
        assert_eq!(touch.offset, 40.0);
        touch.button(30.0, -15.0, false);
        assert_eq!(touch.clicks, 0);
        assert!(touch.rig.state.scroll_drag.is_none());
    }

    #[cfg(feature = "accessibility")]
    #[test]
    fn an_overflowing_area_reads_as_a_scroll_bar_with_its_place() {
        let mut touch = Touch::new();
        touch.rig.state.set_accessibility_snapshots(true);
        touch.frame();
        let tree = touch.rig.state.accessibility_snapshot();
        assert!(
            tree.nodes()
                .any(|n| n.role() == Role::ScrollBar && n.value().is_some()),
            "{tree:?}"
        );
    }

    #[test]
    fn a_flick_carries_on_after_the_finger_lifts_and_a_press_catches_it() {
        let mut touch = Touch::new();
        touch.rig.state.set_reduced_motion(false);
        touch.button(150.0, 60.0, true);
        // 20 px each 10 ms: a flick of about 2000 px a second
        for y in [40.0, 20.0] {
            touch.rig.advance(Duration::from_millis(10));
            touch.drag(150.0, y);
        }
        touch.button(150.0, 20.0, false);
        let lifted = touch.offset;
        touch.rig.advance(Duration::from_millis(20));
        touch.frame();
        assert!(touch.offset > lifted, "{} after {lifted}", touch.offset);
        assert!(touch.rig.state.scroll_fling.is_some(), "still moving");
        touch.button(150.0, 50.0, true);
        let caught = touch.offset;
        touch.rig.advance(Duration::from_millis(20));
        touch.frame();
        assert_eq!(touch.offset, caught);
    }

    #[test]
    fn a_flick_stops_when_its_area_is_not_drawn() {
        let mut touch = Touch::new();
        touch.rig.state.set_reduced_motion(false);
        touch.button(150.0, 60.0, true);
        for y in [40.0, 20.0] {
            touch.rig.advance(Duration::from_millis(10));
            touch.drag(150.0, y);
        }
        touch.button(150.0, 20.0, false);
        assert!(touch.rig.state.scroll_fling.is_some(), "thrown");
        touch.rig.frame(|_| {});
        let hidden = touch.offset;
        touch.rig.advance(Duration::from_millis(50));
        touch.frame();
        assert_eq!(touch.offset, hidden);
    }

    #[test]
    fn a_finger_that_rests_before_lifting_throws_nothing() {
        let mut touch = Touch::new();
        touch.rig.state.set_reduced_motion(false);
        touch.button(150.0, 60.0, true);
        touch.drag(150.0, 40.0);
        touch.drag(150.0, 20.0);
        touch.rig.advance(Duration::from_millis(100));
        touch.button(150.0, 20.0, false);
        let lifted = touch.offset;
        touch.rig.advance(Duration::from_millis(20));
        touch.frame();
        assert_eq!(touch.offset, lifted);
    }

    #[test]
    fn a_finger_tap_still_clicks_and_sliders_still_adjust() {
        let mut touch = Touch::new();
        touch.button(30.0, 25.0, true);
        touch.button(30.0, 25.0, false);
        assert_eq!(touch.clicks, 1);
        touch.button(20.0, 72.0, true);
        touch.drag(90.0, 72.0);
        touch.button(90.0, 72.0, false);
        assert!(touch.value > 0.5);
        assert_eq!(touch.offset, 0.0);
    }

    #[test]
    fn mobile_list_drag_does_not_select_a_row() {
        let mut grid = Grid::new();
        grid.rig.state.touch_scrolling = true;
        grid.frame();
        grid.rig.button(25.0, 75.0, true);
        grid.frame();
        assert_eq!(grid.picked, None);
        grid.rig.drag_to(25.0, 15.0);
        grid.frame();
        assert!(grid.offset > 0.0);
        grid.rig.button(25.0, 15.0, false);
        grid.rig.send(WindowEvent::MouseExited);
        grid.frame();
        assert_eq!(grid.picked, None);
        grid.click(25.0, 15.0, 1);
        assert!(grid.picked.is_some());
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn several_rows_pick_with_shift_and_command() {
        use crate::ui::Picks;
        use crate::ui::rig::key_down;
        let mut rig = Rig::new(200, 100);
        let (mut offset, mut picks) = (0.0, Picks::new());
        let mut frame = |rig: &mut Rig, picks: &mut Picks| {
            rig.frame(|ui| {
                ListView::new(&mut offset, 10, ROW)
                    .multi_select(picks)
                    .show(ui, 1, Rect::new(0.0, 0.0, 200.0, 100.0), |_, _| Ok(()))
                    .expect("list");
            });
        };
        let none = Modifiers::default();
        let apple = cfg!(any(target_os = "macos", target_os = "ios"));
        let command = Modifiers {
            ctrl: !apple,
            meta: apple,
            ..none
        };
        let shift = Modifiers {
            shift: true,
            ..none
        };
        frame(&mut rig, &mut picks);
        for (row, modifiers) in [(1.0, none), (3.0, shift), (2.0, command)] {
            for pressed in [true, false] {
                rig.send(WindowEvent::MouseButton {
                    button: MouseButton::Left,
                    pressed,
                    modifiers,
                    x: 10.0,
                    y: row * f64::from(ROW) + 5.0,
                    click_count: 1,
                    time: Default::default(),
                    pointer: PointerKind::Mouse,
                });
                frame(&mut rig, &mut picks);
            }
        }
        assert_eq!(picks.ranges(), [1..2, 3..4]);
        rig.send(key_down(KeyCode::A, command));
        frame(&mut rig, &mut picks);
        assert_eq!(picks.ranges(), [0..10]);
        rig.send(key_down(KeyCode::Down, none));
        frame(&mut rig, &mut picks);
        assert_eq!(picks.ranges(), [3..4]);
        rig.send(key_down(KeyCode::End, shift));
        frame(&mut rig, &mut picks);
        assert_eq!(picks.ranges(), [3..10]);
        // a plain key on the last row still leaves one row
        rig.send(key_down(KeyCode::Down, none));
        frame(&mut rig, &mut picks);
        assert_eq!(picks.ranges(), [9..10]);
    }

    #[test]
    fn a_scrolled_list_shows_the_rows_it_overlaps() {
        // a view `height` tall, `top` pixels down a list of `count` rows `row` tall
        let visible_range = |count, row, top, height| {
            visible_rows(
                Rect::new(0.0, 0.0, 0.0, 0.0),
                Rect::new(0.0, top, 0.0, height),
                row,
                count,
            )
        };
        assert_eq!(
            visible_range(100, 20.0, 0.0, 50.0),
            0..3,
            "bottom row partly"
        );
        assert_eq!(visible_range(100, 20.0, 30.0, 50.0), 1..4, "top row partly");
        assert_eq!(visible_range(100, 20.0, 40.0, 40.0), 2..4, "whole rows");
        assert_eq!(
            visible_range(5, 20.0, 60.0, 100.0),
            3..5,
            "clamped to count"
        );
        assert_eq!(
            visible_range(5, 20.0, 500.0, 100.0),
            5..5,
            "scrolled past the end"
        );
        assert_eq!(visible_range(0, 20.0, 0.0, 100.0), 0..0, "empty");
        assert_eq!(
            visible_range(5, 20.0, -30.0, 100.0),
            0..4,
            "pulled above the top"
        );
    }

    #[test]
    fn the_wheel_axis_is_the_larger_one() {
        let kept = |x, y| dominant_axis(Point::new(x, y));
        assert_eq!(kept(3.0, -2.0), Point::new(3.0, 0.0));
        assert_eq!(kept(-1.0, 4.0), Point::new(0.0, 4.0));
        assert_eq!(kept(-5.0, 5.0), Point::new(0.0, 5.0), "a tie goes down");
    }

    #[test]
    fn only_rows_in_sight_are_visited() {
        let content = Rect::new(0.0, -95.0, 100.0, 2000.0);
        let view = Rect::new(0.0, 0.0, 100.0, 50.0);
        assert_eq!(visible_rows(content, view, 20.0, 100), 4..8);
        assert_eq!(visible_rows(content, view, 20.0, 5), 4..5);
        assert_eq!(visible_rows(content, view, 20.0, 0), 0..0);
    }

    #[test]
    fn bringing_into_view_moves_the_least() {
        let mut offset = 100.0;
        scroll_into_view(&mut offset, 120.0, 140.0, 50.0);
        assert_eq!(offset, 100.0, "already in sight");
        scroll_into_view(&mut offset, 160.0, 180.0, 50.0);
        assert_eq!(offset, 130.0, "bottom edge lines up");
        scroll_into_view(&mut offset, 40.0, 60.0, 50.0);
        assert_eq!(offset, 40.0, "top edge lines up");
    }

    use crate::Rect;
    use crate::ui::rig::{Rig, mouse_move};
    use crate::ui::{Button, ListView, ScrollArea, ScrollStyle};
    use crate::window::{KeyCode, Modifiers, MouseButton, PointerKind, WindowEvent};

    struct Grid {
        rig: Rig,
        offset: f32,
        picked: Option<usize>,
        activated: bool,
    }

    impl Grid {
        fn new() -> Self {
            let mut grid = Self {
                rig: Rig::new(200, 100),
                offset: 0.0,
                picked: None,
                activated: false,
            };
            grid.frame();
            grid
        }

        fn frame(&mut self) {
            self.activated = self.rig.frame(|ui| {
                let count = if ui.state.touch_scrolling { 100 } else { 10 };
                ListView::new(&mut self.offset, count, ROW)
                    .grid(50.0)
                    .selected(&mut self.picked)
                    .show(ui, 1, Rect::new(0.0, 0.0, 200.0, 100.0), |_, _| Ok(()))
                    .expect("grid")
                    .activated
            });
        }

        fn click(&mut self, x: f64, y: f64, clicks: u8) {
            for pressed in [true, false] {
                self.rig.send(WindowEvent::MouseButton {
                    button: MouseButton::Left,
                    pressed,
                    modifiers: Modifiers::default(),
                    x,
                    y,
                    click_count: clicks,
                    time: Default::default(),
                    pointer: PointerKind::Mouse,
                });
                self.frame();
                if pressed && self.activated {
                    return;
                }
            }
        }

        fn key(&mut self, key: KeyCode) {
            self.rig.key(key);
            self.frame();
        }
    }

    #[test]
    fn down_in_a_row_without_end_goes_to_the_last_item() {
        let mut rig = Rig::new(200, 100);
        let (mut offset, mut picked) = (0.0, Some(1));
        let mut frame = |rig: &mut Rig, picked: &mut Option<usize>| {
            rig.frame(|ui| {
                // no cell width: every item fits in one row
                ListView::new(&mut offset, 3, ROW)
                    .grid(0.0)
                    .selected(picked)
                    .show(ui, 1, Rect::new(0.0, 0.0, 200.0, 100.0), |_, _| Ok(()))
                    .expect("grid");
            });
        };
        frame(&mut rig, &mut picked);
        rig.key(KeyCode::Tab);
        frame(&mut rig, &mut picked);
        rig.key(KeyCode::Down);
        frame(&mut rig, &mut picked);
        assert_eq!(picked, Some(2), "clamped to the last item, as in any grid");
    }

    #[test]
    fn a_grid_picks_by_cell_and_walks_rows_and_columns() {
        let mut g = Grid::new();
        g.click(130.0, 30.0, 1);
        assert_eq!(g.picked, Some(6), "second row, third cell");
        assert!(!g.activated, "a single click only picks");
        g.key(KeyCode::Right);
        assert_eq!(g.picked, Some(7));
        g.key(KeyCode::Down);
        assert_eq!(g.picked, Some(9), "clamped to the last item");
        g.key(KeyCode::Up);
        assert_eq!(g.picked, Some(5));
    }

    #[test]
    fn a_double_click_or_enter_activates() {
        let mut g = Grid::new();
        g.click(30.0, 10.0, 2);
        assert!(g.activated, "double click");
        assert_eq!(g.picked, Some(0));
        g.frame();
        assert!(!g.activated, "once");
        g.key(KeyCode::Enter);
        assert!(g.activated, "Enter on the pick");
    }

    const LIST: Rect = Rect::new(0.0, 0.0, 200.0, 100.0);
    const AREA: Rect = Rect::new(220.0, 0.0, 100.0, 100.0);
    const ROW: f32 = 20.0;

    struct Scene {
        rig: Rig,
        list: f32,
        area: f32,
        count: usize,
        picked: Option<usize>,
        pressed: u32,
        clicks: Vec<(usize, bool)>,
        step: f32,
        /// A card drawn over the list, after it.
        card: bool,
    }

    impl Scene {
        fn new() -> Self {
            let mut scene = Self {
                rig: Rig::new(340, 200).still(),
                list: 0.0,
                area: 0.0,
                count: 1000,
                picked: None,
                pressed: 0,
                clicks: Vec::new(),
                step: ROW,
                card: false,
            };
            scene.frame();
            scene
        }

        fn frame(&mut self) {
            self.rig.frame(|ui| {
                let style = ScrollStyle {
                    smooth: false,
                    step: self.step,
                    ..ScrollStyle::new(ui.theme)
                };
                let list = ListView::new(&mut self.list, self.count, ROW)
                    .selected(&mut self.picked)
                    .style(style)
                    .show(ui, 1, LIST, |ui, row| {
                        ui.fill(row.rect, ui.theme.palette.surface)
                    })
                    .expect("list");
                if let Some(row) = list.row_clicked {
                    self.clicks.push((row, list.changed));
                }
                let pressed = &mut self.pressed;
                ScrollArea::new(&mut self.area, 300.0)
                    .style(style)
                    .show(ui, 2, AREA, |ui, content, _| {
                        let at = Rect::new(content.x, content.y, 80.0, 30.0);
                        if Button::new("Top").show(ui, 3, at)?.clicked {
                            *pressed += 1;
                        }
                        Ok(())
                    })
                    .expect("area");
                if self.card {
                    ui.interact(9, 0, Rect::new(20.0, 20.0, 120.0, 60.0), Sense::Hover, true);
                }
            });
        }

        fn at(&mut self, x: f32, y: f32) {
            self.rig.at(x, y);
        }

        fn button(&mut self, x: f32, y: f32, pressed: bool) {
            self.rig.at(x, y);
            self.rig.button(x, y, pressed);
            self.frame();
        }

        fn wheel(&mut self, x: f32, y: f32, notches: f64) {
            self.rig.wheel(x, y, 0.0, notches);
            self.frame();
            self.frame();
        }

        fn key(&mut self, key: KeyCode) {
            self.rig.key(key);
            self.frame();
        }
    }

    #[test]
    fn the_wheel_scrolls_what_is_under_the_pointer() {
        let mut rig = Scene::new();
        rig.wheel(50.0, 50.0, -3.0);
        assert_eq!(rig.list, 60.0);
        assert_eq!(rig.area, 0.0, "the other area stays");
        rig.wheel(50.0, 50.0, 10.0);
        assert_eq!(rig.list, 0.0, "not past the top");
        rig.wheel(250.0, 50.0, -100.0);
        assert_eq!(rig.area, 200.0, "not past the bottom");
    }

    #[test]
    fn a_card_over_a_list_keeps_the_wheel_from_it() {
        let mut rig = Scene::new();
        rig.wheel(50.0, 50.0, -1.0);
        rig.card = true;
        rig.frame();
        rig.wheel(50.0, 50.0, -3.0);
        assert_eq!(rig.list, 20.0, "the card is on top");
        rig.wheel(160.0, 50.0, -3.0);
        assert_eq!(rig.list, 80.0, "beside the card the list scrolls");
    }

    #[test]
    fn a_page_setting_scrolls_a_view_a_notch() {
        let mut rig = Scene::new();
        rig.step = f32::INFINITY;
        rig.wheel(250.0, 50.0, -1.0);
        assert_eq!(rig.area, AREA.height);
        rig.step = 0.0;
        rig.wheel(250.0, 50.0, -1.0);
        assert_eq!(rig.area, AREA.height, "0 lines does not scroll");
    }

    #[test]
    fn a_click_picks_the_row_under_it_as_scrolled() {
        let mut rig = Scene::new();
        rig.wheel(50.0, 50.0, -5.0);
        rig.button(50.0, 30.0, true);
        rig.button(50.0, 30.0, false);
        assert_eq!(rig.picked, Some(6), "100 px scrolled, then the second row");
    }

    #[test]
    fn what_scrolled_out_takes_no_clicks() {
        let mut rig = Scene::new();
        rig.wheel(250.0, 50.0, -1.0);
        rig.button(240.0, 5.0, true);
        rig.button(240.0, 5.0, false);
        assert_eq!(rig.pressed, 1, "still partly in sight");
        rig.wheel(250.0, 50.0, -2.0);
        rig.button(240.0, 5.0, true);
        rig.button(240.0, 5.0, false);
        assert_eq!(rig.pressed, 1, "gone above the area");
    }

    #[test]
    fn rows_far_apart_are_told_apart() {
        let mut rig = Scene::new();
        rig.count = 100_000;
        rig.list = 53_248.0 * ROW;
        rig.frame();
        rig.button(50.0, 10.0, true);
        rig.button(50.0, 10.0, false);
        assert_eq!(rig.picked, Some(53_248), "the top row, not row 0");
        rig.list = 0.0;
        rig.button(50.0, 10.0, true);
        rig.button(50.0, 10.0, false);
        assert_eq!(rig.picked, Some(0));
    }

    #[test]
    fn clicking_the_pick_reports_the_row_without_a_change() {
        let mut rig = Scene::new();
        rig.picked = Some(2);
        rig.button(50.0, 50.0, true);
        rig.button(50.0, 50.0, false);
        assert_eq!(rig.clicks, vec![(2, false)]);
        assert_eq!(rig.picked, Some(2));
    }

    #[test]
    fn keys_move_the_pick_and_keep_it_in_sight() {
        let mut rig = Scene::new();
        rig.button(50.0, 10.0, true);
        rig.button(50.0, 10.0, false);
        assert_eq!(rig.picked, Some(0));
        for _ in 0..7 {
            rig.key(KeyCode::Down);
        }
        assert_eq!(rig.picked, Some(7));
        assert_eq!(rig.list, 60.0, "row 7 lines up with the bottom");
        rig.key(KeyCode::End);
        assert_eq!(rig.picked, Some(999));
        assert_eq!(rig.list, 19_900.0);
    }

    #[test]
    fn a_pick_past_the_row_count_is_clamped_and_an_empty_list_has_none() {
        let mut rig = Scene::new();
        rig.count = 10;
        rig.picked = Some(50);
        rig.frame();
        assert_eq!(rig.picked, Some(9), "the last row");
        rig.count = 0;
        rig.picked = Some(3);
        rig.frame();
        assert_eq!(rig.picked, None, "no rows, no pick");
    }

    #[test]
    fn enter_on_a_list_with_no_rows_does_not_activate() {
        let mut rig = Rig::<u8>::new(200, 100).still();
        let mut picked = Some(3);
        let mut offset = 0.0_f32;
        let area = Rect::new(0.0, 0.0, 100.0, 100.0);
        rig.state.focus(1, 1);
        let activated = rig.frame(|ui| {
            ListView::new(&mut offset, 0, 20.0)
                .selected(&mut picked)
                .show(ui, 1, area, |_, _| Ok(()))
                .expect("list")
                .activated
        });
        assert!(!activated);
        rig.key(KeyCode::Enter);
        let activated = rig.frame(|ui| {
            ListView::new(&mut offset, 0, 20.0)
                .selected(&mut picked)
                .show(ui, 1, area, |_, _| Ok(()))
                .expect("list")
                .activated
        });
        assert!(!activated, "Enter on no row");
    }

    #[test]
    fn the_bar_drags() {
        let mut rig = Scene::new();
        rig.button(196.0, 2.0, true);
        rig.button(196.0, 2.0, true);
        rig.at(196.0, 100.0);
        rig.frame();
        rig.button(196.0, 100.0, false);
        assert_eq!(rig.list, 19_900.0, "dragged to the end");
    }

    use std::cell::Cell;

    /// Draws a list of rows over the canvas, and a dialog's backdrop over it when `modal`.
    fn draw_list(ui: &mut Ui<'_, u8>, hovered: &Cell<bool>, modal: bool) {
        let mut offset = 0.0;
        ListView::new(&mut offset, 100, 30.0)
            .show(ui, 50, Rect::new(0.0, 0.0, 600.0, 400.0), |ui, row| {
                if row.index == 0 {
                    hovered.set(row.hovered);
                }
                ui.fill(row.rect, ui.theme.palette.surface)
            })
            .expect("list");
        if modal {
            let _ = crate::ui::Dialog::new("Sure?")
                .buttons(&["No", "Yes"])
                .show(ui, |i| u8::try_from(i).unwrap_or(0))
                .expect("dialog");
        }
    }

    #[test]
    fn a_move_to_another_row_asks_for_a_frame_and_one_within_a_row_does_not() {
        let hovered = Cell::new(false);
        let mut rig = Rig::new(600, 400).still();
        rig.frame(|ui| draw_list(ui, &hovered, false));
        for (y, on_first) in [(10.0, true), (40.0, false), (10.0, true)] {
            assert!(rig.send(mouse_move(20.0, y, 0)));
            rig.frame(|ui| draw_list(ui, &hovered, false));
            rig.frame(|ui| draw_list(ui, &hovered, false));
            assert_eq!(hovered.get(), on_first);
            assert!(!rig.send(mouse_move(24.0, y + 5.0, 0)));
        }
    }

    /// Whether row 0 is hovered with the pointer at `(x, y)` over a list, after two frames.
    fn row_hovered(rig: &mut Rig, modal: bool, x: f32, y: f32) -> bool {
        let hovered = Cell::new(false);
        rig.at(x, y);
        for _ in 0..2 {
            rig.frame(|ui| draw_list(ui, &hovered, modal));
        }
        hovered.get()
    }

    /// Whether a plain button at the corner is hovered with the pointer there, after two frames.
    fn button_hovered(rig: &mut Rig, modal: bool) -> bool {
        let hovered = Cell::new(false);
        rig.at(10.0, 10.0);
        for _ in 0..2 {
            rig.frame(|ui| {
                let button = Button::new("Under")
                    .show(ui, 60, Rect::new(0.0, 0.0, 100.0, 40.0))
                    .expect("button");
                hovered.set(button.hovered);
                if modal {
                    let _ = crate::ui::Dialog::new("Sure?")
                        .buttons(&["No", "Yes"])
                        .show(ui, |i| u8::try_from(i).unwrap_or(0))
                        .expect("dialog");
                }
            });
        }
        hovered.get()
    }

    #[test]
    fn a_backdrop_over_a_list_keeps_its_rows_unhovered() {
        let mut rig = Rig::new(600, 400).still();
        assert!(row_hovered(&mut rig, false, 10.0, 10.0), "a row is hovered");
        assert!(
            !row_hovered(&mut rig, true, 10.0, 10.0),
            "not under a modal's backdrop"
        );
    }

    #[test]
    fn a_backdrop_over_a_plain_button_keeps_it_unhovered() {
        let mut rig = Rig::new(600, 400).still();
        assert!(button_hovered(&mut rig, false), "a button is hovered");
        assert!(!button_hovered(&mut rig, true), "not under a backdrop");
    }

    /// The bar's shown value after two frames of a list with the pointer at `(x, y)`.
    fn bar_shown(rig: &mut Rig, modal: bool, x: f32, y: f32) -> f32 {
        let mut offset = 0.0;
        let shown = Cell::new(0.0);
        rig.at(x, y);
        for _ in 0..2 {
            rig.frame(|ui| {
                ScrollArea::new(&mut offset, 1000.0)
                    .show(ui, 50, Rect::new(0.0, 0.0, 600.0, 400.0), |_, _, _| Ok(()))
                    .expect("area");
                if modal {
                    let _ = crate::ui::Dialog::new("Sure?")
                        .buttons(&["No", "Yes"])
                        .show(ui, |i| u8::try_from(i).unwrap_or(0))
                        .expect("dialog");
                }
                shown.set(ui.animated(50, 0, SHOWN).unwrap_or(0.0));
            });
        }
        shown.get()
    }

    #[test]
    fn a_backdrop_keeps_a_scroll_bar_hidden_near_its_edge() {
        let mut rig = Rig::new(600, 400).still();
        assert_eq!(bar_shown(&mut rig, false, 590.0, 200.0), 1.0, "bar shows");
        assert_eq!(
            bar_shown(&mut rig, true, 590.0, 200.0),
            0.0,
            "bar stays hidden under a modal"
        );
    }

    const CONTENT: f32 = 10_000.0;

    struct Eased {
        rig: Rig,
        offset: f32,
    }

    impl Eased {
        fn new() -> Self {
            let mut eased = Self {
                rig: Rig::new(120, 120),
                offset: 0.0,
            };
            eased.draw(false, |_, _| {});
            eased
        }

        /// Draws one frame after `edit`, with the area jumping if asked, and returns the offset
        /// shown.
        fn draw(&mut self, jump: bool, edit: impl FnOnce(&mut Ui<'_, u8>, &mut f32)) -> f32 {
            let mut shown = 0.0;
            // a frame's worth of time, so an ease has moved
            self.rig.advance(Duration::from_millis(16));
            self.rig.frame(|ui| {
                edit(ui, &mut self.offset);
                let mut area = ScrollArea::new(&mut self.offset, CONTENT);
                if jump {
                    area = area.jump();
                }
                area.show(ui, 1, VIEW, |_, content, _| {
                    shown = VIEW.y - content.y;
                    Ok(())
                })
                .expect("area");
            });
            shown
        }
    }

    const VIEW: Rect = Rect::new(0.0, 0.0, 100.0, 100.0);

    #[test]
    fn a_jump_lands_at_once() {
        let mut rig = Eased::new();
        let eased = rig.draw(false, |_, o| *o = 60.0);
        assert!(eased > 0.0 && eased < 60.0, "an ease starts: {eased}");
        let mut rig = Eased::new();
        assert_eq!(rig.draw(true, |_, o| *o = 60.0), 60.0);
    }

    #[test]
    fn a_shift_keeps_the_eased_and_target_values_equal() {
        let mut rig = Eased::new();
        rig.draw(true, |_, o| *o = 300.0);
        let shown = rig.draw(false, |ui, o| ScrollArea::shift(ui, 1, o, -120.0));
        assert_eq!(rig.offset, 180.0);
        assert_eq!(shown, 180.0, "no ease from the old place");
    }

    #[test]
    fn a_long_change_snaps_to_within_one_view() {
        let mut rig = Eased::new();
        let shown = rig.draw(false, |_, o| *o = 5000.0);
        assert!(
            (5000.0 - shown).abs() <= VIEW.height,
            "within a view of the target: {shown}"
        );
        assert!(shown < 5000.0, "the rest still eases");
    }

    #[test]
    fn a_drag_from_inside_pulls_past_the_edge_until_let_go() {
        let mut rig = Rig::new(120, 160);
        let frame = |rig: &mut Rig, offset: &mut f32| {
            rig.frame(|ui| {
                let style = ScrollStyle {
                    smooth: false,
                    ..ScrollStyle::new(ui.theme)
                };
                ScrollArea::new(offset, CONTENT)
                    .style(style)
                    .show(ui, 1, VIEW, |ui, content, _| {
                        let at = Rect::new(content.x, content.y + 40.0, 80.0, 20.0);
                        ui.interact(3, 0, at, Sense::Click, true);
                        Ok(())
                    })
                    .expect("area");
            });
        };
        let mut offset = 0.0_f32;
        rig.at(50.0, 50.0);
        frame(&mut rig, &mut offset);
        rig.button(50.0, 50.0, true);
        frame(&mut rig, &mut offset);
        assert_eq!(offset, 0.0, "a press alone does not pull");

        // held 40 px below the area: a quarter of that a frame
        rig.drag_to(50.0, 140.0);
        frame(&mut rig, &mut offset);
        assert_eq!(offset, 10.0);
        frame(&mut rig, &mut offset);
        frame(&mut rig, &mut offset);
        assert_eq!(offset, 30.0, "keeps pulling while held");

        rig.button(50.0, 140.0, false);
        frame(&mut rig, &mut offset);
        let released = offset;
        frame(&mut rig, &mut offset);
        assert_eq!(offset, released, "let go, no more pull");
    }

    #[test]
    fn a_drag_past_the_edge_pulls_once_and_the_content_can_see_it() {
        let mut rig = Rig::new(120, 160);
        let mut seen = Vec::new();
        let frame = |rig: &mut Rig, offset: &mut f32, seen: &mut Vec<bool>| {
            rig.frame(|ui| {
                let style = ScrollStyle {
                    smooth: false,
                    ..ScrollStyle::new(ui.theme)
                };
                ScrollArea::new(offset, CONTENT)
                    .style(style)
                    .show(ui, 1, VIEW, |ui, content, _| {
                        let at = Rect::new(content.x, content.y + 40.0, 80.0, 20.0);
                        ui.interact(3, 0, at, Sense::Click, true);
                        seen.push(ui.is_scroll_pulling());
                        Ok(())
                    })
                    .expect("area");
            });
        };
        let mut offset = 0.0_f32;
        rig.at(50.0, 50.0);
        frame(&mut rig, &mut offset, &mut seen);
        rig.button(50.0, 50.0, true);
        frame(&mut rig, &mut offset, &mut seen);
        assert_eq!(seen.last(), Some(&false), "a press alone is no pull");
        rig.drag_to(50.0, 140.0);
        frame(&mut rig, &mut offset, &mut seen);
        assert_eq!(offset, 10.0, "one quarter of 40 px, once");
        assert_eq!(seen.last(), Some(&true), "the content sees the pull");
        rig.button(50.0, 140.0, false);
        frame(&mut rig, &mut offset, &mut seen);
        assert_eq!(seen.last(), Some(&false), "let go");
    }

    #[test]
    fn sideways_content_scrolls_across_and_its_bar_drags() {
        let mut rig = Rig::new(120, 120);
        let (mut y, mut x) = (0.0_f32, 0.0_f32);
        let frame = |rig: &mut Rig, y: &mut f32, x: &mut f32| -> (f32, f32) {
            let mut seen = (0.0, 0.0);
            rig.frame(|ui| {
                let style = ScrollStyle {
                    step: 10.0,
                    smooth: false,
                    ..ScrollStyle::new(ui.theme)
                };
                ScrollArea::new(y, 50.0)
                    .sideways(x, 400.0)
                    .style(style)
                    .show(ui, 1, VIEW, |_, content, _| {
                        seen = (VIEW.x - content.x, content.width);
                        Ok(())
                    })
                    .expect("area");
            });
            seen
        };
        rig.at(50.0, 50.0);
        frame(&mut rig, &mut y, &mut x);
        // wheel x is right positive, like a tilt right or fingers going left on a natural trackpad
        rig.wheel(50.0, 50.0, 3.0, 0.0);
        frame(&mut rig, &mut y, &mut x);
        assert_eq!(x, 30.0);
        assert_eq!(frame(&mut rig, &mut y, &mut x), (30.0, 400.0));
        assert_eq!(y, 0.0, "content shorter than the view stays put");
        rig.wheel(50.0, 50.0, -1.0, 0.0);
        frame(&mut rig, &mut y, &mut x);
        assert_eq!(x, 20.0, "left goes back");

        // the bottom bar drags to the far end
        rig.at(2.0, 96.0);
        frame(&mut rig, &mut y, &mut x);
        rig.button(2.0, 96.0, true);
        frame(&mut rig, &mut y, &mut x);
        rig.drag_to(99.0, 96.0);
        frame(&mut rig, &mut y, &mut x);
        assert_eq!(x, 300.0);
    }
}

#[cfg(test)]
mod guard_tests {
    use super::*;
    use crate::AureaError;
    use crate::ui::rig::Rig;
    use crate::ui::{Button, RowHeights, TreeRow, TreeView, VariableList};
    use std::collections::HashSet;

    const INK: Color = Color::rgb(0, 200, 0);

    #[test]
    fn a_guard_dropped_by_an_early_return_leaves_nothing_clipped() {
        fn area(ui: &mut Ui<'_, u8>, offset: &mut f32) -> AureaResult<()> {
            let at = Rect::new(0.0, 0.0, 60.0, 40.0);
            let mut area = ScrollArea::new(offset, 500.0).begin(ui, 1, at)?;
            let _clip = area.ui().begin_clip(Rect::new(0.0, 0.0, 10.0, 10.0))?;
            Err(AureaError::ElementOperationFailed)
        }
        fn list(ui: &mut Ui<'_, u8>, offset: &mut f32) -> AureaResult<()> {
            let at = Rect::new(0.0, 40.0, 60.0, 40.0);
            let mut rows = ListView::new(offset, 10, 20.0).begin(ui, 2, at)?;
            if rows.next_row().is_some() {
                Err(AureaError::ElementOperationFailed)?;
            }
            rows.end().map(drop)
        }
        let mut rig = Rig::new(200, 100).still();
        let (mut first, mut second) = (0.0, 0.0);
        let after = Rect::new(120.0, 50.0, 60.0, 30.0);
        let mut frame = |rig: &mut Rig| {
            rig.frame(|ui| {
                assert!(area(ui, &mut first).is_err());
                assert!(list(ui, &mut second).is_err());
                ui.fill(Rect::new(120.0, 0.0, 60.0, 30.0), INK)
                    .expect("fill");
                Button::new("After").show(ui, 3, after).expect("button")
            })
        };
        frame(&mut rig);
        assert_eq!(rig.pixel(150, 10), [0, 200, 0, 255]);
        rig.click(150, 65);
        assert!(frame(&mut rig).clicked);
    }

    /// An area inside an area, a list, a variable list and a tree, by guards or by closures.
    struct Both {
        rig: Rig,
        plain: bool,
        offsets: [f32; 5],
        picks: [Option<usize>; 2],
        pick: Option<u64>,
        heights: RowHeights,
        open: HashSet<u64>,
    }

    impl Both {
        fn new(plain: bool) -> Self {
            Self {
                rig: Rig::new(400, 100).still(),
                plain,
                offsets: [0.0; 5],
                picks: [None; 2],
                pick: None,
                heights: RowHeights::new(30, 20.0),
                open: HashSet::new(),
            }
        }

        fn frame(&mut self) -> Vec<Response> {
            let tree = [
                TreeRow::new(1, 0, "src", true),
                TreeRow::new(2, 0, "README", false),
            ];
            let [outer, inner, list, var, leaves] = &mut self.offsets;
            let [first, second] = &mut self.picks;
            let (plain, pick, heights, open) = (
                self.plain,
                &mut self.pick,
                &mut self.heights,
                &mut self.open,
            );
            let outer_at = Rect::new(0.0, 0.0, 100.0, 100.0);
            let inner_at = |y| Rect::new(0.0, y, 80.0, 50.0);
            let list_at = Rect::new(100.0, 0.0, 100.0, 100.0);
            let var_at = Rect::new(200.0, 0.0, 100.0, 100.0);
            let tree_at = Rect::new(300.0, 0.0, 100.0, 100.0);
            self.rig.frame(|ui| {
                let row = |ui: &mut Ui<'_, u8>, row: ListRow| {
                    let shade = if row.picked { 200 } else { 40 };
                    ui.fill(
                        row.rect.inset(2.0),
                        Color::rgb(shade, 90, u8::try_from(row.index % 10).unwrap_or(0) * 20),
                    )
                };
                let outer = ScrollArea::new(outer, 300.0);
                let inner = ScrollArea::new(inner, 120.0);
                let list = ListView::new(list, 40, 20.0).selected(first);
                let var = VariableList::new(var, heights).selected(second);
                let tree = TreeView::new(leaves, &tree, open).selected(pick);
                let mut said = Vec::new();
                if plain {
                    let mut area = outer.begin(ui, 1, outer_at).expect("outer");
                    let moved = inner_at(area.content().y);
                    let mut within = inner.begin(area.ui(), 2, moved).expect("inner");
                    let content = within.content();
                    within.ui().fill(content.inset(6.0), INK).expect("fill");
                    said.push(within.end().expect("inner"));
                    said.push(area.end().expect("outer"));
                    let mut rows = list.begin(ui, 3, list_at).expect("list");
                    while let Some((ui, at)) = rows.next_row() {
                        row(ui, at).expect("row");
                    }
                    said.push(rows.end().expect("list"));
                    let mut rows = var.begin(ui, 4, var_at).expect("var");
                    while let Some((ui, at)) = rows.next_row() {
                        row(ui, at).expect("row");
                        rows.set_height(20.0 + (at.index % 3) as f32 * 8.0);
                    }
                    said.push(rows.end().expect("var"));
                    let mut rows = tree.begin(ui, 5, tree_at).expect("tree");
                    while let Some((ui, look)) = rows.next_row() {
                        look.paint_default(ui).expect("row");
                    }
                    said.push(rows.end().expect("tree"));
                } else {
                    let mut within = None;
                    let outside = outer
                        .show(ui, 1, outer_at, |ui, content, _| {
                            let shown =
                                inner.show(ui, 2, inner_at(content.y), |ui, content, _| {
                                    ui.fill(content.inset(6.0), INK)
                                })?;
                            within = Some(shown.0);
                            Ok(())
                        })
                        .expect("outer");
                    said.extend(within);
                    said.push(outside.0);
                    said.push(list.show(ui, 3, list_at, row).expect("list"));
                    let tall = var.show(ui, 4, var_at, |ui, at| {
                        row(ui, at)?;
                        Ok(20.0 + (at.index % 3) as f32 * 8.0)
                    });
                    said.push(tall.expect("var"));
                    let text = |_: &mut Ui<'_, u8>, _: &TreeRow<'_>, _: Rect| Ok(());
                    said.push(tree.show_with(ui, 5, tree_at, text).expect("tree"));
                }
                said
            })
        }

        fn picture(&self) -> Vec<u32> {
            self.rig.pixels().expect("pixels").0.to_vec()
        }
    }

    #[test]
    fn guards_and_closures_give_the_same_picture_answers_and_wheel_routing() {
        let (mut plain, mut closure) = (Both::new(true), Both::new(false));
        let mut step = |what: &dyn Fn(&mut Rig)| {
            for both in [&mut plain, &mut closure] {
                what(&mut both.rig);
            }
            for _ in 0..2 {
                assert_eq!(
                    format!("{:?}", plain.frame()),
                    format!("{:?}", closure.frame())
                );
            }
            assert!(plain.picture() == closure.picture());
            assert_eq!(plain.offsets, closure.offsets);
            assert_eq!(plain.picks, closure.picks);
            assert_eq!(plain.pick, closure.pick);
            assert_eq!(plain.open, closure.open);
        };
        step(&|_| {});
        // past the inner area's end, so the outer one gets the rest
        for _ in 0..6 {
            step(&|rig| rig.wheel(40.0, 25.0, 0.0, -2.0));
        }
        step(&|rig| rig.wheel(150.0, 50.0, 0.0, -3.0));
        step(&|rig| rig.wheel(250.0, 50.0, 0.0, -3.0));
        step(&|rig| rig.click(150, 30));
        step(&|rig| rig.click(250, 30));
        // the chevron, then a label
        step(&|rig| rig.click(8, 8));
        step(&|rig| rig.click(310, 10));
        step(&|rig| rig.click(370, 36));
        step(&|rig| rig.key(KeyCode::Down));
        assert!(plain.offsets[0] > 0.0 && plain.offsets[1] > 0.0);
        assert!(plain.picks[0].is_some() && plain.open.contains(&1));
    }
}
