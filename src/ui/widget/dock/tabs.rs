//! A group's tab strip: drawing, pressing and closing tabs.

use super::data::TabSource;
use super::strip::{icon_rect, icon_room};
use super::view::Change;
use super::{BAR_PART, CLOSE_PART, CloseButtons, DIRTY_DOT, Dock, DockStyle, DockTabEvent};
use crate::AureaResult;
use crate::render::{Icon, Rect};
use crate::ui::component::FocusRing;
use crate::ui::frame::{Eased, Response, Ui};
use crate::ui::paint::{Component, IconMark, IconSource, Label, Surface};
use crate::ui::state::{Channel, Interaction, Key, Sense, WidgetId};

#[allow(clippy::too_many_arguments)]
pub(super) fn tabs<Id: WidgetId, P: Copy + PartialEq>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    dock: &mut Dock<P>,
    g: usize,
    source: &TabSource<'_, '_, '_, P>,
    style: &DockStyle,
    close_buttons: bool,
    change: &mut Option<Change<P>>,
    response: &mut Response,
) -> AureaResult<bool> {
    let group = dock.layout.groups[g].clone();
    ui.fill(group.strip, style.strip)?;
    ui.fill(group.content, style.active_tab)?;
    let mut x = group.strip.x;
    let mut held = false;
    let mut target_x = group.strip.x;
    let mut target_width = 0.0;
    for (i, at) in group.tabs.clone().enumerate() {
        let panel = dock.layout.panels[at];
        let label = Label::new(source.title(panel), style.text).size(style.text_size);
        let dirty = source.dirty(panel);
        let icon = source.icon(panel);
        let close_width = if close_buttons || dirty {
            group.strip.height * 0.75
        } else {
            0.0
        };
        let width =
            (label.width(ui) + style.tab_padding * 2.0 + close_width + icon_room(style, icon))
                .min(style.max_tab);
        let room = (group.strip.right() - x).max(0.0);
        let cell = Rect::new(x, group.strip.y, width.min(room), group.strip.height);
        x += cell.width;
        dock.keep_cell(at, cell);
        let part = u16::try_from(at).unwrap_or(BAR_PART - 1).min(BAR_PART - 1);
        let input = ui.interact(id, part, cell, Sense::Click, true);
        let state = ui.eased(id, part, input);
        response.hovered |= input.hovered;
        response.focused |= input.focused;
        if input.secondary_clicked
            && let Some(at) = ui.secondary_at(id, part)
        {
            dock.tab_events
                .push(DockTabEvent::ContextMenu { panel, at });
            response.secondary_clicked = true;
        }
        press_tab(ui, id, part, dock, panel, input, change);
        held |= input.held && dock.drag == Some(panel);
        let shown = i == group.active;
        if shown {
            target_x = cell.x + 6.0;
            target_width = (cell.width - 12.0).max(0.0);
        }
        let active = ui.animate(
            id,
            part,
            Channel::Value,
            f32::from(u8::from(shown)),
            ui.theme.motion.slide,
        );
        paint_tab(ui, cell, label, active, state, style, close_width, icon)?;
        let hot = input.hovered
            || ui
                .pointer()
                .is_some_and(|p| ui.state.hovers(Key::new(id, CLOSE_PART + part), p));
        let close_shown = close_buttons && (style.close_on == CloseButtons::Always || shown || hot);
        if (close_shown || dirty) && cell.width > 0.0 {
            let close = Rect::new(
                cell.right() - close_width.min(cell.width),
                cell.y,
                close_width.min(cell.width),
                cell.height,
            );
            let close_part = CLOSE_PART + part;
            let close_input = ui.interact(id, close_part, close, Sense::Click, true);
            if close_input.clicked {
                dock.tab_events.push(DockTabEvent::CloseRequested(panel));
            }
            if close_input.secondary_clicked
                && let Some(at) = ui.secondary_at(id, close_part)
            {
                dock.tab_events
                    .push(DockTabEvent::ContextMenu { panel, at });
                response.secondary_clicked = true;
            }
            let eased = ui.eased(id, close_part, close_input);
            if close_input.hovered || close_input.held {
                ui.round(close.inset(2.0), style.radius, style.tab.at(eased))?;
            }
            FocusRing::new(ui.theme, style.radius, eased.focus).paint(ui, close.inset(2.0))?;
            if dirty && !hot {
                let centre = close.center();
                let dot = Rect::new(
                    centre.x - DIRTY_DOT / 2.0,
                    centre.y - DIRTY_DOT / 2.0,
                    DIRTY_DOT,
                    DIRTY_DOT,
                );
                ui.round(dot, DIRTY_DOT / 2.0, style.text)?;
            } else {
                IconMark::new(Icon::Close, style.text).paint(ui, close.inset(5.0))?;
            }
        }
    }
    let part = BAR_PART + u16::try_from(g).unwrap_or(BAR_PART - 1).min(BAR_PART - 1);
    let rate = ui.theme.motion.slide;
    let x = ui.animate(id, part, Channel::Custom(0xD001), target_x, rate);
    let width = ui.animate(id, part, Channel::Custom(0xD002), target_width, rate);
    ui.clipped(group.strip, |ui| {
        ui.round(
            Rect::new(x, group.strip.y, width.max(0.0), 2.0),
            1.0,
            style.accent,
        )
    })?;
    Ok(held)
}

pub(super) fn press_tab<Id: WidgetId, P: Copy + PartialEq>(
    ui: &Ui<'_, Id>,
    id: Id,
    part: u16,
    dock: &mut Dock<P>,
    panel: P,
    input: Interaction,
    change: &mut Option<Change<P>>,
) {
    if let Some(press) = ui.press(id, part) {
        dock.press = Some((panel, press.at));
        *change = Some(Change::Activate(panel));
    }
    if input.clicked {
        *change = Some(Change::Activate(panel));
    }
    let Some((pressed, from)) = dock.press else {
        return;
    };
    if pressed != panel {
        return;
    }
    if !input.held {
        dock.press = None;
        return;
    }
    let far = ui
        .pointer()
        .is_some_and(|at| at.distance_to(from) > dock.feel.drag_from);
    if dock.drag.is_none() && far {
        dock.drag = Some(panel);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_tab<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    cell: Rect,
    label: Label<'_>,
    active: f32,
    state: Eased,
    style: &DockStyle,
    close_width: f32,
    icon: Option<IconSource<'_>>,
) -> AureaResult<()> {
    let top = Rect::new(cell.x, cell.y, cell.width, cell.height + style.radius);
    let fill = style.tab.at(state).mix(style.active_tab, active);
    ui.ctx.save()?;
    ui.ctx.clip_rect(cell)?;
    Surface::new(fill).radius(style.radius).paint(ui, top)?;
    ui.ctx.restore()?;
    FocusRing::new(ui.theme, style.radius, state.focus).paint(ui, cell.inset(2.0))?;
    let color = style.text.mix(style.active_text, active);
    let room = icon_room(style, icon);
    if let Some(icon) = icon {
        IconMark::new(icon, color).paint(ui, icon_rect(cell, style))?;
    }
    Label { color, ..label }.centered().paint(
        ui,
        Rect::new(
            cell.x + room,
            cell.y,
            (cell.width - close_width - room).max(0.0),
            cell.height,
        )
        .inset_xy(style.tab_padding / 2.0, 0.0),
    )
}
