//! The flyout a collapsed group opens over its column.

use super::{Dock, DockStyle};
use crate::render::Rect;
use crate::ui::frame::{Response, Ui};
use crate::ui::state::WidgetId;

/// Opens the flyout of the icon pressed this frame, and says which panel the open one shows, in
/// a popup card beside its group's column. The card closes on Escape, a press outside, or another
/// popup taking over, and the flyout with it.
pub(super) fn open<Id: WidgetId, P: Copy + PartialEq>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    dock: &mut Dock<P>,
    area: Rect,
    opened: Option<(P, Rect)>,
    style: &DockStyle,
    response: &mut Response,
) -> Option<P> {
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
        ui.open_popup_card(id, flyout_rect(group, area, width, style.metrics.strip));
        dock.flyout = Some(panel);
    }
    let panel = dock.flyout?;
    if !dock.tree.is_collapsed(panel) {
        if ui.is_menu_open(id) {
            ui.close_popup();
        }
        dock.flyout = None;
        return None;
    }
    Some(panel)
}

/// The flyout of the folded `group`, on the side with room, as wide as the group was: beside a
/// column of icons, which is `strip` wide, and above or below a group folded in a column.
pub(super) fn flyout_rect(group: Rect, area: Rect, width: f32, strip: f32) -> Rect {
    if group.width > strip {
        let width = width.min(area.width);
        let x = group.x.min(area.right() - width);
        let (above, below) = (group.y - area.y, area.bottom() - group.bottom());
        return if below >= above {
            Rect::new(x, group.bottom(), width, below.max(0.0))
        } else {
            Rect::new(x, area.y, width, above)
        };
    }
    let width = width.min((area.width - group.width).max(0.0));
    let x = if group.center().x < area.center().x {
        group.right()
    } else {
        group.x - width
    };
    Rect::new(x, group.y, width, (area.bottom() - group.y).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flyout_opens_next_to_its_group_inside_the_dock() {
        let area = Rect::new(0.0, 0.0, 400.0, 300.0);
        let groups = [
            Rect::new(0.0, 0.0, 28.0, 300.0),
            Rect::new(372.0, 0.0, 28.0, 300.0),
            Rect::new(0.0, 0.0, 400.0, 28.0),
            Rect::new(0.0, 272.0, 400.0, 28.0),
        ];
        for group in groups {
            let flyout = flyout_rect(group, area, 260.0, 28.0);
            assert!((flyout.width - 260.0).abs() < 0.01, "{flyout:?}");
            assert!(flyout.height > 200.0, "{flyout:?}");
            assert_eq!(flyout.intersection(area), Some(flyout));
            assert!(flyout.intersection(group).is_none_or(Rect::is_empty));
        }
    }
}
