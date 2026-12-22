//! The flyout a collapsed group opens over its column.

use super::{Dock, DockStyle};
use crate::AureaResult;
use crate::render::Rect;
use crate::ui::frame::{Response, Ui};
use crate::ui::state::WidgetId;

/// Opens the flyout of the icon pressed this frame, and draws the one that is open, as a popup
/// card beside its group's column. The card closes on Escape, a press outside, or another popup
/// taking over, and the flyout with it.
#[allow(clippy::too_many_arguments)]
pub(super) fn flyout<Id: WidgetId, P: Copy + PartialEq>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    dock: &mut Dock<P>,
    area: Rect,
    opened: Option<(P, Rect)>,
    style: &DockStyle,
    content: &mut impl FnMut(&mut Ui<'_, Id>, P, Rect) -> AureaResult<()>,
    response: &mut Response,
) -> AureaResult<()> {
    if let Some((panel, group)) = opened {
        if !dock.tree.is_active(panel) && dock.tree.activate(panel) {
            response.changed = true;
            ui.mark_changed();
        }
        let width = dock
            .widths
            .iter()
            .find(|(p, _)| *p == panel)
            .map_or(style.tear_size.width, |&(_, width)| width)
            .max(style.metrics.min_part);
        ui.open_popup_card(id, flyout_rect(group, area, width));
        dock.flyout = Some(panel);
    }
    let Some(panel) = dock.flyout else {
        return Ok(());
    };
    if !dock.tree.is_collapsed(panel) {
        if ui.is_menu_open(id) {
            ui.close_popup();
        }
        dock.flyout = None;
        return Ok(());
    }
    ui.popup_card(id, |ui, inner| content(ui, panel, inner))?;
    if !ui.is_menu_open(id) {
        dock.flyout = None;
    }
    Ok(())
}

/// The flyout of the column `group`: beside it, on the side with room, as wide as the group was.
pub(super) fn flyout_rect(group: Rect, area: Rect, width: f32) -> Rect {
    let width = width.min((area.width - group.width).max(0.0));
    let x = if group.center().x < area.center().x {
        group.right()
    } else {
        group.x - width
    };
    Rect::new(x, group.y, width, (area.bottom() - group.y).max(0.0))
}
