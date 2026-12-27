//! The view: the builder an app draws a [`Dock`] with, and the frame it runs.

use super::data::{DockTab, TabSource};
use super::drag::{bar_part, follow_drag};
use super::strip::icon_column;
use super::tabs::tabs;
use super::{Dock, DockLayout, DockStyle, Feel, float, flyout};
use crate::render::{Rect, Size};
use crate::ui::frame::{Response, Ui};
use crate::ui::paint::IconSource;
use crate::ui::state::WidgetId;
use crate::ui::widget::Widget;
use crate::ui::widget::popup::OpenCard;
use crate::{AureaError, AureaResult};
use aurea_foundation::opaque_debug;
use std::{fmt, mem, thread};

pub(super) enum Change<P> {
    Activate(P),
    Ratio(usize, f32),
}

/// Per-tab answers the app gives beyond the title; both default to none.
pub(super) struct TabMarks<'d, P> {
    dirty: Option<Box<dyn Fn(P) -> bool + 'd>>,
    icon: Option<Box<dyn Fn(P) -> Option<IconSource<'d>> + 'd>>,
}

impl<P: Copy> TabMarks<'_, P> {
    pub(super) fn dirty(&self, panel: P) -> bool {
        self.dirty.as_ref().is_some_and(|dirty| dirty(panel))
    }

    pub(super) fn icon(&self, panel: P) -> Option<IconSource<'_>> {
        self.icon.as_ref().and_then(|icon| icon(panel))
    }
}

/// Shows a [`Dock`]: a [`DockTab`] names each panel, and the app draws the panel each group
/// shows as [`DockPanels::next_panel`] hands them out, clipped to its rect.
///
/// ```rust,no_run
/// # use aurea::ui::{Dock, DockTab, DockView, Ui};
/// # fn f(ui: &mut Ui<'_>, dock: &mut Dock<u8>) -> aurea::AureaResult<()> {
/// let at = aurea::Rect::new(0.0, 0.0, 800.0, 600.0);
/// let tabs = [DockTab::new(1, "Layers"), DockTab::new(2, "Brushes")];
/// let mut view = DockView::tabs(dock, &tabs).begin(ui, 1, at)?;
/// while let Some((ui, panel)) = view.next_panel() {
///     ui.fill(panel.rect, ui.theme.palette.surface)?;
/// }
/// view.end()?;
/// # Ok(())
/// # }
/// ```
///
/// [`Self::new`] takes a closure for the titles and one that draws a panel instead.
#[must_use = "a widget does nothing until it is shown"]
pub struct DockView<'d, P, T, C> {
    tear_off: bool,
    dock: &'d mut Dock<P>,
    title: T,
    content: C,
    style: Option<DockStyle>,
    close_buttons: bool,
    marks: TabMarks<'d, P>,
    feel: Feel,
}

impl<'d, P, T, C> DockView<'d, P, T, C> {
    /// Creates a view that draws `dock`.
    pub fn new(dock: &'d mut Dock<P>, title: T, content: C) -> Self {
        Self {
            tear_off: false,
            dock,
            title,
            content,
            style: None,
            close_buttons: false,
            marks: TabMarks {
                dirty: None,
                icon: None,
            },
            feel: Feel::default(),
        }
    }

    /// How far a tab is dragged before it comes away from its strip to move; 6 by default.
    pub fn drag_threshold(mut self, distance: f32) -> Self {
        self.feel.drag_from = distance.max(0.0);
        self
    }

    /// How much of a floating panel a drag keeps inside the dock, so it cannot be lost off an
    /// edge; 48 by default. NaN and infinity are ignored.
    pub fn keep_in(mut self, keep: f32) -> Self {
        if keep.is_finite() {
            self.feel.keep_in = keep.max(0.0);
        }
        self
    }

    /// Sets the look; defaults to the theme's.
    pub fn style(mut self, style: DockStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// Lets a tab dragged off every group come away and float where it was dropped, at the
    /// style's `tear_size`. Off by default. See [`FloatingPanel`](super::FloatingPanel).
    pub fn tear_off(mut self, on: bool) -> Self {
        self.tear_off = on;
        self
    }

    /// Shows close buttons on tabs, as [`DockStyle::close_on`] says. Off by default.
    pub fn close_buttons(mut self, show: bool) -> Self {
        self.close_buttons = show;
        self
    }

    /// Marks each tab `dirty` says has unsaved changes: it shows a dot where its close button is.
    /// With [`Self::tabs`] use [`DockTab::dirty`].
    pub fn dirty<'t>(mut self, dirty: impl Fn(P) -> bool + 'd) -> Self
    where
        T: Fn(P) -> &'t str,
    {
        self.marks.dirty = Some(Box::new(dirty));
        self
    }

    /// Draws the icon `icon` gives before each tab's title. With [`Self::tabs`] use
    /// [`DockTab::icon`].
    pub fn icon<'t>(mut self, icon: impl Fn(P) -> Option<IconSource<'d>> + 'd) -> Self
    where
        T: Fn(P) -> &'t str,
    {
        self.marks.icon = Some(Box::new(icon));
        self
    }

    /// Draws the dock in `rect`, with the closures of [`Self::new`].
    pub fn show<'t, Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<Response>
    where
        P: Copy + PartialEq,
        T: Fn(P) -> &'t str,
        C: FnMut(&mut Ui<'_, Id>, P, Rect) -> AureaResult<()>,
    {
        Widget::show(self, ui, id, rect)
    }
}

impl<'t, Id, P, T, C> Widget<Id> for DockView<'_, P, T, C>
where
    Id: WidgetId,
    P: Copy + PartialEq,
    T: Fn(P) -> &'t str,
    C: FnMut(&mut Ui<'_, Id>, P, Rect) -> AureaResult<()>,
{
    fn show(self, ui: &mut Ui<'_, Id>, id: Id, rect: Rect) -> AureaResult<Response> {
        let Self {
            dock,
            title,
            mut content,
            style,
            close_buttons,
            marks,
            tear_off,
            feel,
        } = self;
        let source = TabSource::Calls {
            title: &title,
            marks: &marks,
        };
        let view = Setup {
            dock,
            source,
            style,
            close_buttons,
            tear_off,
            feel,
        };
        let mut frame = Frame::start(view, ui, id, rect)?;
        while let Some(at) = frame.next(ui)? {
            if let Err(e) = content(ui, at.panel, at.rect) {
                frame.finish(ui)?;
                return Err(e);
            }
        }
        Ok(frame.response)
    }
}

impl<'d, P: Copy + PartialEq> DockView<'d, P, &'d [DockTab<'d, P>], ()> {
    /// A view of `dock` with its tabs as data. Draw it with [`Self::begin`].
    pub fn tabs(dock: &'d mut Dock<P>, tabs: &'d [DockTab<'d, P>]) -> Self {
        Self::new(dock, tabs, ())
    }

    /// Draws the strips; [`DockPanels::next_panel`] then hands out the panels to draw.
    pub fn begin<'u, 'a, Id: WidgetId>(
        self,
        ui: &'u mut Ui<'a, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<DockPanels<'u, 'a, 'd, P, Id>> {
        let view = Setup {
            dock: self.dock,
            source: TabSource::Data(self.title),
            style: self.style,
            close_buttons: self.close_buttons,
            tear_off: self.tear_off,
            feel: self.feel,
        };
        let frame = Frame::start(view, ui, id, rect)?;
        Ok(DockPanels {
            ui,
            frame,
            failed: None,
        })
    }
}

/// A panel to draw, from [`DockPanels::next_panel`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct DockPanel<P> {
    /// Which panel.
    pub panel: P,
    /// Where it goes; drawing is clipped to it.
    pub rect: Rect,
}

/// A [`DockView`] being drawn, from [`DockView::begin`].
///
/// [`Self::end`] draws what is left of the dock and answers. Panels not yet handed out stay empty.
/// Dropping it, as an early `?` does, does the same and only loses the [`Response`].
#[must_use = "the dock ends as soon as this is dropped"]
pub struct DockPanels<'u, 'a, 'd, P: Copy + PartialEq, Id: WidgetId = u32> {
    ui: &'u mut Ui<'a, Id>,
    frame: Frame<'d, 'd, 'd, 'd, P, Id>,
    /// What went wrong while drawing, for [`Self::end`].
    failed: Option<AureaError>,
}

impl<'a, P: Copy + PartialEq, Id: WidgetId> DockPanels<'_, 'a, '_, P, Id> {
    /// The next panel to draw, and the [`Ui`] to draw it with; `None` after the last, and when
    /// drawing the dock failed, which [`Self::end`] then returns.
    pub fn next_panel(&mut self) -> Option<(&mut Ui<'a, Id>, DockPanel<P>)> {
        match self.frame.next(self.ui) {
            Ok(Some(panel)) => Some((self.ui, panel)),
            Ok(None) => None,
            Err(e) => {
                self.failed = Some(e);
                None
            }
        }
    }

    /// Ends the view.
    pub fn end(mut self) -> AureaResult<Response> {
        match self.failed.take() {
            Some(e) => Err(e),
            None => {
                self.frame.finish(self.ui)?;
                Ok(self.frame.response)
            }
        }
    }
}

impl<P: Copy + PartialEq, Id: WidgetId> fmt::Debug for DockPanels<'_, '_, '_, P, Id> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DockPanels").finish_non_exhaustive()
    }
}

impl<P: Copy + PartialEq, Id: WidgetId> Drop for DockPanels<'_, '_, '_, P, Id> {
    fn drop(&mut self) {
        if thread::panicking() {
            self.frame.abandon(self.ui);
        } else if let Err(e) = self.frame.finish(self.ui) {
            log::warn!("dock: {e}");
        }
    }
}

/// What a view was built with, either way.
struct Setup<'s, 't: 's, 'd, 'k, P> {
    dock: &'k mut Dock<P>,
    source: TabSource<'s, 't, 'd, P>,
    style: Option<DockStyle>,
    close_buttons: bool,
    tear_off: bool,
    feel: Feel,
}

/// What the next step draws.
#[derive(Clone, Copy)]
enum Step {
    Docked(usize),
    Floating(usize),
    Flyout,
    Tail,
    Done,
}

/// The clip the panel handed out is drawn in.
enum Clipped<Id> {
    Not,
    Canvas,
    Card(OpenCard<Id>),
}

/// One frame of a view, a panel at a time.
struct Frame<'s, 't: 's, 'd, 'k, P, Id> {
    id: Id,
    dock: &'k mut Dock<P>,
    source: TabSource<'s, 't, 'd, P>,
    style: DockStyle,
    close_buttons: bool,
    tear: Option<Size>,
    /// The dock's rect, clear of the swipe zones.
    area: Rect,
    response: Response,
    change: Option<Change<P>>,
    /// A dragged tab is held.
    held: bool,
    /// A floating panel's title bar is held.
    moving: bool,
    raise: Option<usize>,
    /// The collapsed group's icon pressed this frame.
    opened: Option<(P, Rect)>,
    step: Step,
    clip: Clipped<Id>,
}

impl<'s, 't: 's, 'd, 'k, P: Copy + PartialEq, Id: WidgetId> Frame<'s, 't, 'd, 'k, P, Id> {
    /// Lays the dock out and draws its strips.
    fn start(
        view: Setup<'s, 't, 'd, 'k, P>,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<Self> {
        let Setup {
            dock,
            source,
            style,
            close_buttons,
            tear_off,
            feel,
        } = view;
        dock.feel = feel;
        dock.tab_events.clear();
        let style = style.unwrap_or_else(|| DockStyle::new(ui.theme));
        let whole = rect;
        // Strips stay out of the zones where the system takes swipes, on the edges they share.
        let area = clear_of_swipes(rect, canvas(ui), ui.screen().gestures.into());
        dock.tree.layout(area, style.metrics, &mut dock.layout);
        note_widths(&dock.layout, &mut dock.widths);
        let mut response = Response {
            rect: whole,
            ..Response::default()
        };
        ui.fill(whole, style.background)?;
        let mut change = None;
        let mut held = false;
        let mut opened = None;
        for g in 0..dock.layout.groups.len() {
            if dock.layout.groups[g].collapsed {
                icon_column(ui, id, dock, g, &source, &style, &mut opened, &mut response)?;
                continue;
            }
            held |= tabs(
                ui,
                id,
                dock,
                g,
                &source,
                &style,
                close_buttons,
                &mut change,
                &mut response,
            )?;
        }
        let tear = tear_off.then_some(style.tear_size);
        Ok(Self {
            id,
            dock,
            source,
            style,
            close_buttons,
            tear,
            area,
            response,
            change,
            held,
            moving: false,
            raise: None,
            opened,
            step: Step::Docked(0),
            clip: Clipped::Not,
        })
    }

    /// Lifts the clip of the panel before and draws up to the next one.
    fn next(&mut self, ui: &mut Ui<'_, Id>) -> AureaResult<Option<DockPanel<P>>> {
        let found = self.unclip(ui).and_then(|()| self.advance(ui));
        if found.is_err() {
            self.step = Step::Done;
            self.abandon(ui);
        }
        found
    }

    /// Draws the rest, with the panels left empty.
    fn finish(&mut self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        while self.next(ui)?.is_some() {}
        Ok(())
    }

    /// Lifts the clip and nothing more, after a failure.
    fn abandon(&mut self, ui: &mut Ui<'_, Id>) {
        match mem::replace(&mut self.clip, Clipped::Not) {
            Clipped::Not => {}
            Clipped::Canvas => {
                let _ = ui.ctx.restore();
            }
            Clipped::Card(card) => card.unclip(ui),
        }
    }

    fn unclip(&mut self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        match mem::replace(&mut self.clip, Clipped::Not) {
            Clipped::Not => Ok(()),
            Clipped::Canvas => ui.ctx.restore(),
            Clipped::Card(card) => card.close(ui),
        }
    }

    fn clip_to(&mut self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        ui.ctx.save()?;
        self.clip = Clipped::Canvas;
        ui.ctx.clip_rect(rect)
    }

    fn advance(&mut self, ui: &mut Ui<'_, Id>) -> AureaResult<Option<DockPanel<P>>> {
        loop {
            match self.step {
                Step::Docked(i) => {
                    let shown = self.dock.layout.visible().nth(i);
                    if let Some((panel, rect)) = shown {
                        self.step = Step::Docked(i + 1);
                        self.clip_to(ui, rect)?;
                        return Ok(Some(DockPanel { panel, rect }));
                    }
                    for &bar in &self.dock.layout.bars {
                        bar_part(ui, self.id, bar, &self.style, &mut self.change)?;
                    }
                    self.step = Step::Floating(0);
                }
                Step::Floating(i) => {
                    if i < self.dock.floating.len() {
                        self.step = Step::Floating(i + 1);
                        let (panel, rect) = float::chrome(
                            ui,
                            self.id,
                            self.dock,
                            i,
                            &self.source,
                            &self.style,
                            self.close_buttons,
                            &mut self.response,
                            &mut self.raise,
                            &mut self.moving,
                        )?;
                        self.clip_to(ui, rect)?;
                        return Ok(Some(DockPanel { panel, rect }));
                    }
                    if let Some(i) = self.raise {
                        let top = self.dock.floating.remove(i);
                        self.dock.floating.push(top);
                    }
                    float::follow_move(
                        ui,
                        self.dock,
                        self.area,
                        self.moving,
                        &self.style,
                        &mut self.response,
                    )?;
                    self.step = Step::Flyout;
                }
                Step::Flyout => {
                    self.step = Step::Tail;
                    let open = flyout::open(
                        ui,
                        self.id,
                        self.dock,
                        self.area,
                        self.opened,
                        &self.style,
                        &mut self.response,
                    );
                    if let Some(panel) = open
                        && let Some(card) = ui.open_card_body(self.id)?
                    {
                        let rect = card.rect.inset(ui.theme.padding);
                        self.clip = Clipped::Card(card);
                        return Ok(Some(DockPanel { panel, rect }));
                    }
                }
                Step::Tail => {
                    self.step = Step::Done;
                    self.tail(ui)?;
                }
                Step::Done => return Ok(None),
            }
        }
    }

    /// The flyout's end, the dragged tab, and what this frame changed in the tree.
    fn tail(&mut self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        if self.dock.flyout.is_some() && !ui.is_menu_open(self.id) {
            self.dock.flyout = None;
        }
        follow_drag(
            ui,
            self.dock,
            self.held,
            &self.source,
            &self.style,
            self.tear,
            &mut self.response,
        )?;
        let changed = match self.change.take() {
            Some(Change::Activate(panel)) => {
                !self.dock.tree.is_active(panel) && self.dock.tree.activate(panel)
            }
            Some(Change::Ratio(index, ratio)) => self.dock.tree.set_ratio(index, ratio),
            None => false,
        };
        if changed {
            self.response.changed = true;
            ui.mark_changed();
        }
        Ok(())
    }
}

/// The whole canvas.
#[allow(clippy::cast_precision_loss)]
pub(super) fn canvas<Id: WidgetId>(ui: &Ui<'_, Id>) -> Rect {
    Rect::new(0.0, 0.0, ui.ctx.width() as f32, ui.ctx.height() as f32)
}

/// `rect` without the swipe zones `[left, top, right, bottom]` on the sides it shares with the
/// canvas. The host already keeps the canvas inside the safe area, so only these are left.
pub(super) fn clear_of_swipes(
    rect: Rect,
    canvas: Rect,
    [left, top, right, bottom]: [f32; 4],
) -> Rect {
    let at = |a: f32, b: f32, inset: f32| if (a - b).abs() < 0.5 { inset } else { 0.0 };
    let left = at(rect.x, canvas.x, left);
    let top = at(rect.y, canvas.y, top);
    let right = at(rect.right(), canvas.right(), right);
    let bottom = at(rect.bottom(), canvas.bottom(), bottom);
    Rect::new(
        rect.x + left,
        rect.y + top,
        (rect.width - left - right).max(0.0),
        (rect.height - top - bottom).max(0.0),
    )
}

/// Keeps each open group's width, per panel, for the flyout it gets once collapsed.
pub(super) fn note_widths<P: Copy + PartialEq>(layout: &DockLayout<P>, widths: &mut Vec<(P, f32)>) {
    for group in layout.groups.iter().filter(|g| !g.collapsed) {
        for &panel in &layout.panels[group.tabs.clone()] {
            match widths.iter_mut().find(|(p, _)| *p == panel) {
                Some(slot) => slot.1 = group.rect.width,
                None => widths.push((panel, group.rect.width)),
            }
        }
    }
}

opaque_debug! {
    [P, T, C] DockView<'_, P, T, C>, "DockView" { tear_off, close_buttons }
}
