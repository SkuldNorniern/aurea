//! The tooltip asked for this frame, on a [`card`] drawn over everything as the frame ends.

use std::mem;
use std::time::{Duration, Instant};

use crate::AureaResult;
use crate::clock;
use crate::render::{Image, Point, Rect, Size};
use crate::ui::component::card;
use crate::ui::frame::{Response, Ui, line_pitch};
use crate::ui::paint::{Component, Label, Overflow};
use crate::ui::state::WidgetId;

/// How tooltips behave, for the whole UI; set with [`Ui::set_tooltip_options`].
///
/// ```rust,no_run
/// # use std::time::Duration;
/// # use aurea::ui::{TooltipOptions, Ui};
/// # fn f(ui: &mut Ui<'_, u8>) {
/// ui.set_tooltip_options(TooltipOptions::new().delay(Duration::from_millis(800)));
/// # }
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TooltipOptions {
    delay: Duration,
    fade: Duration,
    widest: f32,
    linger: Duration,
    keep_out: Option<Rect>,
}

impl Default for TooltipOptions {
    fn default() -> Self {
        Self {
            delay: Duration::from_millis(450),
            fade: Duration::from_millis(120),
            widest: 320.0,
            linger: Duration::from_millis(1500),
            keep_out: None,
        }
    }
}

impl TooltipOptions {
    /// The default options.
    pub fn new() -> Self {
        Self::default()
    }

    /// How long the pointer rests before the tip shows. A long press shows it at once.
    #[must_use]
    pub fn delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// How long it takes to fade in.
    #[must_use]
    pub fn fade(mut self, fade: Duration) -> Self {
        self.fade = fade;
        self
    }

    /// How wide it goes before its text wraps.
    #[must_use]
    pub fn widest(mut self, widest: f32) -> Self {
        self.widest = widest.max(40.0);
        self
    }

    /// How long a long press's tip stays after the finger lifts.
    #[must_use]
    pub fn linger(mut self, linger: Duration) -> Self {
        self.linger = linger;
        self
    }

    /// An area tips keep off, such as a status bar. One that would cover some of it under its
    /// widget goes above.
    #[must_use]
    pub fn keep_out(mut self, area: Rect) -> Self {
        self.keep_out = Some(area);
        self
    }

    fn delay_for(&self, long_pressed: bool) -> Duration {
        if long_pressed {
            Duration::ZERO
        } else {
            self.delay
        }
    }

    /// How far it has faded in, `elapsed` after it was first asked for.
    fn shown(&self, long_pressed: bool, elapsed: Duration) -> f32 {
        let Some(into) = elapsed.checked_sub(self.delay_for(long_pressed)) else {
            return 0.0;
        };
        if self.fade.is_zero() {
            return 1.0;
        }
        into.as_secs_f32() / self.fade.as_secs_f32()
    }

    /// When the delay ends, `since` being when it was first asked for.
    fn delay_end(&self, long_pressed: bool, since: Instant) -> Instant {
        later(since, self.delay_for(long_pressed))
    }
}

/// `at` moved on by `by`, held to about a year so a huge time cannot overflow the clock.
fn later(at: Instant, by: Duration) -> Instant {
    at + by.min(Duration::from_secs(365 * 24 * 60 * 60))
}

/// A tooltip with a title, and optionally a shortcut, body text and an image. Same delay and fade
/// as [`Ui::tooltip`].
///
/// ```rust,no_run
/// # use aurea::ui::{Button, Tooltip, Ui};
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let brush = Button::new("Brush").show(ui, 1, aurea::Rect::new(0.0, 0.0, 80.0, 30.0))?;
/// Tooltip::new("Brush")
///     .shortcut("B")
///     .body("Paints with the picked colour. Hold Shift for a straight line.")
///     .show(ui, &brush);
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug)]
#[must_use = "a tooltip does nothing until it is shown"]
pub struct Tooltip<'t> {
    title: &'t str,
    shortcut: &'t str,
    body: &'t str,
    image: Option<(&'t Image, Size)>,
}

impl<'t> Tooltip<'t> {
    /// Creates a tooltip with `title`.
    pub fn new(title: &'t str) -> Self {
        Self {
            title,
            shortcut: "",
            body: "",
            image: None,
        }
    }

    /// Shortcut text, drawn dim after the title.
    pub fn shortcut(mut self, keys: &'t str) -> Self {
        self.shortcut = keys;
        self
    }

    /// Text under the title. Wraps at [`TooltipOptions::widest`].
    pub fn body(mut self, text: &'t str) -> Self {
        self.body = text;
        self
    }

    /// Image above the title, drawn at `size`. Shrinks if it does not fit.
    pub fn image(mut self, image: &'t Image, size: Size) -> Self {
        self.image = Some((image, size));
        self
    }

    /// Shows it under the widget while it is hovered or has keyboard focus.
    pub fn show<Id: WidgetId>(self, ui: &mut Ui<'_, Id>, response: &Response) {
        let keyboard = response.focused && ui.state.focus_visible;
        if (response.hovered && !response.held) || keyboard {
            self.ask(ui, response.rect);
        }
    }

    /// Shows it next to `at`. Call it every frame it should stay.
    pub fn show_at<Id: WidgetId>(self, ui: &mut Ui<'_, Id>, at: Point) {
        self.ask(ui, Rect::new(at.x, at.y, 0.0, 0.0));
    }

    fn ask<Id: WidgetId>(self, ui: &mut Ui<'_, Id>, anchor: Rect) {
        let tip = &mut ui.state.tip;
        if tip.dismissed == Some(anchor) {
            tip.held_off = true;
            return;
        }
        tip.anchor = Some(anchor);
        tip.says.set(self);
    }
}

/// Content of the requested tooltip, kept until the frame ends.
#[derive(Clone, Debug, Default)]
pub(crate) struct Said {
    title: String,
    shortcut: String,
    body: String,
    image: Option<(Image, Size)>,
}

impl Said {
    fn set(&mut self, tip: Tooltip<'_>) {
        for (kept, new) in [
            (&mut self.title, tip.title),
            (&mut self.shortcut, tip.shortcut),
            (&mut self.body, tip.body),
        ] {
            kept.clear();
            kept.push_str(new);
        }
        self.image = tip.image.map(|(image, size)| (image.clone(), size));
    }
}

pub(crate) fn draw<Id: WidgetId>(ui: &mut Ui<'_, Id>) -> AureaResult<()> {
    let Some(anchor) = anchor_now(ui) else {
        ui.state.tip.since = None;
        if !ui.state.tip.held_off {
            ui.state.tip.dismissed = None;
        }
        return Ok(());
    };
    let since = match ui.state.tip.since {
        Some((rect, since)) if rect == anchor => since,
        _ => {
            let now = clock::now();
            ui.state.tip.since = Some((anchor, now));
            now
        }
    };
    let tip = &ui.state.tip;
    let mut shown = tip.options.shown(tip.long_pressed, clock::since(since));
    if shown <= 0.0 {
        // Waiting: sleep until the delay is up, no busy frames.
        let delay_end = tip.options.delay_end(tip.long_pressed, since);
        ui.wake_at(delay_end);
        return Ok(());
    }
    if ui.is_motion_reduced() {
        shown = 1.0;
    } else if shown < 1.0 {
        ui.keep_easing();
    }
    let says = mem::take(&mut ui.state.tip.says);
    let result = place(ui, anchor, &says, shown.min(1.0));
    ui.state.tip.says = says;
    result
}

/// Where the tip goes now: where it was asked for, or, after a long press lifted, where it was.
fn anchor_now<Id: WidgetId>(ui: &mut Ui<'_, Id>) -> Option<Rect> {
    let popup = ui.state.popup.is_open();
    let tip = &mut ui.state.tip;
    if !tip.long_pressed || popup {
        tip.linger = None;
        return tip.anchor;
    }
    let now = clock::now();
    if let Some(anchor) = tip.anchor {
        tip.linger = Some((anchor, later(now, tip.options.linger)));
        return Some(anchor);
    }
    match tip.linger {
        Some((anchor, until)) if now < until => {
            ui.wake_at(until);
            Some(anchor)
        }
        _ => {
            tip.linger = None;
            tip.long_pressed = false;
            None
        }
    }
}

fn place<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    anchor: Rect,
    says: &Said,
    alpha: f32,
) -> AureaResult<()> {
    let pad = 8.0;
    let gap = 6.0;
    #[allow(clippy::cast_precision_loss)]
    let canvas = Rect::new(0.0, 0.0, ui.ctx.width() as f32, ui.ctx.height() as f32);
    let widest = ui
        .state
        .tip
        .options
        .widest
        .min(canvas.width - pad * 4.0)
        .max(40.0);
    let p = ui.theme.palette;
    let title = if says.body.is_empty() {
        Label::new(&says.title, p.text.fade(alpha)).small()
    } else {
        Label::new(&says.title, p.text.fade(alpha)).strong()
    };
    let keys = Label::new(&says.shortcut, p.dim.fade(alpha)).small();
    let body = Label::new(&says.body, p.dim.fade(alpha)).small();

    // the keys keep their width, and the title wraps in what is left
    let keys_w = if says.shortcut.is_empty() {
        0.0
    } else {
        keys.width(ui) + pad * 2.0
    };
    let small = line_pitch(&ui.fonts().small);
    let strong = line_pitch(&ui.fonts().strong);
    let pitch = if says.body.is_empty() { small } else { strong };
    let title_full = title.width(ui);
    let (title, title_w) = wrap(title, title_full, (widest - keys_w).max(40.0), pitch);
    let title_h = title.height(ui, title_w);
    let body_full = if says.body.is_empty() {
        0.0
    } else {
        body.width(ui)
    };
    let (body, body_w) = wrap(body, body_full, widest, small);
    let body_h = if says.body.is_empty() {
        0.0
    } else {
        body.height(ui, body_w) + 2.0
    };
    // the picture takes the height the texts leave
    let highest = canvas.height - gap * 3.0 - pad * 1.2 - title_h - body_h;
    let picture = says.image.as_ref().and_then(|(image, size)| {
        let fit = (widest / size.width.max(1.0))
            .min(highest / size.height.max(1.0))
            .min(1.0);
        (fit > 0.0).then_some((image, size.width * fit, size.height * fit))
    });
    let picture_h = picture.map_or(0.0, |(_, _, height)| height + gap);
    let inner_w = (title_w + keys_w)
        .max(body_w)
        .max(picture.map_or(0.0, |(_, width, _)| width));

    let (w, h) = (
        inner_w + pad * 2.0,
        picture_h + title_h + body_h + pad * 1.2,
    );
    let x = (anchor.center().x - w / 2.0).clamp(gap, (canvas.right() - w - gap).max(gap));
    let under = Rect::new(x, anchor.bottom() + gap, w, h);
    let above = Rect::new(x, anchor.y - gap - h, w, h);
    let keep_out = ui.state.tip.options.keep_out;
    let is_free = |at: Rect| keep_out.is_none_or(|area| !at.intersects(area));
    let fits_above = above.y >= gap && is_free(above);
    let rect = if under.bottom() <= canvas.bottom() && (is_free(under) || !fits_above) {
        under
    } else {
        Rect::new(x, above.y.max(gap), w, h)
    };
    card(ui.theme).fade(alpha).paint(ui, rect)?;
    let (left, mut top) = (rect.x + pad, rect.y + pad * 0.6);
    if let Some((image, width, height)) = picture {
        ui.ctx.save()?;
        ui.ctx.set_alpha(alpha)?;
        ui.ctx
            .draw_image_rect(image, Rect::new(left, top, width, height))?;
        ui.ctx.restore()?;
        top += picture_h;
    }
    title.paint(ui, Rect::new(left, top, title_w, title_h))?;
    if !says.shortcut.is_empty() {
        let width = keys_w - pad * 2.0;
        keys.paint(
            ui,
            Rect::new(left + inner_w - width, top, width, pitch.min(title_h)),
        )?;
    }
    if says.body.is_empty() {
        return Ok(());
    }
    top += title_h + 2.0;
    body.paint(ui, Rect::new(left, top, body_w, body_h - 2.0))
}

/// `label`, `full` wide on one line, wrapped `line` apart where that is over `widest`, and its
/// width then.
fn wrap(label: Label<'_>, full: f32, widest: f32, line: f32) -> (Label<'_>, f32) {
    if full <= widest {
        (label.overflow(Overflow::Visible), full)
    } else {
        (label.overflow(Overflow::Wrap(line)), widest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WindowEvent;
    use crate::render::Color;
    use crate::ui::rig::Rig;
    use crate::ui::{Button, Response};

    fn frame(rig: &mut Rig) -> Response {
        rig.frame(|ui| {
            let button = Button::new("Save")
                .show(ui, 1, Rect::new(10.0, 10.0, 80.0, 30.0))
                .expect("button");
            ui.tooltip(&button, "Save the file");
            button
        })
    }

    fn long_press(rig: &mut Rig) {
        rig.send(WindowEvent::PressCancelled);
        rig.send(WindowEvent::LongPress { x: 20.0, y: 20.0 });
    }

    #[test]
    fn a_long_press_shows_the_tip_and_it_outlasts_the_finger() {
        let mut rig = Rig::new((200, 100)).still();
        frame(&mut rig);
        long_press(&mut rig);
        frame(&mut rig);
        assert!(rig.state.tip.anchor.is_some());
        assert!(rig.state.tip.linger.is_some());
        rig.send(WindowEvent::MouseExited);
        frame(&mut rig);
        assert!(rig.state.tip.anchor.is_none(), "not hovered any more");
        assert!(rig.state.tip.since.is_some(), "still showing");
        assert!(rig.state.next_frame_at().is_some(), "and wakes to leave");
    }

    #[test]
    fn it_keeps_off_an_area_when_it_fits_above() {
        let bar = Rect::new(0.0, 172.0, 200.0, 28.0);
        let options = TooltipOptions::new().delay(Duration::ZERO);
        let options = options.fade(Duration::ZERO).keep_out(bar);
        let mut rig: Rig = Rig::new((200, 200)).still();
        let mut draw = |tip: bool| {
            rig.frame(|ui| {
                ui.set_tooltip_options(options);
                ui.fill(bar, Color::rgb(255, 0, 255)).expect("fill");
                if tip {
                    ui.tooltip_at(Point::new(100.0, 160.0), "Save the file");
                }
            });
            rig.raster.pixels().to_vec()
        };
        let without = draw(false);
        draw(true);
        let with = draw(true);
        let row = 200 * 172;
        assert!(with[..row] != without[..row], "it shows");
        assert!(with[row..] == without[row..], "off the bar");
    }

    #[test]
    fn the_next_press_dismisses_a_lingering_tip() {
        let mut rig = Rig::new((200, 100)).still();
        frame(&mut rig);
        long_press(&mut rig);
        frame(&mut rig);
        rig.send(WindowEvent::MouseExited);
        frame(&mut rig);
        rig.button(150.0, 80.0, true);
        frame(&mut rig);
        assert!(rig.state.tip.since.is_none());
    }

    #[test]
    fn it_leaves_when_its_time_is_up() {
        let mut rig = Rig::new((200, 100)).still();
        frame(&mut rig);
        long_press(&mut rig);
        frame(&mut rig);
        rig.send(WindowEvent::MouseExited);
        rig.state.tip.linger = Some((Rect::default(), clock::now()));
        frame(&mut rig);
        assert!(rig.state.tip.since.is_none());
        assert!(!rig.state.tip.long_pressed);
    }

    #[test]
    fn a_mouse_still_waits_for_the_delay() {
        let mut rig = Rig::new((200, 100)).still();
        frame(&mut rig);
        rig.drag_to(20.0, 20.0);
        frame(&mut rig);
        assert!(!rig.state.tip.long_pressed);
        assert!(rig.state.tip.linger.is_none());
    }

    #[test]
    fn keyboard_focus_asks_for_the_tip_and_escape_puts_it_away() {
        use crate::window::KeyCode;
        let mut rig = Rig::new((200, 100)).still();
        frame(&mut rig);
        rig.key(KeyCode::Tab);
        frame(&mut rig);
        assert!(rig.state.tip.anchor.is_some(), "focus asks");
        assert!(
            rig.state.tip.since.is_some(),
            "and waits the delay as hover does"
        );
        rig.key(KeyCode::Escape);
        let button = frame(&mut rig);
        assert!(rig.state.tip.anchor.is_none(), "Escape puts it away");
        assert!(!button.clicked, "and does not press the button");
    }

    #[test]
    fn escape_keeps_a_hovered_tip_away_until_the_pointer_leaves() {
        use crate::window::KeyCode;
        let mut rig = Rig::new((200, 100)).still();
        frame(&mut rig);
        rig.at(20, 20);
        frame(&mut rig);
        assert!(rig.state.tip.anchor.is_some(), "hover asks");
        rig.key(KeyCode::Escape);
        frame(&mut rig);
        frame(&mut rig);
        assert!(rig.state.tip.anchor.is_none());
        rig.at(150, 80);
        frame(&mut rig);
        rig.at(20, 20);
        frame(&mut rig);
        assert!(rig.state.tip.anchor.is_some(), "back again after leaving");
    }
}
