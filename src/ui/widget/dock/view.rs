//! The view: the builder an app draws a [`Dock`] with, and the frame it runs.

use super::drag::{bar_part, follow_drag};
use super::flyout::flyout;
use super::strip::icon_column;
use super::tabs::tabs;
use super::{Dock, DockLayout, DockStyle, Feel, float};
use crate::AureaResult;
use crate::render::Rect;
use crate::ui::frame::{Response, Ui};
use crate::ui::paint::IconSource;
use crate::ui::state::WidgetId;
use crate::ui::widget::Widget;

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

/// Shows a [`Dock`]: `title` names each panel, `content` draws the panel each group shows, clipped
/// to its rect.
///
/// ```rust,no_run
/// # use aurea::ui::{Dock, DockView, Ui};
/// # fn f(ui: &mut Ui<'_, u8>, dock: &mut Dock<u8>) -> aurea::AureaResult<()> {
/// let at = aurea::Rect::new(0.0, 0.0, 800.0, 600.0);
/// DockView::new(
///     dock,
///     |panel| if panel == 1 { "Layers" } else { "Brushes" },
///     |ui: &mut Ui<'_, u8>, _panel, rect| {
///         let back = ui.theme.palette.surface;
///         ui.fill(rect, back)
///     },
/// )
/// .show(ui, 1, at)?;
/// # Ok(())
/// # }
/// ```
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
    pub fn dirty(mut self, dirty: impl Fn(P) -> bool + 'd) -> Self {
        self.marks.dirty = Some(Box::new(dirty));
        self
    }

    /// Draws the icon `icon` gives before each tab's title.
    pub fn icon(mut self, icon: impl Fn(P) -> Option<IconSource<'d>> + 'd) -> Self {
        self.marks.icon = Some(Box::new(icon));
        self
    }

    /// Draws the dock in `rect`.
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
        dock.feel = feel;
        dock.tab_events.clear();
        let style = style.unwrap_or_else(|| DockStyle::new(ui.theme));
        let whole = rect;
        // Strips stay out of the zones where the system takes swipes, on the edges they share.
        let rect = clear_of_swipes(rect, canvas(ui), ui.screen().gestures.into());
        dock.tree.layout(rect, style.metrics, &mut dock.layout);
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
                icon_column(
                    ui,
                    id,
                    dock,
                    g,
                    &title,
                    &marks,
                    &style,
                    &mut opened,
                    &mut response,
                )?;
                continue;
            }
            held |= tabs(
                ui,
                id,
                dock,
                g,
                &title,
                &marks,
                &style,
                close_buttons,
                &mut change,
                &mut response,
            )?;
        }
        for (panel, at) in dock.layout.visible() {
            ui.ctx.save()?;
            ui.ctx.clip_rect(at)?;
            let drawn = content(ui, panel, at);
            ui.ctx.restore()?;
            drawn?;
        }
        for &bar in &dock.layout.bars {
            bar_part(ui, id, bar, &style, &mut change)?;
        }
        float::show(
            ui,
            id,
            dock,
            rect,
            &title,
            &style,
            close_buttons,
            &mut content,
            &mut response,
        )?;
        flyout(
            ui,
            id,
            dock,
            rect,
            opened,
            &style,
            &mut content,
            &mut response,
        )?;
        let tear = tear_off.then_some(style.tear_size);
        follow_drag(ui, dock, held, &title, &marks, &style, tear, &mut response)?;
        let changed = match change {
            Some(Change::Activate(panel)) => {
                !dock.tree.is_active(panel) && dock.tree.activate(panel)
            }
            Some(Change::Ratio(index, ratio)) => dock.tree.set_ratio(index, ratio),
            None => false,
        };
        if changed {
            response.changed = true;
            ui.mark_changed();
        }
        Ok(response)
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
