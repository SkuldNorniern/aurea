//! A collapsed group: its column of icons.

use super::view::TabMarks;
use super::{Dock, DockStyle, ICON_GAP, ICON_LAST, ICON_PART};
use crate::AureaResult;
use crate::render::Rect;
use crate::ui::accessibility::Role;
use crate::ui::component::FocusRing;
use crate::ui::frame::{Response, Ui};
use crate::ui::paint::{Component, IconMark, IconSource, Label, Surface};
use crate::ui::state::{Sense, WidgetId};

/// A collapsed group: a button of each tab's icon, or its title's first letter without one. A
/// press opens that panel's flyout.
#[allow(clippy::too_many_arguments)]
pub(super) fn icon_column<'t, Id: WidgetId, P: Copy + PartialEq>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    dock: &Dock<P>,
    g: usize,
    title: &impl Fn(P) -> &'t str,
    marks: &TabMarks<'_, P>,
    style: &DockStyle,
    opened: &mut Option<(P, Rect)>,
    response: &mut Response,
) -> AureaResult<()> {
    let group = &dock.layout.groups[g];
    ui.fill(group.strip, style.strip)?;
    let size = style.metrics.strip;
    for (i, at) in group.tabs.clone().enumerate() {
        let panel = dock.layout.panels[at];
        let y = group.strip.y + size * f32::from(u16::try_from(i).unwrap_or(u16::MAX));
        if y >= group.strip.bottom() {
            break;
        }
        let cell = Rect::new(group.strip.x, y, size.min(group.strip.width), size);
        let part = ICON_PART + u16::try_from(at).unwrap_or(ICON_LAST).min(ICON_LAST);
        let input = ui.interact(id, part, cell, Sense::Click, true);
        let state = ui.eased(id, part, input);
        response.hovered |= input.hovered;
        response.focused |= input.focused;
        let name = title(panel);
        ui.accessible_description(id, part, Role::Button, name, None);
        if input.clicked {
            *opened = Some((panel, group.rect));
        }
        let open = dock.flyout == Some(panel);
        let fill = style
            .tab
            .at(state)
            .mix(style.active_tab, f32::from(u8::from(open)));
        let inner = cell.inset(2.0);
        Surface::new(fill).radius(style.radius).paint(ui, inner)?;
        FocusRing::new(ui.theme, style.radius, state.focus).paint(ui, inner)?;
        let color = if open || i == group.active {
            style.active_text
        } else {
            style.text
        };
        if let Some(icon) = marks.icon(panel) {
            let side = size * 0.5;
            let at = cell.center();
            IconMark::new(icon, color).paint(
                ui,
                Rect::new(at.x - side / 2.0, at.y - side / 2.0, side, side),
            )?;
        } else {
            let first = name.chars().next().map_or(0, char::len_utf8);
            Label::new(&name[..first], color)
                .size(style.text_size)
                .centered()
                .paint(ui, cell)?;
        }
    }
    Ok(())
}

/// Room a tab's icon takes before its title, none without an icon.
pub(super) fn icon_room(style: &DockStyle, icon: Option<IconSource<'_>>) -> f32 {
    if icon.is_some() {
        style.metrics.strip * 0.5 + ICON_GAP
    } else {
        0.0
    }
}

/// The square an icon fills at the start of a tab.
pub(super) fn icon_rect(cell: Rect, style: &DockStyle) -> Rect {
    let size = style.metrics.strip * 0.5;
    Rect::new(
        cell.x + style.tab_padding / 2.0,
        cell.center().y - size / 2.0,
        size,
        size,
    )
}
