//! A tab bar: labels in a row, each sized to its text, and a line under the picked one that slides
//! to the next. Tabs that do not fit follow the bar's [`TabOverflow`].

use std::cmp::Ordering;

use super::Widget;
use super::look::Look;
use super::scroll::{dominant_axis, scroll_into_view};
use crate::AureaResult;
use crate::render::{Color, Icon, Point, Rect};
use crate::ui::MenuItem;
use crate::ui::accessibility::Role;
use crate::ui::component::{FocusRing, StateColors};
use crate::ui::frame::{Eased, Response, Ui};
use crate::ui::paint::{Component, IconMark, Label, Mark, MarkShape, Surface, TextSize};
use crate::ui::state::{Channel, Interaction, Key, Sense, WidgetId};
use crate::ui::theme::Theme;
use crate::window::{KeyCode, PointerKind};

const LINE_X: u16 = u16::MAX;
const LINE_W: u16 = u16::MAX - 1;
const MORE_PART: u16 = u16::MAX - 2;
const LEFT_PART: u16 = u16::MAX - 3;
const RIGHT_PART: u16 = u16::MAX - 4;
/// First part of the tabs' close buttons, in the order of the tabs.
const CLOSE_PART: u16 = 0x8000;
/// Tabs take parts up to here, and their close buttons as many from [`CLOSE_PART`]; the bar's own
/// state sits past them.
const TABS_END: u16 = 0x7FF0;
/// Part id for the bar's stored values: scroll, drag anchor and the pick last seen.
const STATE_PART: u16 = u16::MAX - 6;
const SCROLL: Channel = Channel::Custom(0x7AB0);
const ANCHOR: Channel = Channel::Custom(0x7AB1);
const SEEN: Channel = Channel::Custom(0x7AB2);
/// How far a tab has made way for a dragged one.
const SHIFT: Channel = Channel::Custom(0x7AB3);
const EDGE_SCROLL: Channel = Channel::Custom(0x7AB4);
const MORE_LABEL: &str = "More";
/// Side of the More button's drop-down mark.
const MORE_MARK: f32 = 8.0;
/// Logical pixels a pointer must move before a press on a tab scrolls the row.
const DRAG_SLOP: f32 = 6.0;
/// Width of each edge zone that scrolls the row one step.
const EDGE: f32 = 16.0;
const EDGE_STEP: f32 = 96.0;

/// What a tab bar does with tabs that do not fit its width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum TabOverflow {
    /// Tabs narrow to [`TabStyle::min_width`] and their labels end in an ellipsis. When the
    /// narrowest still do not fit, the row scrolls as with [`Self::Scroll`].
    Shrink,
    /// The row scrolls: the wheel, a drag or a touch moves it, and the edge zones step it. A move
    /// from the keyboard, or a pick the app changes, scrolls the pick into view.
    #[default]
    Scroll,
    /// The tabs that do not fit go behind a trailing "More" button, which opens a menu of them.
    /// Picking one shows it in place of the last tab shown. A bar no wider than the button scrolls
    /// as with [`Self::Scroll`].
    Menu,
}

/// A tab the user put in another place, from [`TabBar::reorder`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TabMove {
    /// Where it was.
    pub from: usize,
    /// Where it is now.
    pub to: usize,
}

impl TabMove {
    /// Does the move on `items`, in the order the tabs are: the ones between shift over. Nothing
    /// when either end is past the items.
    pub fn apply<T>(self, items: &mut [T]) {
        let Self { from, to } = self;
        if from.max(to) >= items.len() {
            return;
        }
        match from.cmp(&to) {
            Ordering::Less => items[from..=to].rotate_left(1),
            Ordering::Greater => items[to..=from].rotate_right(1),
            Ordering::Equal => {}
        }
    }

    /// Where the tab at `i` is after the move.
    fn follow(self, i: usize) -> usize {
        let Self { from, to } = self;
        if i == from {
            to
        } else if from < i && i <= to {
            i - 1
        } else if to <= i && i < from {
            i + 1
        } else {
            i
        }
    }
}

/// How a tab bar looks.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct TabStyle {
    /// Tab fill by state.
    pub tab: StateColors,
    /// Unpicked label colour.
    pub text: Color,
    /// Picked label colour.
    pub picked_text: Color,
    /// Line under the picked tab.
    pub line: Color,
    /// Under the whole bar, across its width.
    pub rule: Color,
    /// Line thickness.
    pub line_width: f32,
    /// Space either side of a label.
    pub padding: f32,
    /// Space between tabs.
    pub gap: f32,
    /// Corner radius of each tab.
    pub radius: f32,
    /// Label size.
    pub text_size: TextSize,
    /// The narrowest a tab shrinks to under [`TabOverflow::Shrink`], padding included.
    pub min_width: f32,
    /// Side of a tab's close button, see [`TabBar::close`].
    pub close_size: f32,
}

crate::ui::builders::builders!(TabStyle {
    tab: StateColors,
    text: Color,
    picked_text: Color,
    line: Color,
    rule: Color,
    line_width: f32,
    padding: f32,
    gap: f32,
    radius: f32,
    text_size: TextSize,
    min_width: f32,
    close_size: f32,
});

impl TabStyle {
    /// Default style from the theme.
    pub fn new(theme: &Theme) -> Self {
        let p = theme.palette;
        Self {
            tab: StateColors::new(p.hover.with_alpha(0), p.hover, p.pressed),
            text: p.dim,
            picked_text: p.text,
            line: p.accent,
            rule: p.border,
            line_width: 2.0,
            padding: theme.padding * 1.2,
            gap: 2.0,
            radius: theme.radius.min(6.0),
            text_size: TextSize::Strong,
            min_width: 56.0,
            close_size: 16.0,
        }
    }
}

/// One tab of a [`TabBar`], for its painter.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Tab<'v> {
    /// The tab's text.
    pub label: &'v str,
    /// Its visible part, which the face and label are drawn in: empty when it is not shown, and cut
    /// at the bar's edges when it is partly scrolled off.
    pub rect: Rect,
    /// Its hover, press and focus, eased.
    pub state: Eased,
    /// How far it is picked, 0 unpicked to 1 picked, eased.
    pub picked: f32,
    /// Its close button, when it has one and all of the tab is shown.
    pub close: Option<Rect>,
    /// The close button's hover and press, eased.
    pub close_state: Eased,
}

/// What a [`TabBar`] draws, from [`TabBar::look`].
///
/// The tabs are one [`Look`] between them: the line under the picked tab slides across the bar,
/// so it is shared, and each tab is a [`Tab`] in `tabs`, from the left.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct TabBarParts<'v> {
    /// The tabs, from the left, shown or not.
    pub tabs: Vec<Tab<'v>>,
    /// The line under the picked tab, when it is shown wide enough and in the bar.
    pub line: Option<Rect>,
    /// The rule across the bottom of the bar.
    pub rule: Rect,
    /// The More button, under [`TabOverflow::Menu`] while tabs are behind it.
    pub more: Option<Tab<'v>>,
    /// The More button's drop-down mark, when it has one.
    pub more_mark: Option<Rect>,
    /// The zones at the left and right edge that step a scrolled row, when it can go that way.
    pub edges: [Option<Rect>; 2],
    /// The tab being dragged, which goes over the others.
    pub dragged: Option<usize>,
    /// Whether tabs take input; the default look fades when not.
    pub enabled: bool,
    /// The style it draws with, the theme's unless one was given.
    pub style: TabStyle,
}

/// `labels` in a row from the rect's left, the one at `selected` picked.
///
/// Tabs that do not fit follow the [`TabOverflow`] set with [`TabBar::overflow`]; the default
/// scrolls the row. Whatever the bar, the arrow keys and Home and End never leave the pick on a tab
/// that is not shown: it is scrolled in, or, under `Menu`, swapped in for the last tab shown. A
/// tab hit or drawn is only its visible part, and the accessibility tree lists every tab, shown or
/// not, with the pick set on the one picked: one out of view at the bar's edge it is past, one
/// behind the More button on that button.
///
/// A `selected` past the labels shows no tab as picked and is left as it is until a click or a key.
///
/// ```rust,no_run
/// # use aurea::ui::{TabBar, Ui};
/// # fn f(ui: &mut Ui<'_, u8>, tab: &mut usize) -> aurea::AureaResult<()> {
/// let labels = ["General", "Display", "Input"];
/// let at = aurea::Rect::new(0.0, 0.0, 400.0, 32.0);
/// TabBar::new(&labels, tab).show(ui, 1, at)?;
/// # Ok(())
/// # }
/// ```
///
/// Tabs the user can close and put in another order:
///
/// ```rust,no_run
/// # use aurea::ui::{TabBar, Ui};
/// # fn f(ui: &mut Ui<'_, u8>, files: &mut Vec<String>, tab: &mut usize) -> aurea::AureaResult<()> {
/// let at = aurea::Rect::new(0.0, 0.0, 400.0, 32.0);
/// let (mut closed, mut moved) = (None, None);
/// let labels: Vec<&str> = files.iter().map(String::as_str).collect();
/// TabBar::new(&labels, tab)
///     .close(&mut closed)
///     .reorder(&mut moved)
///     .show(ui, 1, at)?;
/// if let Some(moved) = moved {
///     moved.apply(files);
/// }
/// if let Some(i) = closed {
///     files.remove(i);
///     if *tab > i || *tab == files.len() {
///         *tab = tab.saturating_sub(1);
///     }
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
#[must_use = "a widget does nothing until it is shown"]
pub struct TabBar<'v> {
    labels: &'v [&'v str],
    selected: &'v mut usize,
    style: Option<TabStyle>,
    enabled: bool,
    overflow: TabOverflow,
    more_label: &'v str,
    more_mark: bool,
    close: Option<&'v mut Option<usize>>,
    reorder: Option<&'v mut Option<TabMove>>,
}

impl<'v> TabBar<'v> {
    /// Creates a tab bar for `labels`, scrolling when they do not fit.
    pub fn new(labels: &'v [&'v str], selected: &'v mut usize) -> Self {
        Self {
            labels,
            selected,
            style: None,
            enabled: true,
            overflow: TabOverflow::default(),
            more_label: MORE_LABEL,
            more_mark: false,
            close: None,
            reorder: None,
        }
    }

    /// Sets the look; defaults to the theme's.
    pub fn style(mut self, style: TabStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// Whether tabs take input.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// What happens to tabs that do not fit; see [`TabOverflow`].
    pub fn overflow(mut self, overflow: TabOverflow) -> Self {
        self.overflow = overflow;
        self
    }

    /// The More button's label, "More" by default.
    pub fn more_label(mut self, label: &'v str) -> Self {
        self.more_label = label;
        self
    }

    /// Whether the More button draws a drop-down mark after its label.
    pub fn more_mark(mut self, mark: bool) -> Self {
        self.more_mark = mark;
        self
    }

    /// Gives each tab a close button, and puts the tab the user asked to close in `closed`: with
    /// the button, a middle click, or Delete on the focused tab. The bar only asks. The app takes
    /// the tab away, or keeps it, and moves its pick.
    pub fn close(mut self, closed: &'v mut Option<usize>) -> Self {
        *closed = None;
        self.close = Some(closed);
        self
    }

    /// Lets the user drag a tab to another place, or move the focused one with Ctrl+Shift+PageUp
    /// and PageDown, and puts the move in `moved`. The pick follows it at once, so the app does
    /// [`TabMove::apply`] on what the labels came from before the next frame. Escape puts a dragged
    /// tab back. A finger scrolls a row that does not fit instead.
    pub fn reorder(mut self, moved: &'v mut Option<TabMove>) -> Self {
        *moved = None;
        self.reorder = Some(moved);
        self
    }

    /// Draws the tab bar in `rect`.
    pub fn show<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<Response> {
        Widget::show(self, ui, id, rect)
    }
}

impl<'v> TabBar<'v> {
    /// Takes the input as [`TabBar::show`] does and works out what it would draw, without drawing.
    /// The app draws it, or [`Look::paint_default`] does, or its pieces [`Look::paint_rule`],
    /// [`Look::paint_tab`], [`Look::paint_line`], [`Look::paint_more`] and [`Look::paint_edges`].
    /// The tabs show the pick as it stood when the frame began, so a click shows on them from the
    /// next frame. The line goes to the new pick in this frame.
    pub fn look<Id: WidgetId>(
        mut self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> Look<TabBarParts<'v>> {
        let style = self.style.unwrap_or_else(|| TabStyle::new(ui.theme));
        let n = self.labels.len();
        let (nat, more_w) = self.widths(ui, style);
        let mut response = Response {
            rect,
            ..Response::default()
        };

        let mut selected = *self.selected;
        let asked = tab_keys(ui, id, n);
        let (picked, keyed) = pick_by_keys(ui, id, n, &mut selected);
        if picked {
            response.changed = true;
            ui.mark_changed();
        }
        // a pick that moved since the last frame, by keys or by the app, is scrolled to, as is the
        // tab a key landed on
        let seen = ui.animated(id, STATE_PART, SEEN);
        let pick_moved = keyed || seen != Some(index_f32(selected));
        ui.set_animated(id, STATE_PART, SEEN, index_f32(selected));

        let mut strip = strip(
            self.overflow,
            &nat,
            selected,
            rect.width,
            style.gap,
            style.min_width,
            more_w + style.gap,
        );
        let max = if strip.scrolls {
            (strip.width - rect.width).max(0.0)
        } else {
            0.0
        };
        let to = strip.cells.get(selected).copied().flatten();
        let drag = (self.reorder.is_some() && self.enabled && (max <= 0.0 || !by_finger(ui)))
            .then(|| TabDrag::now(ui, id, &strip))
            .flatten();
        let to = to.filter(|_| pick_moved);
        let (mut offset, scrolling) = scroll(ui, id, n, rect, max, to, drag.is_none());
        let dropped = drag.and_then(|drag| {
            offset = drag.scroll_at_edges(ui, id, rect, offset, max);
            drag.make_way(ui, id, &mut strip, offset, style.gap)
        });
        let dragged = drag.map(|drag| drag.tab);

        let more_at = strip
            .more
            .then(|| Rect::new(rect.right() - more_w, rect.y, more_w, rect.height));
        let (states, clicked, flags) = tab_states(
            ui,
            id,
            self.labels,
            &strip,
            (rect, offset, more_at),
            selected,
            self.enabled,
        );
        response.hovered |= flags.0;
        response.focused |= flags.1;
        // a drag that moved the tab or the row is not a click on the tab it began on
        if let Some(i) = clicked.filter(|_| !scrolling && dragged.is_none())
            && i != selected
        {
            selected = i;
            response.changed = true;
            ui.mark_changed();
            if response.focused {
                ui.state.give_focus(Some(Key::new(id, tab_part(i))));
            }
        }

        let closes = close_buttons(
            ui,
            id,
            self.labels,
            &strip,
            (rect, offset),
            style,
            self.enabled && self.close.is_some(),
        );
        let mut more = None;
        let mut more_mark = None;
        if let Some(at) = more_at {
            let shown = more_button(
                ui,
                id,
                at,
                self.enabled,
                self.more_label,
                self.labels,
                &strip,
            );
            response.hovered |= shown.1.hovered;
            response.focused |= shown.1.focused;
            more = Some(shown.0);
            let mark = Rect::new(
                at.right() - style.padding - MORE_MARK,
                at.y + (at.height - MORE_MARK) / 2.0,
                MORE_MARK,
                MORE_MARK,
            );
            more_mark = self.more_mark.then_some(mark);
        }
        if let Some(i) = ui
            .menu_picked_tag(id)
            .and_then(|tag| usize::try_from(tag).ok())
            .filter(|&i| i < n && i != selected)
        {
            selected = i;
            response.changed = true;
            ui.mark_changed();
        }
        let asked = Asked {
            close: asked
                .close
                .or(closes.iter().position(|close| close.clicked)),
            moved: asked.moved.or(dropped),
        };
        if self.answer(ui, id, asked, &mut selected) {
            response.changed = true;
            ui.mark_changed();
        }
        // a tab that moved still sits where it was in this frame's strip
        let lined = match dropped {
            Some(_) => *self.selected,
            None => selected,
        };
        if selected != *self.selected {
            *self.selected = selected;
        }

        let (edges, offset) = edge_zones(ui, id, rect, offset, max, self.enabled);
        ui.set_animated(id, STATE_PART, SCROLL, offset);
        let line = slide_line(
            ui,
            id,
            rect,
            strip.cells.get(lined).copied().flatten(),
            offset,
            style,
        );

        let tabs = states
            .into_iter()
            .zip(closes)
            .enumerate()
            .map(|(i, ((label, state, picked), close))| Tab {
                label,
                rect: visible(rect, strip.cells[i], offset),
                state,
                picked,
                close: close.rect,
                close_state: close.state,
            })
            .collect();
        Look {
            rect,
            // no input of its own: the bar is as enabled as it was asked to be
            state: Eased {
                enabled: f32::from(u8::from(self.enabled)),
                ..Eased::default()
            },
            held_at: None,
            response,
            parts: TabBarParts {
                tabs,
                line,
                rule: Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
                more,
                more_mark,
                edges,
                dragged,
                enabled: self.enabled,
                style,
            },
        }
    }
}

impl TabBar<'_> {
    /// How wide each tab is by itself, and the More button.
    fn widths<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, style: TabStyle) -> (Vec<f32>, f32) {
        let close_w = if self.close.is_some() {
            style.close_size
        } else {
            0.0
        };
        let nat = self
            .labels
            .iter()
            .map(|&label| {
                Label::new(label, style.text)
                    .size(style.text_size)
                    .width(ui)
                    + style.padding * 2.0
                    + close_w
            })
            .collect();
        let mark_w = if self.more_mark {
            MORE_MARK + style.padding * 0.5
        } else {
            0.0
        };
        let more_w = Label::new(self.more_label, style.text)
            .size(style.text_size)
            .width(ui)
            + style.padding * 2.0
            + mark_w;
        (nat, more_w)
    }

    /// Hands what was asked to the app's slots, where it gave them, and lets the pick follow a tab
    /// that moved. Whether it asked for anything.
    fn answer<Id: WidgetId>(
        &mut self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        asked: Asked,
        selected: &mut usize,
    ) -> bool {
        let mut any = false;
        if let Some(slot) = &mut self.close {
            **slot = asked.close;
            any |= asked.close.is_some();
        }
        if let Some(slot) = &mut self.reorder {
            **slot = asked.moved;
            if let Some(moved) = asked.moved {
                *selected = moved.follow(*selected);
                settle(ui, id, self.labels.len(), *selected, moved);
                any = true;
            }
        }
        any
    }
}

/// Whether the pointer scrolls what it drags, as a finger does.
fn by_finger<Id: WidgetId>(ui: &Ui<'_, Id>) -> bool {
    match ui.pointer_kind() {
        PointerKind::Touch => true,
        PointerKind::Pen => false,
        _ => ui.state.touch_scrolling,
    }
}

/// What the keyboard and the middle button ask of a tab, beyond picking it.
#[derive(Clone, Copy, Debug, Default)]
struct Asked {
    close: Option<usize>,
    moved: Option<TabMove>,
}

fn tab_keys<Id: WidgetId>(ui: &Ui<'_, Id>, id: Id, n: usize) -> Asked {
    let mut asked = Asked {
        close: (0..n).find(|&i| ui.state.middle == Some(Key::new(id, tab_part(i)))),
        moved: None,
    };
    let Some(from) = (0..n).find(|&i| ui.state.focus == Some(Key::new(id, tab_part(i)))) else {
        return asked;
    };
    let mut to = from;
    for (key, mods) in ui.keys() {
        match key {
            KeyCode::Delete => asked.close = Some(from),
            KeyCode::PageUp if mods.ctrl && mods.shift => to = to.saturating_sub(1),
            KeyCode::PageDown if mods.ctrl && mods.shift => to = (to + 1).min(n - 1),
            _ => {}
        }
    }
    asked.moved = (to != from).then_some(TabMove { from, to });
    asked
}

/// Puts the eased values of tabs that just changed places where they belong, since they are kept
/// by place: nothing makes way any more and only `selected` is lit. The keyboard follows too.
fn settle<Id: WidgetId>(ui: &mut Ui<'_, Id>, id: Id, n: usize, selected: usize, moved: TabMove) {
    let focus = (0..n).find(|&i| ui.state.focus == Some(Key::new(id, tab_part(i))));
    for i in 0..n {
        ui.set_animated(id, tab_part(i), SHIFT, 0.0);
        let lit = f32::from(u8::from(i == selected));
        ui.set_animated(id, tab_part(i), Channel::Value, lit);
    }
    ui.set_animated(id, STATE_PART, SEEN, index_f32(selected));
    if let Some(i) = focus {
        ui.state
            .give_focus(Some(Key::new(id, tab_part(moved.follow(i)))));
    }
}

/// A tab the pointer drags along the row.
#[derive(Clone, Copy, Debug)]
struct TabDrag {
    tab: usize,
    at: Point,
    /// How far into the tab the press landed.
    grab: f32,
    /// Let go this frame.
    dropped: bool,
}

impl TabDrag {
    /// The drag going, or let go, on a tab of the bar. Escape ends one and drops nothing.
    fn now<Id: WidgetId>(ui: &mut Ui<'_, Id>, id: Id, strip: &Strip) -> Option<Self> {
        let tabs = 0..strip.cells.len();
        let (tab, at, dropped) = tabs.into_iter().find_map(|i| {
            let part = tab_part(i);
            match ui.held_at(id, part) {
                Some(_) => Some((i, ui.pointer()?, false)),
                None => Some((i, ui.let_go_at(id, part)?, true)),
            }
        })?;
        let (_, from, past) = ui.state.drag_from.as_mut()?;
        *past = *past || at.distance_to(*from) > DRAG_SLOP;
        if !*past {
            return None;
        }
        if ui.is_escape_pressed() {
            ui.state.cancel_press();
            return None;
        }
        let anchor = ui
            .animated(id, STATE_PART, ANCHOR)
            .filter(|anchor| !anchor.is_nan())?;
        Some(Self {
            tab,
            at,
            grab: anchor - strip.cells[tab]?.x,
            dropped,
        })
    }

    /// The row's offset, moving on while the tab is held at an end of the bar.
    fn scroll_at_edges<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
        offset: f32,
        max: f32,
    ) -> f32 {
        let step = if self.at.x < rect.x + EDGE {
            -EDGE_STEP
        } else if self.at.x > rect.right() - EDGE {
            EDGE_STEP
        } else {
            0.0
        };
        let to = (offset + step).clamp(0.0, max);
        if self.dropped || to == offset {
            return offset;
        }
        ui.set_animated(id, STATE_PART, EDGE_SCROLL, offset);
        let rate = ui.theme.motion.slide;
        ui.keep_easing();
        ui.animate(id, STATE_PART, EDGE_SCROLL, to, rate)
    }

    /// Moves the tab's cell to the pointer and the ones it passed out of its way. The
    /// move, once let go in another place.
    fn make_way<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        strip: &mut Strip,
        offset: f32,
        gap: f32,
    ) -> Option<TabMove> {
        let mine = strip.cells[self.tab]?;
        let end = strip
            .cells
            .iter()
            .flatten()
            .fold(0.0, |end: f32, cell| end.max(cell.right()));
        // `grab` holds the bar's left too, as the anchor does
        let x = (self.at.x + offset - self.grab).clamp(0.0, (end - mine.w).max(0.0));
        let rate = ui.theme.motion.slide;
        let mut to = self.tab;
        let mut slot = mine.x;
        for (i, cell) in strip.cells.iter_mut().enumerate() {
            let Some(cell) = cell.as_mut().filter(|_| i != self.tab) else {
                continue;
            };
            let middle = cell.x + cell.w / 2.0;
            let shift = if i > self.tab && x + mine.w > middle {
                to = i;
                slot = cell.right() - mine.w;
                -(mine.w + gap)
            } else if i < self.tab && x < middle {
                if to >= self.tab {
                    to = i;
                    slot = cell.x;
                }
                mine.w + gap
            } else {
                0.0
            };
            let shown = ui.animate(id, tab_part(i), SHIFT, shift, rate);
            cell.x += if self.dropped { shift } else { shown };
        }
        strip.cells[self.tab] = Some(Span {
            x: if self.dropped { slot } else { x },
            w: mine.w,
        });
        (self.dropped && to != self.tab).then_some(TabMove { from: self.tab, to })
    }
}

/// A tab's close button this frame.
#[derive(Clone, Copy, Debug, Default)]
struct Close {
    rect: Option<Rect>,
    state: Eased,
    clicked: bool,
}

/// The close button of each tab all of which is shown, when `on`.
fn close_buttons<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    labels: &[&str],
    strip: &Strip,
    (rect, offset): (Rect, f32),
    style: TabStyle,
    on: bool,
) -> Vec<Close> {
    let mut closes = vec![Close::default(); labels.len()];
    if !on {
        return closes;
    }
    for (i, close) in closes.iter_mut().enumerate() {
        let Some(cell) = strip.cells[i] else { continue };
        let shown = visible(rect, Some(cell), offset);
        let side = style.close_size;
        if shown.width < cell.w - 0.5 || shown.width < side * 2.0 {
            continue;
        }
        let at = Rect::new(
            shown.right() - style.padding * 0.5 - side,
            shown.center().y - side / 2.0,
            side,
            side,
        );
        let part = CLOSE_PART + tab_part(i);
        let input = ui.interact_without_focus(id, part, at, Sense::Click, true);
        ui.accessible_description(id, part, Role::Button, "Close", Some(labels[i]));
        *close = Close {
            rect: Some(at),
            state: ui.eased(id, part, input),
            clicked: input.clicked,
        };
    }
    closes
}

/// Moves `selected` by the arrow keys, Home and End from the focused tab, and gives the keyboard to
/// the tab it lands on. Whether it moved, and whether any of those keys came, which shows the
/// focused tab even if the pick stayed.
fn pick_by_keys<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    n: usize,
    selected: &mut usize,
) -> (bool, bool) {
    let last = n.saturating_sub(1);
    let Some(focus) = (0..n).find(|&i| ui.state.focus == Some(Key::new(id, tab_part(i)))) else {
        return (false, false);
    };
    let mut target = None;
    for (key, _) in ui.keys() {
        let at = target.unwrap_or(focus);
        target = match key {
            KeyCode::Right => Some((at + 1).min(last)),
            KeyCode::Left => Some(at.saturating_sub(1)),
            KeyCode::Home => Some(0),
            KeyCode::End => Some(last),
            _ => target,
        };
    }
    let Some(to) = target else {
        return (false, false);
    };
    let moved = to != *selected;
    *selected = to;
    if moved || to != focus {
        ui.state.give_focus(Some(Key::new(id, tab_part(to))));
        ui.mark_changed();
    }
    (moved, true)
}

/// The row's offset into its strip, moved by the wheel, by a drag from a tab, and to bring
/// `to` into view when the pick moved. Also whether a drag scrolled it, so the press is no
/// click. Off with `drags` unset, for a drag that moves a tab.
fn scroll<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    n: usize,
    rect: Rect,
    max: f32,
    to: Option<Span>,
    drags: bool,
) -> (f32, bool) {
    let mut offset = ui
        .animated(id, STATE_PART, SCROLL)
        .unwrap_or(0.0)
        .clamp(0.0, max);
    if let Some(cell) = to {
        scroll_into_view(&mut offset, cell.x, cell.right(), rect.width);
    }
    if max > 0.0 {
        let delta = ui.take_scroll_delta_in(rect);
        let kept = dominant_axis(delta);
        offset += kept.x - kept.y;
    }
    let mut scrolling = false;
    match (0..n).find_map(|i| ui.held_at(id, tab_part(i))) {
        Some(from) => {
            // the content point under the press stays under the pointer; a tab dragged keeps it as
            // where it was taken
            let anchor = ui
                .animated(id, STATE_PART, ANCHOR)
                .filter(|a| !a.is_nan())
                .unwrap_or(from.x + offset);
            ui.set_animated(id, STATE_PART, ANCHOR, anchor);
            if let Some(at) = ui.pointer()
                && max > 0.0
                && drags
                && (at.x - from.x).abs() > DRAG_SLOP
            {
                offset = anchor - at.x;
                scrolling = true;
            }
        }
        None => ui.set_animated(id, STATE_PART, ANCHOR, f32::NAN),
    }
    (offset.clamp(0.0, max), scrolling)
}

/// A tab's label, eased look and how far it is picked.
type TabLook<'v> = (&'v str, Eased, f32);

/// Each tab's input and eased look, the tab a press landed on, and whether any tab is hovered
/// and focused.
fn tab_states<'v, Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    labels: &[&'v str],
    strip: &Strip,
    (rect, offset, more_at): (Rect, f32, Option<Rect>),
    selected: usize,
    enabled: bool,
) -> (Vec<TabLook<'v>>, Option<usize>, (bool, bool)) {
    let mut states = Vec::with_capacity(labels.len());
    let mut clicked = None;
    let mut flags = (false, false);
    for (i, &label) in labels.iter().enumerate() {
        let part = tab_part(i);
        let key = Key::new(id, part);
        let cell = visible(rect, strip.cells[i], offset);
        let input = ui.interact(id, part, cell, Sense::Click, enabled);
        // in the tree: a tab behind the More button is there, one out of view at the bar's edge
        let place = match (strip.cells[i], more_at) {
            (None, Some(more)) => more,
            (cell, _) => in_bar(rect, cell.unwrap_or(strip.row[i]), offset),
        };
        ui.state
            .accessibility_register(key, place, Sense::Click, enabled, true);
        let on = selected == i;
        ui.accessible_description(id, part, Role::Tab, label, None);
        ui.with_accessible(id, part, |node| node.set_selected(on));
        // A tab scrolled out of view keeps the keyboard, and an assistive technology's click picks
        // it: its hit is empty.
        let held = enabled && cell.width <= 0.0 && ui.state.hold_focus(key);
        flags.0 |= input.hovered;
        flags.1 |= input.focused || held;
        if enabled && ui.state.clicked.contains(&key) && !on {
            clicked = Some(i);
        }
        let state = ui.eased(id, part, input);
        let lit = ui.animate(
            id,
            part,
            Channel::Value,
            f32::from(u8::from(on)),
            ui.theme.motion.hover,
        );
        states.push((label, state, lit));
    }
    (states, clicked, flags)
}

/// The More button, which opens a menu of the tabs behind it, with its look and input.
fn more_button<'v, Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    at: Rect,
    enabled: bool,
    label: &'v str,
    labels: &[&'v str],
    strip: &Strip,
) -> (Tab<'v>, Interaction) {
    let input = ui.interact(id, MORE_PART, at, Sense::Click, enabled);
    ui.accessible_description(id, MORE_PART, Role::Button, label, None);
    if input.clicked {
        let items: Vec<MenuItem<'v>> = labels
            .iter()
            .enumerate()
            .filter(|(i, _)| strip.cells[*i].is_none())
            .map(|(i, &label)| MenuItem {
                tag: index_tag(i),
                ..MenuItem::new(label)
            })
            .collect();
        ui.open_menu(id, Point::new(at.x, at.bottom()), items);
    }
    let state = ui.eased(id, MORE_PART, input);
    let tab = Tab {
        label,
        rect: at,
        state,
        picked: f32::from(u8::from(ui.is_menu_open(id))),
        close: None,
        close_state: Eased::default(),
    };
    (tab, input)
}

/// The zones at each edge that step a scrolled row, and the offset after a press on one.
fn edge_zones<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    rect: Rect,
    mut offset: f32,
    max: f32,
    enabled: bool,
) -> ([Option<Rect>; 2], f32) {
    let mut zones = [None, None];
    if max > 0.0 {
        if offset > 0.0 {
            zones[0] = Some(Rect::new(rect.x, rect.y, EDGE.min(rect.width), rect.height));
        }
        if offset < max {
            let x = (rect.right() - EDGE).max(rect.x);
            zones[1] = Some(Rect::new(x, rect.y, EDGE.min(rect.width), rect.height));
        }
    }
    for (part, label, zone) in [
        (LEFT_PART, "Scroll tabs left", zones[0]),
        (RIGHT_PART, "Scroll tabs right", zones[1]),
    ] {
        let Some(zone) = zone else { continue };
        let input = ui.interact_without_focus(id, part, zone, Sense::Click, enabled);
        ui.accessible_description(id, part, Role::Button, label, None);
        if input.clicked {
            offset += if part == LEFT_PART {
                -EDGE_STEP
            } else {
                EDGE_STEP
            };
        }
    }
    (zones, offset.clamp(0.0, max))
}

/// The line under the picked tab's visible part, sliding to it. None for a tab not shown, or
/// narrower than its padding.
fn slide_line<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    rect: Rect,
    cell: Option<Span>,
    offset: f32,
    style: TabStyle,
) -> Option<Rect> {
    let cell = cell.filter(|cell| cell.w >= style.padding)?;
    let left = (rect.x + cell.x - offset + style.padding * 0.5).max(rect.x);
    let right = (rect.x + cell.right() - offset - style.padding * 0.5).min(rect.right());
    if right <= left {
        return None;
    }
    let rate = ui.theme.motion.slide;
    let lx = ui
        .animate(id, LINE_X, Channel::Value, left, rate)
        .clamp(rect.x, rect.right());
    let lw = ui
        .animate(id, LINE_W, Channel::Value, right - left, rate)
        .clamp(0.0, rect.right() - lx);
    Some(Rect::new(
        lx,
        rect.bottom() - style.line_width,
        lw,
        style.line_width,
    ))
}
impl Look<TabBarParts<'_>> {
    /// The rule, each tab from the left, the line under the picked one, the More button and the
    /// edge zones.
    pub fn paint_default<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        self.paint_rule(ui)?;
        let dragged = self.parts.dragged;
        for i in (0..self.parts.tabs.len()).filter(|&i| Some(i) != dragged) {
            self.paint_tab(ui, i)?;
        }
        if let Some(i) = dragged {
            self.paint_tab(ui, i)?;
        }
        self.paint_line(ui)?;
        self.paint_more(ui)?;
        self.paint_edges(ui)
    }

    /// The rule across the bottom of the bar.
    pub fn paint_rule<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        ui.fill(self.parts.rule, self.parts.style.rule)
    }

    /// Tab `i`'s face, focus ring, label and close button. The label fades to the picked colour as the tab is
    /// picked. Nothing for a tab that is not shown.
    pub fn paint_tab<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, i: usize) -> AureaResult<()> {
        let Some(tab) = self.parts.tabs.get(i).filter(|tab| tab.rect.width > 0.0) else {
            return Ok(());
        };
        if self.parts.dragged == Some(i) {
            let face = tab.rect.inset_xy(0.0, 3.0);
            Surface::new(ui.theme.palette.raised)
                .radius(self.parts.style.radius)
                .paint(ui, face)?;
        }
        self.paint_face(ui, tab, None)?;
        self.paint_close(ui, tab)
    }

    fn paint_close<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, tab: &Tab<'_>) -> AureaResult<()> {
        let Some(close) = tab.close else {
            return Ok(());
        };
        let style = &self.parts.style;
        Surface::new(style.tab.at(tab.close_state))
            .radius(style.radius.min(close.width / 2.0))
            .paint(ui, close)?;
        let color = style
            .text
            .mix(style.picked_text, tab.close_state.hover.max(tab.picked));
        IconMark::new(Icon::Close, color).paint(ui, close.inset(close.width * 0.2))
    }

    /// The More button, when tabs are behind it.
    pub fn paint_more<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        match &self.parts.more {
            Some(tab) => self.paint_face(ui, tab, self.parts.more_mark),
            None => Ok(()),
        }
    }

    /// The line under the picked tab, sliding between tabs.
    pub fn paint_line<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        match self.parts.line {
            Some(line) => ui.round(
                line,
                self.parts.style.line_width / 2.0,
                self.parts.style.line,
            ),
            None => Ok(()),
        }
    }

    /// The edge zones of a scrolled row: a chevron on each side the row can scroll to.
    pub fn paint_edges<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        let color = self.parts.style.text;
        for (i, zone) in self.parts.edges.iter().enumerate() {
            let Some(zone) = *zone else { continue };
            ui.fill(zone, ui.theme.palette.surface)?;
            let cx = zone.x + zone.width / 2.0;
            let cy = zone.y + zone.height / 2.0;
            let (tip, back) = if i == 0 {
                (cx - 2.5, cx + 2.5)
            } else {
                (cx + 2.5, cx - 2.5)
            };
            let points = [
                Point::new(back, cy - 4.0),
                Point::new(tip, cy),
                Point::new(back, cy + 4.0),
            ];
            ui.polyline(&points, 1.5, color)?;
        }
        Ok(())
    }

    /// A tab's face and label. With a `mark`, the label is centred left of it and the mark is
    /// drawn.
    fn paint_face<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        tab: &Tab<'_>,
        mark: Option<Rect>,
    ) -> AureaResult<()> {
        let style = &self.parts.style;
        let face = Rect::new(
            tab.rect.x,
            tab.rect.y + 3.0,
            tab.rect.width,
            tab.rect.height - 6.0,
        );
        Surface::new(style.tab.at(tab.state))
            .radius(style.radius)
            .paint(ui, face)?;
        FocusRing::new(ui.theme, style.radius, tab.state.focus).paint(ui, face)?;
        let color = style
            .text
            .mix(style.picked_text, tab.picked)
            .fade(tab.state.enabled);
        let label = match mark.or(tab.close) {
            Some(mark) => Rect::new(tab.rect.x, tab.rect.y, mark.x - tab.rect.x, tab.rect.height),
            None => tab.rect,
        };
        Label::new(tab.label, color)
            .size(style.text_size)
            .centered()
            .paint(ui, label)?;
        match mark {
            Some(mark) => Mark::new(MarkShape::ChevronDown, color).paint(ui, mark),
            None => Ok(()),
        }
    }
}

impl<Id: WidgetId> Widget<Id> for TabBar<'_> {
    fn show(self, ui: &mut Ui<'_, Id>, id: Id, rect: Rect) -> AureaResult<Response> {
        let look = self.look(ui, id, rect);
        look.paint_default(ui)?;
        Ok(look.response)
    }
}

/// The input part id of tab `i`. Tabs past the id range share the last one.
fn tab_part(i: usize) -> u16 {
    u16::try_from(i).unwrap_or(TABS_END).min(TABS_END)
}

#[allow(clippy::cast_precision_loss)]
fn index_f32(i: usize) -> f32 {
    i as f32
}

fn index_tag(i: usize) -> Option<u64> {
    u64::try_from(i).ok()
}

/// A tab's place in the strip, from the strip's left, before any scroll.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    x: f32,
    w: f32,
}

impl Span {
    fn right(self) -> f32 {
        self.x + self.w
    }
}

/// Where each tab goes in a bar: its span in the strip, `None` when it is not shown.
#[derive(Clone, Debug, PartialEq)]
struct Strip {
    cells: Vec<Option<Span>>,
    /// Each tab's span at its natural width, shown or not: where the accessibility tree places a
    /// tab that is not shown, cut to the bar.
    row: Vec<Span>,
    /// The row can scroll: its content is `width` wide.
    scrolls: bool,
    /// Tabs are behind the More button, which takes room at the right.
    more: bool,
    /// Width of the whole row.
    width: f32,
}

/// The strip for tabs `nat` wide, in a bar `width` wide, the pick at `selected`. `more` is the room
/// the More button and its gap take, kept for it when tabs are behind it.
fn strip(
    overflow: TabOverflow,
    nat: &[f32],
    selected: usize,
    width: f32,
    gap: f32,
    min: f32,
    more: f32,
) -> Strip {
    let n = nat.len();
    let total = nat.iter().sum::<f32>() + gap * index_f32(n.saturating_sub(1));
    if total <= width {
        return plain(nat, gap, false);
    }
    match overflow {
        TabOverflow::Scroll => plain(nat, gap, true),
        TabOverflow::Shrink => {
            shrink_strip(nat, width, gap, min).unwrap_or_else(|| plain(nat, gap, true))
        }
        TabOverflow::Menu if more >= width => plain(nat, gap, true),
        TabOverflow::Menu => menu_strip(nat, selected, width, gap, more),
    }
}

/// Every tab at its natural width in a row.
fn plain(nat: &[f32], gap: f32, scrolls: bool) -> Strip {
    let width = nat.iter().sum::<f32>() + gap * index_f32(nat.len().saturating_sub(1));
    let spans = row(nat, gap);
    Strip {
        cells: spans.iter().map(|&span| Some(span)).collect(),
        row: spans,
        scrolls,
        more: false,
        width,
    }
}

/// Tabs narrowed to one cap so they total the bar, or None when even `min` each does not fit.
fn shrink_strip(nat: &[f32], width: f32, gap: f32, min: f32) -> Option<Strip> {
    let n = nat.len();
    let room = width - gap * index_f32(n.saturating_sub(1));
    if min * index_f32(n) > room {
        return None;
    }
    let cap = cap(nat, room, min);
    let widths: Vec<f32> = nat.iter().map(|w| w.min(cap)).collect();
    let spans = row(&widths, gap);
    Some(Strip {
        cells: spans.iter().map(|&span| Some(span)).collect(),
        row: spans,
        scrolls: false,
        more: false,
        width: widths.iter().sum::<f32>() + gap * index_f32(n.saturating_sub(1)),
    })
}

/// The tabs that fit before the More button, with the pick swapped in for the last one shown when
/// it is among those behind.
fn menu_strip(nat: &[f32], selected: usize, width: f32, gap: f32, more: f32) -> Strip {
    let n = nat.len();
    let avail = width - more;
    let mut used = 0.0;
    let mut k = 0;
    for (i, w) in nat.iter().enumerate() {
        let add = if i == 0 { *w } else { gap + w };
        if used + add > avail {
            break;
        }
        used += add;
        k += 1;
    }
    let mut shown: Vec<bool> = (0..n).map(|i| i < k).collect();
    if selected < n && selected >= k {
        if k > 0 {
            shown[k - 1] = false;
        }
        shown[selected] = true;
    }
    let limit = width - more;
    let mut cells = vec![None; n];
    let mut x = 0.0;
    for i in (0..n).filter(|&i| shown[i]) {
        let room = limit - x;
        if room <= 0.0 {
            break;
        }
        let w = nat[i].min(room);
        cells[i] = Some(Span { x, w });
        x += w + gap;
    }
    Strip {
        cells,
        row: row(nat, gap),
        scrolls: false,
        more: true,
        width: nat.iter().sum::<f32>() + gap * index_f32(n.saturating_sub(1)),
    }
}

/// Tabs `widths` wide one after another, `gap` apart, from 0.
fn row(widths: &[f32], gap: f32) -> Vec<Span> {
    let mut x = 0.0;
    widths
        .iter()
        .map(|&w| {
            let span = Span { x, w };
            x += w + gap;
            span
        })
        .collect()
}

/// The width every tab wider than it is cut to, found so the cut tabs total `room`. Never under
/// `min`, which the caller has checked fits.
fn cap(nat: &[f32], room: f32, min: f32) -> f32 {
    let widest = nat.iter().copied().fold(0.0, f32::max);
    let (mut lo, mut hi) = (min, widest);
    for _ in 0..32 {
        let mid = (lo + hi) / 2.0;
        let used: f32 = nat.iter().map(|w| w.min(mid)).sum();
        if used > room {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    lo
}

/// The part of tab `cell` the bar shows, at `offset` into the strip; empty when none is.
/// `span` moved by `offset` and cut to `bar`; out of view, a pixel at the edge it went past, as
/// the tree keeps no empty node.
fn in_bar(bar: Rect, span: Span, offset: f32) -> Rect {
    let edge = (bar.right() - 1.0).max(bar.x);
    let left = (bar.x + span.x - offset).clamp(bar.x, edge);
    let right = (bar.x + span.right() - offset).clamp(left + 1.0, bar.right().max(left + 1.0));
    Rect::new(left, bar.y, right - left, bar.height)
}

fn visible(bar: Rect, cell: Option<Span>, offset: f32) -> Rect {
    let empty = Rect::new(bar.x, bar.y, 0.0, bar.height);
    let Some(span) = cell else { return empty };
    let left = (bar.x + span.x - offset).max(bar.x);
    let right = (bar.x + span.right() - offset).min(bar.right());
    if right <= left {
        empty
    } else {
        Rect::new(left, bar.y, right - left, bar.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{CpuRasterizer, Renderer};
    use crate::ui::UiState;
    use crate::ui::rig::Rig;
    use crate::window::{Modifiers, MouseButton, PointerKind, WindowEvent};

    const LONG: [&str; 6] = ["Alpha", "Bravo", "Charlie", "Delta", "Echo", "Foxtrot"];
    const BAR: Rect = Rect::new(0.0, 0.0, 180.0, 36.0);

    /// What a frame of the bar showed.
    struct Drawn {
        tabs: Vec<Rect>,
        line: Option<Rect>,
        more: Option<Rect>,
        edges: [Option<Rect>; 2],
        menu: bool,
    }

    fn draw(rig: &mut Rig, picked: &mut usize, overflow: TabOverflow) -> Drawn {
        rig.frame(|ui| {
            let look = TabBar::new(&LONG, picked)
                .overflow(overflow)
                .look(ui, 1, BAR);
            Drawn {
                tabs: look.parts.tabs.iter().map(|t| t.rect).collect(),
                line: look.parts.line,
                more: look.parts.more.map(|t| t.rect),
                edges: look.parts.edges,
                menu: ui.is_menu_open(1),
            }
        })
    }

    fn frame(raster: &mut CpuRasterizer, state: &mut UiState<u8>, picked: &mut usize) {
        let theme = Theme::dark();
        let mut ctx = raster.begin_frame().expect("frame");
        {
            let mut ui = state.frame(&mut *ctx, &theme);
            TabBar::new(&["General", "Audio", "Video"], picked)
                .show(&mut ui, 1, Rect::new(0.0, 0.0, 300.0, 36.0))
                .expect("draw");
        }
        drop(ctx);
        raster.end_frame().expect("end");
    }

    #[test]
    fn a_click_picks_a_tab_and_the_arrows_walk_them() {
        let (mut raster, mut state, mut picked) =
            (CpuRasterizer::with_size((300, 36)), UiState::new(), 0);
        frame(&mut raster, &mut state, &mut picked);
        for pressed in [true, false] {
            state.handle(&WindowEvent::MouseButton {
                button: MouseButton::Left,
                pressed,
                modifiers: Modifiers::default(),
                x: 5.0,
                y: 18.0,
                click_count: 1,
                time: Default::default(),
                pointer: PointerKind::Mouse,
            });
            frame(&mut raster, &mut state, &mut picked);
        }
        assert_eq!(picked, 0);
        for key in [
            KeyCode::Right,
            KeyCode::Right,
            KeyCode::Right,
            KeyCode::Left,
        ] {
            state.handle(&WindowEvent::KeyInput {
                key,
                pressed: true,
                modifiers: Modifiers::default(),
            });
            frame(&mut raster, &mut state, &mut picked);
        }
        assert_eq!(picked, 1);
    }

    /// A bar over `names` that closes and reorders them, as an app does. Gives the tabs' rects and
    /// close buttons as drawn.
    fn edit(rig: &mut Rig, names: &mut Vec<&str>, picked: &mut usize) -> Vec<(Rect, Option<Rect>)> {
        let (mut closed, mut moved) = (None, None);
        let labels = names.clone();
        let tabs = rig.frame(|ui| {
            TabBar::new(&labels, picked)
                .close(&mut closed)
                .reorder(&mut moved)
                .look(ui, 1, Rect::new(0.0, 0.0, 500.0, 36.0))
                .parts
                .tabs
                .iter()
                .map(|tab| (tab.rect, tab.close))
                .collect()
        });
        if let Some(moved) = moved {
            moved.apply(names);
        }
        if let Some(i) = closed {
            names.remove(i);
        }
        tabs
    }

    #[test]
    fn a_tab_dragged_past_the_others_lands_there_and_stays_picked() {
        let mut rig: Rig = Rig::new(500, 36).still();
        let (mut names, mut picked) = (vec!["one", "two", "three"], 0);
        let tabs = edit(&mut rig, &mut names, &mut picked);
        let last = tabs[2].0;
        rig.button(tabs[0].0.x + 8.0, 18.0, true);
        edit(&mut rig, &mut names, &mut picked);
        rig.drag_to(last.right(), 18.0);
        edit(&mut rig, &mut names, &mut picked);
        assert_eq!(names, ["one", "two", "three"], "only once let go");
        rig.button(last.right(), 18.0, false);
        edit(&mut rig, &mut names, &mut picked);
        assert_eq!(names, ["two", "three", "one"]);
        assert_eq!(picked, 2);
        edit(&mut rig, &mut names, &mut picked);
        assert_eq!(names, ["two", "three", "one"], "moved once");
    }

    #[test]
    fn escape_puts_a_dragged_tab_back() {
        let mut rig: Rig = Rig::new(500, 36).still();
        let (mut names, mut picked) = (vec!["one", "two", "three"], 2);
        let tabs = edit(&mut rig, &mut names, &mut picked);
        rig.button(tabs[0].0.x + 8.0, 18.0, true);
        edit(&mut rig, &mut names, &mut picked);
        rig.drag_to(400.0, 18.0);
        edit(&mut rig, &mut names, &mut picked);
        rig.key(KeyCode::Escape);
        edit(&mut rig, &mut names, &mut picked);
        rig.button(400.0, 18.0, false);
        edit(&mut rig, &mut names, &mut picked);
        assert_eq!((names, picked), (vec!["one", "two", "three"], 2));
    }

    #[test]
    fn a_close_button_closes_its_tab_and_picks_nothing() {
        let mut rig: Rig = Rig::new(500, 36).still();
        let (mut names, mut picked) = (vec!["one", "two", "three"], 0);
        let tabs = edit(&mut rig, &mut names, &mut picked);
        let close = tabs[1].1.expect("a close button").center();
        rig.click(close.x, close.y);
        edit(&mut rig, &mut names, &mut picked);
        assert_eq!((names, picked), (vec!["one", "three"], 0));
    }

    #[test]
    fn a_move_takes_its_item_and_shifts_the_ones_between() {
        for (from, to) in [(0, 3), (3, 0), (1, 2), (2, 1), (2, 2)] {
            let old = [0, 1, 2, 3];
            let (mut new, moved) = (old, TabMove { from, to });
            moved.apply(&mut new);
            assert_eq!(new[to], old[from]);
            for (i, name) in old.iter().enumerate() {
                assert_eq!(new[moved.follow(i)], *name, "{moved:?}");
            }
        }
    }

    #[test]
    fn look_draws_the_apps_look_and_still_picks() {
        let mut rig: Rig = Rig::new(300, 36);
        let at = Rect::new(0.0, 0.0, 300.0, 36.0);
        let mut picked = 2;
        let draw = |rig: &mut Rig, picked: &mut usize| {
            rig.frame(|ui| {
                let bar = TabBar::new(&["General", "Audio", "Video"], picked).look(ui, 1, at);
                ui.fill(bar.rect, Color::rgb(0, 200, 0)).expect("draw");
            });
        };
        draw(&mut rig, &mut picked);
        assert_eq!(rig.pixel(150, 10), [0, 200, 0, 255], "the app's look");
        rig.at(5.0, 18.0);
        draw(&mut rig, &mut picked);
        rig.button(5.0, 18.0, true);
        draw(&mut rig, &mut picked);
        rig.button(5.0, 18.0, false);
        draw(&mut rig, &mut picked);
        assert_eq!(picked, 0, "the click still picks the first tab");
    }

    #[test]
    fn scroll_keeps_every_tab_and_the_row_as_wide_as_they_are() {
        let s = strip(
            TabOverflow::Scroll,
            &[50.0, 60.0, 70.0],
            0,
            100.0,
            2.0,
            40.0,
            30.0,
        );
        assert!(s.scrolls && !s.more);
        assert!(s.cells.iter().all(Option::is_some));
        assert_eq!(s.width, 50.0 + 60.0 + 70.0 + 4.0);
    }

    #[test]
    fn shrink_narrows_the_widest_tabs_to_fit_and_keeps_the_rest() {
        let s = strip(
            TabOverflow::Shrink,
            &[40.0, 200.0, 200.0],
            0,
            200.0,
            2.0,
            50.0,
            30.0,
        );
        let w: Vec<f32> = s.cells.iter().map(|c| c.expect("shown").w).collect();
        assert_eq!(w[0], 40.0);
        assert!((w[1] - 78.0).abs() < 1e-2 && (w[2] - w[1]).abs() < 1e-3);
        assert!(w.iter().sum::<f32>() + 4.0 <= 200.0 + 1e-3);
        assert!(!s.scrolls && !s.more);
    }

    #[test]
    fn shrink_scrolls_when_even_the_minimums_do_not_fit() {
        let s = strip(TabOverflow::Shrink, &[90.0; 3], 0, 150.0, 2.0, 60.0, 30.0);
        assert!(s.scrolls);
        assert_eq!(s.width, 90.0 * 3.0 + 4.0);
    }

    #[test]
    fn menu_hides_what_does_not_fit_and_swaps_the_pick_in() {
        let nat = [50.0; 6];
        let s = strip(TabOverflow::Menu, &nat, 0, 200.0, 2.0, 40.0, 40.0);
        assert!(s.more && !s.scrolls);
        assert!(s.cells[..3].iter().all(Option::is_some));
        assert!(s.cells[3..].iter().all(Option::is_none));
        let s = strip(TabOverflow::Menu, &nat, 5, 200.0, 2.0, 40.0, 40.0);
        assert!(s.cells[5].is_some(), "the pick is shown");
        assert!(
            s.cells[2].is_none(),
            "and the tab it took the place of is not"
        );
        assert!(s.cells[5].expect("shown").right() <= 160.0);
    }

    #[test]
    fn menu_with_every_tab_fitting_has_no_more() {
        let s = strip(TabOverflow::Menu, &[50.0, 50.0], 1, 200.0, 2.0, 40.0, 40.0);
        assert!(!s.more && s.cells.iter().all(Option::is_some));
    }

    #[test]
    fn arrows_walk_the_pick_and_scroll_it_into_view() {
        let mut rig: Rig = Rig::new(180, 36).still();
        let mut picked = 0;
        draw(&mut rig, &mut picked, TabOverflow::Scroll);
        rig.key(KeyCode::Tab);
        draw(&mut rig, &mut picked, TabOverflow::Scroll);
        for _ in 0..5 {
            rig.key(KeyCode::Right);
            draw(&mut rig, &mut picked, TabOverflow::Scroll);
        }
        assert_eq!(picked, 5);
        let shown = draw(&mut rig, &mut picked, TabOverflow::Scroll).tabs[5];
        assert!(
            shown.x >= BAR.x && shown.right() <= BAR.right() + 1e-3,
            "{shown:?}"
        );
        assert!(shown.width > 0.0);
    }

    #[test]
    fn the_wheel_scrolls_the_row_and_shows_an_edge() {
        let mut rig: Rig = Rig::new(180, 36).still();
        let mut picked = 0;
        let before = draw(&mut rig, &mut picked, TabOverflow::Scroll);
        assert!(before.edges[0].is_none() && before.edges[1].is_some());
        rig.wheel(10.0, 18.0, 0.0, -3.0);
        let after = draw(&mut rig, &mut picked, TabOverflow::Scroll);
        assert!(after.edges[0].is_some(), "the row has moved on");
        assert!(after.tabs[0].width < before.tabs[0].width || after.tabs[0].width == 0.0);
        assert_eq!(picked, 0, "scrolling does not pick");
    }

    #[test]
    fn the_line_stays_in_the_bar_when_its_tab_is_cut() {
        let mut rig: Rig = Rig::new(180, 36).still();
        let mut picked = 5;
        for _ in 0..3 {
            let d = draw(&mut rig, &mut picked, TabOverflow::Menu);
            if let Some(line) = d.line {
                assert!(
                    line.x >= BAR.x && line.right() <= BAR.right() + 1e-3,
                    "{line:?}"
                );
            }
        }
    }

    #[test]
    fn the_more_button_opens_a_menu_of_the_tabs_behind_it() {
        let mut rig: Rig = Rig::new(180, 36).still();
        let mut picked = 0;
        let d = draw(&mut rig, &mut picked, TabOverflow::Menu);
        let more = d.more.expect("more");
        assert_eq!(d.tabs[5].width, 0.0, "a tab behind it is not shown");
        rig.click(more.x + more.width / 2.0, 18.0);
        let d = draw(&mut rig, &mut picked, TabOverflow::Menu);
        assert!(d.menu, "the menu opened");
    }

    #[test]
    fn a_focused_tab_scrolled_out_keeps_the_keyboard() {
        let mut rig: Rig = Rig::new(180, 36).still();
        let mut picked = 0;
        draw(&mut rig, &mut picked, TabOverflow::Scroll);
        rig.key(KeyCode::Tab);
        draw(&mut rig, &mut picked, TabOverflow::Scroll);
        for _ in 0..10 {
            rig.wheel(10.0, 18.0, 0.0, -3.0);
            draw(&mut rig, &mut picked, TabOverflow::Scroll);
        }
        assert_eq!(
            draw(&mut rig, &mut picked, TabOverflow::Scroll).tabs[0].width,
            0.0
        );
        let focused = rig.frame(|ui| {
            TabBar::new(&LONG, &mut picked)
                .look(ui, 1, BAR)
                .response
                .focused
        });
        assert!(focused, "the bar keeps the keyboard");
        rig.key(KeyCode::Right);
        draw(&mut rig, &mut picked, TabOverflow::Scroll);
        assert_eq!(picked, 1, "and the arrows pick on from it");
        let shown = draw(&mut rig, &mut picked, TabOverflow::Scroll).tabs[1];
        assert!(
            shown.width > 0.0 && shown.x >= BAR.x,
            "the key reveals the focused tab: {shown:?}"
        );
    }

    #[test]
    fn an_arrow_that_leaves_the_pick_alone_still_shows_the_focused_tab() {
        let mut rig: Rig = Rig::new(180, 36).still();
        let mut picked = 0;
        draw(&mut rig, &mut picked, TabOverflow::Scroll);
        rig.key(KeyCode::Tab);
        draw(&mut rig, &mut picked, TabOverflow::Scroll);
        rig.key(KeyCode::End);
        draw(&mut rig, &mut picked, TabOverflow::Scroll);
        assert_eq!(picked, 5);
        for _ in 0..10 {
            rig.wheel(10.0, 18.0, 0.0, 3.0);
            draw(&mut rig, &mut picked, TabOverflow::Scroll);
        }
        assert_eq!(
            draw(&mut rig, &mut picked, TabOverflow::Scroll).tabs[5].width,
            0.0,
            "scrolled out"
        );
        rig.key(KeyCode::Right);
        let shown = draw(&mut rig, &mut picked, TabOverflow::Scroll).tabs[5];
        assert_eq!(picked, 5, "already the last");
        assert!(
            shown.width > 0.0 && shown.right() <= BAR.right() + 1e-3,
            "{shown:?}"
        );
    }

    #[test]
    fn a_click_on_a_tab_not_shown_picks_it_and_scrolls_it_in() {
        let mut rig: Rig = Rig::new(180, 36).still();
        let mut picked = 0;
        assert_eq!(
            draw(&mut rig, &mut picked, TabOverflow::Scroll).tabs[5].width,
            0.0
        );
        rig.state.clicked.push(Key::new(1, tab_part(5)));
        draw(&mut rig, &mut picked, TabOverflow::Scroll);
        assert_eq!(picked, 5, "the click picks it");
        let shown = draw(&mut rig, &mut picked, TabOverflow::Scroll).tabs[5];
        assert!(shown.width > 0.0 && shown.right() <= BAR.right() + 1e-3);
    }

    #[test]
    fn a_menu_bar_no_wider_than_its_more_button_scrolls_and_shows_the_pick() {
        let nat = [50.0; 5];
        let s = strip(TabOverflow::Menu, &nat, 4, 40.0, 2.0, 40.0, 58.0);
        assert!(s.scrolls && !s.more);
        assert!(s.cells.iter().all(Option::is_some));
        let s = strip(TabOverflow::Menu, &nat, 4, 200.0, 2.0, 40.0, 58.0);
        assert!(s.more && s.cells[4].is_some());
    }
}
