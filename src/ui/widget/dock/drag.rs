//! Dragging: the bars that resize splits, and tabs that move to another group or float.

use super::strip::{icon_rect, icon_room};
use super::view::{Change, TabMarks};
use super::{BAR_GRAB, BAR_PART, Dock, DockBar, DockLayout, DockSide, DockStyle};
use crate::AureaResult;
use crate::render::{Point, Rect, Size};
use crate::ui::frame::{Response, Ui};
use crate::ui::layout::Axis;
use crate::ui::paint::{Component, IconMark, Label, Surface};
use crate::ui::state::{Sense, WidgetId};
use crate::window::CursorIcon;

pub(super) fn bar_part<Id: WidgetId, P>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    bar: DockBar,
    style: &DockStyle,
    change: &mut Option<Change<P>>,
) -> AureaResult<()> {
    let part = BAR_PART.saturating_add(u16::try_from(bar.index).unwrap_or(u16::MAX));
    let reach = match bar.axis {
        Axis::Row => bar.rect.inset_xy(-3.0, 0.0),
        Axis::Column => bar.rect.inset_xy(0.0, -3.0),
    };
    let input = ui.interact(id, part, reach, Sense::Hover, true);
    let state = ui.eased(id, part, input);
    let (arrows, line) = match bar.axis {
        Axis::Row => (
            CursorIcon::ResizeHorizontal,
            Rect::new(bar.rect.center().x - 0.5, bar.rect.y, 1.0, bar.rect.height),
        ),
        Axis::Column => (
            CursorIcon::ResizeVertical,
            Rect::new(bar.rect.x, bar.rect.center().y - 0.5, bar.rect.width, 1.0),
        ),
    };
    if input.hovered || input.held {
        ui.set_cursor(arrows);
    }
    // Where on the bar the press landed, so it does not jump to the pointer.
    if let Some(press) = ui.press(id, part) {
        let off = along(bar, press.at) - along(bar, bar.rect.center());
        ui.set_animated(id, part, BAR_GRAB, off);
    }
    if input.held
        && let Some(at) = ui.pointer()
    {
        let off = ui.animated(id, part, BAR_GRAB).unwrap_or(0.0);
        // Setting it again keeps it for the next frame.
        ui.set_animated(id, part, BAR_GRAB, off);
        let at = match bar.axis {
            Axis::Row => Point::new(at.x - off, at.y),
            Axis::Column => Point::new(at.x, at.y - off),
        };
        *change = Some(Change::Ratio(
            bar.index,
            ratio_at(bar, at, style.metrics.gap),
        ));
    }
    let lit = state.hover.max(state.press);
    ui.fill(line, style.bar.mix(style.accent, lit))
}

pub(super) fn along(bar: DockBar, at: Point) -> f32 {
    match bar.axis {
        Axis::Row => at.x,
        Axis::Column => at.y,
    }
}

pub(super) fn ratio_at(bar: DockBar, at: Point, gap: f32) -> f32 {
    let (from, length, p) = match bar.axis {
        Axis::Row => (bar.span.x, bar.span.width, at.x),
        Axis::Column => (bar.span.y, bar.span.height, at.y),
    };
    let room = (length - gap).max(1.0);
    (p - from - gap / 2.0) / room
}

#[allow(clippy::too_many_arguments)]
pub(super) fn follow_drag<'t, Id: WidgetId, P: Copy + PartialEq>(
    ui: &mut Ui<'_, Id>,
    dock: &mut Dock<P>,
    held: bool,
    title: &impl Fn(P) -> &'t str,
    marks: &TabMarks<'_, P>,
    style: &DockStyle,
    tear: Option<Size>,
    response: &mut Response,
) -> AureaResult<()> {
    let Some(panel) = dock.drag else {
        return Ok(());
    };
    // Escape puts the panel back; the held press must not start the drag again
    if ui.is_escape_pressed() {
        dock.drag = None;
        dock.target = None;
        dock.press = None;
        return Ok(());
    }
    if !held {
        let target = dock.target.take();
        if let Some((beside, side)) = target
            && dock.tree.move_to(panel, beside, side)
        {
            response.changed = true;
            ui.mark_changed();
        }
        // Dropped on no group: it comes away from the dock, where it was let go.
        if let (None, Some(Size { width, height }), Some(at)) = (target, tear, ui.pointer())
            && dock.float(panel, Rect::new(at.x - width / 2.0, at.y, width, height))
        {
            response.changed = true;
            ui.mark_changed();
        }
        dock.drag = None;
        dock.press = None;
        return Ok(());
    }
    response.held = true;
    ui.set_cursor(CursorIcon::Move);
    let Some(at) = ui.pointer() else {
        return Ok(());
    };
    dock.target = drop_target(&dock.layout, at);
    if let Some((_, side)) = dock.target
        && let Some(group) = dock.layout.group_at(at)
    {
        let shown = side.preview(group.content).inset(4.0);
        Surface::new(style.preview)
            .radius(style.radius)
            .border(1.0, style.accent)
            .paint(ui, shown)?;
    }
    let label = Label::new(title(panel), style.active_text).size(style.text_size);
    let icon = marks.icon(panel);
    let room = icon_room(style, icon);
    let width = (label.width(ui) + style.tab_padding * 2.0 + room).min(style.max_tab);
    let chip = Rect::new(at.x + 12.0, at.y + 8.0, width, style.metrics.strip);
    Surface::new(style.active_tab)
        .radius(style.radius)
        .border(1.0, style.accent)
        .paint(ui, chip)?;
    if let Some(icon) = icon {
        IconMark::new(icon, style.active_text).paint(ui, icon_rect(chip, style))?;
    }
    label.centered().paint(
        ui,
        Rect::new(
            chip.x + room,
            chip.y,
            (chip.width - room).max(0.0),
            chip.height,
        )
        .inset_xy(style.tab_padding / 2.0, 0.0),
    )
}

pub(super) fn drop_target<P: Copy>(layout: &DockLayout<P>, at: Point) -> Option<(P, DockSide)> {
    let group = layout.group_at(at)?;
    let beside = *layout.panels.get(group.tabs.start)?;
    let side = if group.strip.contains(at) {
        DockSide::Center
    } else {
        DockSide::at(group.content, at)
    };
    Some((beside, side))
}
