//! A list that opens over everything: a dropdown's options or a context menu.

use std::fmt;
use std::iter;
use std::mem;
use std::thread;
#[cfg(test)]
use std::time::Duration;

use super::adorn::{Adornment, OwnedBadge, OwnedIcon, OwnedLeading, paint_leading};
use crate::AureaResult;
use crate::clock;
use crate::render::{Color, Point, Rect};
use crate::ui::accessibility::Generation;
use crate::ui::component::card;
use crate::ui::fling::{Fling, Throw};
use crate::ui::frame::{Align, Ui};
use crate::ui::paint::{Badge, Component, IconSource, Label, Mark, MarkShape};
use crate::ui::state::{Channel, Interaction, Key, Sense, WidgetId};
use crate::ui::theme::Theme;
use crate::window::{KeyCode, PointerKind};

/// First widget id of a menu's rows. Level `n` of nested menus uses `ROW_PART + n`.
const ROW_PART: u16 = 0xF000;
/// Covers the canvas behind an open popup, to close it on a press.
const BACKDROP_PART: u16 = 0xEFFF;
/// Covers an open card, so a press in it does not close it.
const CARD_PART: u16 = 0xEFFE;
/// Fade of an open popup, by its owner.
pub(super) const FADE: Channel = Channel::Custom(0xF0F0);

/// Selection colors shared by a popup and its nested menus.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct PopupStyle {
    /// Check mark colour.
    pub check: Color,
    /// Highlight colour of the selected row.
    pub highlight: Color,
}

crate::ui::builders::builders!(PopupStyle {
    check: Color,
    highlight: Color,
});

impl PopupStyle {
    /// Popup colours from the theme.
    pub fn new(theme: &Theme) -> Self {
        Self {
            check: theme.palette.accent,
            highlight: theme.palette.selection,
        }
    }
}

/// One row of a menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
#[must_use = "it does nothing until a menu is opened with it"]
pub struct MenuItem<'a> {
    /// Text of the row.
    pub label: &'a str,
    /// Shown dimmed at the right, like `Ctrl+S`.
    pub shortcut: Option<&'a str>,
    /// Whether it can be picked.
    pub enabled: bool,
    /// A tick in front: the option in use.
    pub checked: bool,
    /// A line between groups instead of a row.
    pub separator: bool,
    /// Child rows opened with the pointer, Right, or Enter.
    pub children: &'a [MenuItem<'a>],
    /// What the app calls this row, handed back by [`Ui::menu_picked_tag`].
    pub tag: Option<u64>,
    /// An icon or colour in front and a badge after the text.
    pub adornment: Adornment<'a>,
}

impl<'a> MenuItem<'a> {
    /// A row showing `label`.
    pub const fn new(label: &'a str) -> Self {
        Self {
            label,
            shortcut: None,
            enabled: true,
            checked: false,
            separator: false,
            children: &[],
            tag: None,
            adornment: Adornment::NONE,
        }
    }

    /// A separator row.
    pub const fn separator() -> Self {
        Self {
            label: "",
            shortcut: None,
            enabled: false,
            checked: false,
            separator: true,
            children: &[],
            tag: None,
            adornment: Adornment::NONE,
        }
    }

    /// A row showing `label` that can't be picked.
    pub const fn header(label: &'a str) -> Self {
        Self {
            enabled: false,
            ..Self::new(label)
        }
    }

    /// Sets the shortcut text.
    pub const fn shortcut(mut self, shortcut: &'a str) -> Self {
        self.shortcut = Some(shortcut);
        self
    }

    /// Sets whether it can be picked.
    pub const fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Sets whether it has a tick.
    pub const fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// Sets an icon in front, in the text colour. Replaces a swatch.
    pub fn icon(mut self, icon: impl Into<IconSource<'a>>) -> Self {
        self.adornment = self.adornment.icon(icon);
        self
    }

    /// Sets a coloured dot in front. Replaces an icon.
    pub const fn swatch(mut self, color: Color) -> Self {
        self.adornment = self.adornment.swatch(color);
        self
    }

    /// Sets a badge after the text, such as a count. Its text is read out with the row.
    pub const fn badge(mut self, badge: Badge<'a>) -> Self {
        self.adornment = self.adornment.badge(badge);
        self
    }

    /// Names the row for [`Ui::menu_picked_tag`], such as an action's number, so the app needs no
    /// table from row index to action.
    pub const fn tag(mut self, tag: u64) -> Self {
        self.tag = Some(tag);
        self
    }

    /// Adds a submenu.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{MenuItem, Ui};
    /// # fn menu(ui: &mut Ui<'_, u8>) {
    /// let export = [MenuItem::new("PNG"), MenuItem::new("SVG")];
    /// ui.open_menu(1, aurea::Point::new(20.0, 20.0), [
    ///     MenuItem::new("Export").submenu(&export),
    /// ]);
    /// if let Some(path) = ui.menu_picked_path(1) {
    ///     // [0, 1] selects Export > SVG.
    /// }
    /// # }
    /// ```
    pub const fn submenu(mut self, children: &'a [MenuItem<'a>]) -> Self {
        self.children = children;
        self
    }
}

impl<'a> From<&'a str> for MenuItem<'a> {
    fn from(label: &'a str) -> Self {
        Self::new(label)
    }
}

/// A menu row that owns its text and children, for a menu built from data at any depth. Open it
/// with [`Ui::open_owned_menu`].
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
#[must_use = "it does nothing until a menu is opened with it"]
pub struct OwnedMenuItem {
    /// The row's text.
    pub label: String,
    /// Shortcut text at the right.
    pub shortcut: Option<String>,
    /// Whether it can be picked.
    pub enabled: bool,
    /// Whether it has a tick.
    pub checked: bool,
    /// A separator line.
    pub separator: bool,
    /// Handed back by [`Ui::menu_picked_tag`].
    pub tag: Option<u64>,
    /// The submenu.
    pub children: Vec<OwnedMenuItem>,
    /// An icon or colour in front.
    pub leading: OwnedLeading,
    /// A badge after the text.
    pub badge: Option<OwnedBadge>,
}

impl OwnedMenuItem {
    /// A row showing `label`.
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            enabled: true,
            ..Self::default()
        }
    }

    /// A separator row.
    pub fn separator() -> Self {
        Self {
            separator: true,
            ..Self::default()
        }
    }

    /// Sets the shortcut text.
    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    /// Sets whether it can be picked.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Sets whether it has a tick.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// Sets the tag.
    pub fn tag(mut self, tag: u64) -> Self {
        self.tag = Some(tag);
        self
    }

    /// Sets the submenu.
    pub fn submenu(mut self, children: Vec<Self>) -> Self {
        self.children = children;
        self
    }

    /// Sets an icon in front, in the text colour. Replaces a swatch.
    pub fn icon(mut self, icon: impl Into<OwnedIcon>) -> Self {
        self.leading = OwnedLeading::Icon(icon.into());
        self
    }

    /// Sets a coloured dot in front. Replaces an icon.
    pub fn swatch(mut self, color: Color) -> Self {
        self.leading = OwnedLeading::Swatch(color);
        self
    }

    /// Sets a badge after the text.
    pub fn badge(mut self, badge: impl Into<OwnedBadge>) -> Self {
        self.badge = Some(badge.into());
        self
    }

    fn item(&self) -> MenuItem<'_> {
        MenuItem {
            label: &self.label,
            shortcut: self.shortcut.as_deref(),
            enabled: self.enabled,
            checked: self.checked,
            separator: self.separator,
            children: &[],
            tag: self.tag,
            adornment: Adornment {
                leading: self.leading.view(),
                badge: self.badge.as_ref().map(OwnedBadge::view),
            },
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Row {
    pub(crate) label: String,
    pub(crate) shortcut: String,
    pub(crate) enabled: bool,
    pub(crate) checked: bool,
    separator: bool,
    children: Vec<Row>,
    has_children: bool,
    tag: Option<u64>,
    leading: OwnedLeading,
    pub(crate) badge: Option<OwnedBadge>,
    rect: Rect,
}

impl Row {
    fn assign(&mut self, item: MenuItem<'_>) {
        self.label.clear();
        self.label.push_str(item.label);
        self.shortcut.clear();
        self.shortcut.push_str(item.shortcut.unwrap_or(""));
        self.enabled = item.enabled && !item.separator;
        self.checked = item.checked;
        self.separator = item.separator;
        self.has_children = !item.children.is_empty();
        self.tag = item.tag;
        self.leading = OwnedLeading::of(item.adornment.leading);
        self.badge = item.adornment.badge.map(OwnedBadge::from);
        self.children
            .resize_with(item.children.len(), Self::default);
        for (row, item) in self.children.iter_mut().zip(item.children) {
            row.assign(*item);
        }
    }

    fn assign_owned(&mut self, item: &OwnedMenuItem) {
        self.assign(item.item());
        self.has_children = !item.children.is_empty();
        self.children
            .resize_with(item.children.len(), Self::default);
        for (row, item) in self.children.iter_mut().zip(&item.children) {
            row.assign_owned(item);
        }
    }
}

/// A finger scrolling the rows of menu `level`.
#[derive(Clone, Copy, Debug)]
struct Drag {
    level: usize,
    start: f32,
    last: f32,
    dragging: bool,
    throw: Throw,
}

/// The rows of menu `level` still moving after the finger lifted.
#[derive(Clone, Copy, Debug)]
struct Thrown {
    level: usize,
    fling: Fling,
}

#[derive(Debug)]
pub(crate) struct Parent {
    rows: Vec<Row>,
    len: usize,
    highlight: Option<usize>,
    scroll: f32,
    anchor: Rect,
    min_width: f32,
    pub(crate) selected: usize,
    nested: bool,
    reveal: bool,
}

/// A held card with a list or menu open over it, kept for when that closes.
#[derive(Debug)]
struct Under<Id> {
    owner: Key<Id>,
    anchor: Rect,
    min_width: f32,
    return_focus: Option<Key<Id>>,
    focus_order: Vec<Key<Id>>,
    close_asked: bool,
    drawn: bool,
}

#[derive(Debug)]
pub(crate) struct Popup<Id> {
    pub(crate) style: Option<PopupStyle>,
    pub(crate) options: MenuOptions,
    pub(crate) owner: Option<Key<Id>>,
    anchor: Rect,
    min_width: f32,
    pub(crate) rows: Vec<Row>,
    pub(crate) len: usize,
    pub(crate) highlight: Option<usize>,
    scroll: f32,
    drag: Option<Drag>,
    fling: Option<Thrown>,
    return_focus: Option<Key<Id>>,
    picked: Option<(Key<Id>, Vec<usize>, Option<u64>)>,
    pub(crate) parents: Vec<Parent>,
    nested: bool,
    pub(crate) reveal: bool,
    pub(crate) card: bool,
    card_drawn: bool,
    /// Only the app closes the card. Escape and a press outside set `close_asked`.
    pub(crate) held: bool,
    pub(crate) close_asked: bool,
    under: Option<Under<Id>>,
    pub(crate) focus_order: Vec<Key<Id>>,
    pub(crate) generation: Generation,
}

/// How menus and dropdown lists behave, for the whole UI; set with [`Ui::set_menu_options`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuOptions {
    pub(super) tallest: f32,
    drag_slop: f32,
    fling_decay: f32,
}

impl Default for MenuOptions {
    fn default() -> Self {
        Self {
            tallest: 360.0,
            drag_slop: 8.0,
            fling_decay: 4.0,
        }
    }
}

impl MenuOptions {
    /// The default options.
    pub fn new() -> Self {
        Self::default()
    }

    /// How tall a list goes before it scrolls; 360 by default.
    #[must_use]
    pub fn tallest(mut self, tallest: f32) -> Self {
        self.tallest = tallest.max(0.0);
        self
    }

    /// How far a finger moves before it scrolls the list rather than picks; 8 by default.
    #[must_use]
    pub fn drag_slop(mut self, distance: f32) -> Self {
        self.drag_slop = distance.max(0.0);
        self
    }

    /// How fast a flung list slows, per second; 4 by default. Higher stops sooner.
    #[must_use]
    pub fn fling_decay(mut self, decay: f32) -> Self {
        self.fling_decay = decay.max(0.0);
        self
    }
}

impl<Id> Default for Popup<Id> {
    fn default() -> Self {
        Self {
            style: None,
            options: MenuOptions::default(),
            owner: None,
            anchor: Rect::default(),
            min_width: 0.0,
            rows: Vec::new(),
            len: 0,
            highlight: None,
            scroll: 0.0,
            drag: None,
            fling: None,
            return_focus: None,
            picked: None,
            parents: Vec::new(),
            nested: false,
            reveal: false,
            card: false,
            card_drawn: false,
            held: false,
            close_asked: false,
            under: None,
            focus_order: Vec::new(),
            generation: Default::default(),
        }
    }
}

impl<Id: WidgetId> Popup<Id> {
    pub(crate) fn open<'a>(
        &mut self,
        owner: Key<Id>,
        anchor: Rect,
        min_width: f32,
        items: impl IntoIterator<Item = MenuItem<'a>>,
        return_focus: Option<Key<Id>>,
    ) {
        self.generation.advance();
        while !self.parents.is_empty() {
            self.back();
        }
        if let Some(card_owner) = self.owner.filter(|_| self.is_card() && self.held) {
            self.under = Some(Under {
                owner: card_owner,
                anchor: self.anchor,
                min_width: self.min_width,
                return_focus: self.return_focus.take(),
                focus_order: mem::take(&mut self.focus_order),
                close_asked: self.close_asked,
                drawn: self.card_drawn,
            });
        }
        self.nested = false;
        self.style = None;
        self.reveal = false;
        self.drag = None;
        self.fling = None;
        self.owner = Some(owner);
        self.card = false;
        self.card_drawn = false;
        self.held = false;
        self.close_asked = false;
        self.focus_order.clear();
        self.anchor = anchor;
        self.min_width = min_width;
        self.scroll = 0.0;
        self.return_focus = return_focus;
        self.len = 0;
        for item in items {
            if self.rows.len() == self.len {
                self.rows.push(Row::default());
            }
            let row = &mut self.rows[self.len];
            row.assign(item);
            self.len += 1;
        }
        self.highlight = self.rows[..self.len]
            .iter()
            .position(|r| r.checked && r.enabled);
    }

    pub(crate) fn is_open_for(&self, owner: Key<Id>) -> bool {
        self.owner == Some(owner)
    }

    pub(crate) fn is_open(&self) -> bool {
        self.owner.is_some()
    }

    /// Whether the open popup is a card that holds widget `id`.
    pub(crate) fn card_holds(&self, id: Id) -> bool {
        self.is_card() && self.focus_order.iter().any(|key| key.id == id)
    }

    /// Where the card sits: its own place while a list or menu is over it.
    pub(crate) fn card_anchor(&self) -> Rect {
        self.under
            .as_ref()
            .map_or(self.anchor, |under| under.anchor)
    }

    /// Whether a list or menu is open, not just a card.
    pub(crate) fn is_list_open(&self) -> bool {
        self.is_open() && !self.card
    }

    pub(crate) fn is_card(&self) -> bool {
        self.is_open() && self.card
    }

    pub(crate) fn owns_menu_part(&self, key: Key<Id>) -> bool {
        !self.card
            && self
                .owner
                .is_some_and(|owner| owner.id == key.id && key.part >= ROW_PART)
    }

    pub(crate) fn owns_focus(&self, focus: Option<Key<Id>>) -> bool {
        focus.is_some_and(|key| self.focus_order.contains(&key))
    }

    pub(crate) fn next_focus(&self, focus: Option<Key<Id>>, back: bool) -> Option<Key<Id>> {
        let n = self.focus_order.len();
        if n == 0 {
            return None;
        }
        let at = focus.and_then(|key| self.focus_order.iter().position(|k| *k == key));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => n - 1,
            (Some(at), false) => (at + 1) % n,
            (Some(at), true) => (at + n - 1) % n,
        };
        self.focus_order.get(next).copied()
    }

    pub(crate) fn begin_frame(&mut self) {
        self.card_drawn = false;
        if let Some(under) = &mut self.under {
            under.drawn = false;
        }
    }

    /// Opens card `owner`, replacing any popup, a held card and the one under a list too.
    pub(crate) fn open_card(&mut self, owner: Key<Id>, rect: Rect, return_focus: Option<Key<Id>>) {
        self.held = false;
        self.under = None;
        self.open(owner, rect, rect.width, iter::empty(), return_focus);
        self.card = true;
    }

    /// A held card no press or window change closes by itself.
    pub(crate) fn is_held_card(&self) -> bool {
        self.is_card() && self.held
    }

    /// Whether `key` is the backdrop of the open card.
    pub(crate) fn is_backdrop(&self, key: Option<Key<Id>>) -> bool {
        self.owner
            .zip(key)
            .is_some_and(|(owner, key)| owner.id == key.id && key.part == BACKDROP_PART)
    }

    /// Whether card `owner` is open, or held under a list or menu.
    pub(crate) fn has_card(&self, owner: Key<Id>) -> bool {
        (self.is_open_for(owner) && self.card)
            || self.under.as_ref().is_some_and(|u| u.owner == owner)
    }

    /// Closes the top popup; a held card under it comes back. Returns the focus to restore.
    pub(crate) fn close(&mut self) -> Option<Key<Id>> {
        while !self.parents.is_empty() {
            self.back();
        }
        let focus = self.return_focus.take();
        let Some(under) = self.under.take() else {
            self.owner = None;
            return focus;
        };
        self.generation.advance();
        self.owner = Some(under.owner);
        self.card = true;
        self.held = true;
        self.card_drawn = under.drawn;
        self.close_asked = under.close_asked;
        self.focus_order = under.focus_order;
        self.return_focus = under.return_focus;
        self.anchor = under.anchor;
        self.min_width = under.min_width;
        self.len = 0;
        self.highlight = None;
        self.scroll = 0.0;
        self.style = None;
        self.reveal = false;
        self.nested = false;
        self.drag = None;
        self.fling = None;
        focus
    }

    /// Closes the popup and the held card under it. Returns the focus to restore.
    pub(crate) fn close_all(&mut self) -> Option<Key<Id>> {
        let covered = self.under.is_some();
        let focus = self.close();
        if covered { self.close() } else { focus }
    }

    /// Whether the card under a list or menu was drawn this frame.
    pub(crate) fn card_under_drawn(&self) -> bool {
        self.under.as_ref().is_none_or(|under| under.drawn)
    }

    /// The card's state while a list or menu is over it.
    pub(crate) fn under_card(&mut self, owner: Key<Id>) -> Option<(&mut bool, &mut Vec<Key<Id>>)> {
        let under = self.under.as_mut().filter(|under| under.owner == owner)?;
        Some((&mut under.drawn, &mut under.focus_order))
    }

    /// Whether Escape or a press outside asked card `owner` to close, once.
    pub(crate) fn take_close_asked(&mut self, owner: Key<Id>) -> bool {
        if self.is_open_for(owner) {
            return mem::take(&mut self.close_asked);
        }
        self.under
            .as_mut()
            .is_some_and(|under| under.owner == owner && mem::take(&mut under.close_asked))
    }

    pub(crate) fn take_pick(&mut self, owner: Key<Id>) -> Option<usize> {
        if self
            .picked
            .as_ref()
            .is_some_and(|(key, path, _)| *key == owner && path.len() == 1)
        {
            return self.picked.take().map(|(_, path, _)| path[0]);
        }
        None
    }

    pub(crate) fn take_path(&mut self, owner: Key<Id>) -> Option<Vec<usize>> {
        if self.picked.as_ref().is_some_and(|(key, ..)| *key == owner) {
            return self.picked.take().map(|(_, path, _)| path);
        }
        None
    }

    fn take_tag(&mut self, owner: Key<Id>) -> Option<u64> {
        if self.picked.as_ref().is_some_and(|(key, ..)| *key == owner) {
            return self.picked.take().and_then(|(.., tag)| tag);
        }
        None
    }

    fn swap_parent(&mut self, depth: usize) {
        let parent = &mut self.parents[depth];
        mem::swap(&mut self.rows, &mut parent.rows);
        mem::swap(&mut self.len, &mut parent.len);
        mem::swap(&mut self.highlight, &mut parent.highlight);
        mem::swap(&mut self.scroll, &mut parent.scroll);
        mem::swap(&mut self.anchor, &mut parent.anchor);
        mem::swap(&mut self.min_width, &mut parent.min_width);
        mem::swap(&mut self.nested, &mut parent.nested);
        mem::swap(&mut self.reveal, &mut parent.reveal);
    }

    pub(crate) fn back(&mut self) {
        let Some(mut parent) = self.parents.pop() else {
            return;
        };
        parent.rows[parent.selected].children = mem::take(&mut self.rows);
        self.rows = parent.rows;
        self.len = parent.len;
        self.highlight = parent.highlight;
        self.scroll = parent.scroll;
        self.anchor = parent.anchor;
        self.min_width = parent.min_width;
        self.nested = parent.nested;
        self.reveal = parent.reveal;
    }

    pub(crate) fn descend(&mut self, row: usize) -> bool {
        if row >= self.len || !self.rows[row].enabled || !self.rows[row].has_children {
            return false;
        }
        let children = mem::take(&mut self.rows[row].children);
        let anchor = self.rows[row].rect;
        self.fling = None;
        let parent = Parent {
            rows: mem::replace(&mut self.rows, children),
            len: self.len,
            highlight: Some(row),
            scroll: self.scroll,
            anchor: self.anchor,
            min_width: self.min_width,
            selected: row,
            nested: self.nested,
            reveal: self.reveal,
        };
        self.parents.push(parent);
        self.len = self.rows.len();
        self.highlight = self.step(None, true);
        self.scroll = 0.0;
        self.anchor = anchor;
        self.min_width = 0.0;
        self.nested = true;
        self.reveal = true;
        true
    }

    pub(crate) fn pick(&mut self, row: usize) -> Option<Key<Id>> {
        let owner = self.owner?;
        if !self.rows.get(row).is_some_and(|r| r.enabled) || row >= self.len {
            return None;
        }
        if self.descend(row) {
            return None;
        }
        let mut path: Vec<_> = self.parents.iter().map(|parent| parent.selected).collect();
        path.push(row);
        self.picked = Some((owner, path, self.rows[row].tag));
        self.close()
    }

    fn step(&self, from: Option<usize>, forward: bool) -> Option<usize> {
        let rows = &self.rows[..self.len];
        let n = rows.len();
        if n == 0 {
            return None;
        }
        let mut at = from.unwrap_or(if forward { n - 1 } else { 0 });
        for _ in 0..n {
            at = if forward {
                (at + 1) % n
            } else {
                (at + n - 1) % n
            };
            if rows[at].enabled {
                return Some(at);
            }
        }
        None
    }

    pub(crate) fn key(&mut self, key: KeyCode) -> (bool, Option<Option<Key<Id>>>) {
        self.reveal = true;
        match key {
            KeyCode::Down => self.highlight = self.step(self.highlight, true),
            KeyCode::Up => self.highlight = self.step(self.highlight, false),
            KeyCode::Home => self.highlight = self.step(None, true),
            KeyCode::End => self.highlight = self.step(None, false),
            KeyCode::Enter | KeyCode::Space => {
                if self.highlight.is_some_and(|row| self.descend(row)) {
                    return (true, None);
                }
                if self.highlight.is_none() {
                    return (true, None);
                }
                let focus = self.highlight.and_then(|row| self.pick(row));
                return (true, Some(focus.or(self.return_focus)));
            }
            KeyCode::Right => {
                if let Some(row) = self.highlight {
                    self.descend(row);
                }
            }
            KeyCode::Left | KeyCode::Escape if !self.parents.is_empty() => self.back(),
            KeyCode::Escape => return (true, Some(self.close())),
            KeyCode::Tab => return (false, Some(self.close())),
            _ => return (false, None),
        }
        (true, None)
    }
}

pub(super) struct Metrics {
    pub(super) row: f32,
    gap: f32,
    pub(super) pad: f32,
}

impl Metrics {
    pub(super) fn of(height: f32) -> Self {
        Self {
            row: (height * 0.92).round(),
            gap: 9.0,
            pad: 4.0,
        }
    }

    fn height(&self, separator: bool) -> f32 {
        if separator { self.gap } else { self.row }
    }

    /// The tick column, also the leading mark's column.
    fn column(&self) -> f32 {
        self.row * 0.75
    }
}

/// Whether a row in `rows` has a mark in front; if so every row keeps the column, so labels
/// line up.
fn has_leading(rows: &[Row]) -> bool {
    rows.iter()
        .any(|row| !matches!(row.leading, OwnedLeading::None))
}

pub(crate) fn draw<Id: WidgetId>(ui: &mut Ui<'_, Id>) -> AureaResult<()> {
    let Some(owner) = ui.state.popup.owner else {
        return Ok(());
    };
    if ui.state.popup.card {
        if !ui.state.popup.card_drawn {
            ui.close_popup();
        }
        return Ok(());
    }
    if !ui.state.popup.card_under_drawn() {
        ui.close_popup();
        return Ok(());
    }
    #[allow(clippy::cast_precision_loss)]
    let canvas = Rect::new(0.0, 0.0, ui.ctx.width() as f32, ui.ctx.height() as f32);
    ui.interact(owner.id, BACKDROP_PART, canvas, Sense::Hover, true);
    if ui.press(owner.id, BACKDROP_PART).is_some() {
        let focus = ui.state.popup.close();
        ui.state.give_focus(focus);
        ui.mark_changed();
        return Ok(());
    }
    let m = Metrics::of(ui.theme.control_height);
    let rate = ui.theme.motion.focus * 1.5;
    let shown = ui.state.tweens.from_to((owner, FADE), 0.0, 1.0, rate);
    let depth = ui.state.popup.parents.len();
    let mut action = None;
    for level in 0..=depth {
        if level > 0 {
            let parent = &ui.state.popup.parents[level - 1];
            let anchor = parent.rows[parent.selected].rect;
            if level < depth {
                ui.state.popup.parents[level].anchor = anchor;
            } else {
                ui.state.popup.anchor = anchor;
            }
        }
        if level < depth {
            ui.state.popup.swap_parent(level);
        }
        let rect = place(ui, canvas, &m);
        let drawn = (|| {
            card(ui.theme).fade(shown).paint(ui, rect)?;
            let input = u16::try_from(level)
                .ok()
                .and_then(|part| ROW_PART.checked_add(part))
                .map(|part| ui.interact(owner.id, part, rect, Sense::Click, true))
                .unwrap_or_default();
            let room = scroll(ui, rect, &m);
            let input = finger_drag(ui, level, room, input);
            fling(ui, level, room);
            ui.clipped(rect.inset(1.0), |ui| {
                let action = rows(ui, rect, &m, shown, input, level)?;
                cut_off_hint(ui, rect, room, shown)?;
                Ok(action)
            })
        })();
        let popup = &ui.state.popup;
        let under = ui.pointer().and_then(|at| {
            let mut rows = popup.rows[..popup.len].iter().map(|row| row.rect);
            rows.find(|row| row.contains(at))
        });
        if let Some(part) = u16::try_from(level)
            .ok()
            .and_then(|part| ROW_PART.checked_add(part))
        {
            ui.state.track_rows(Key::new(owner.id, part), under);
        }
        if level < depth {
            ui.state.popup.swap_parent(level);
        }
        if let Some((row, clicked)) = drawn? {
            action = Some((level, row, clicked));
        }
    }
    apply_action(ui, action, depth);
    Ok(())
}

fn apply_action<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    action: Option<(usize, usize, bool)>,
    depth: usize,
) {
    if let Some((level, row, clicked)) = action {
        let already_open = level < depth && ui.state.popup.parents[level].selected == row;
        if !already_open {
            while ui.state.popup.parents.len() > level {
                ui.state.popup.back();
            }
            ui.state.popup.highlight = Some(row);
            if clicked {
                let focus = ui.state.popup.pick(row);
                if !ui.state.popup.is_list_open() {
                    ui.state.give_focus(focus);
                }
            } else {
                ui.state.popup.descend(row);
            }
            ui.mark_changed();
        }
    }
}

fn place<Id: WidgetId>(ui: &mut Ui<'_, Id>, canvas: Rect, m: &Metrics) -> Rect {
    let p = &ui.state.popup;
    let mut height = m.pad * 2.0;
    for row in &p.rows[..p.len] {
        height += m.height(row.separator);
    }
    let leads = has_leading(&p.rows[..p.len]);
    let (anchor, min_width) = (p.anchor, p.min_width);
    let pad = ui.theme.padding;
    let mut widest: f32 = 0.0;
    for i in 0..ui.state.popup.len {
        if !ui.state.popup.rows[i].separator {
            widest = widest.max(row_width(ui, i, m));
        }
    }
    let lead = if leads { m.column() } else { 0.0 };
    let width = (widest + m.column() + lead + pad * 2.0)
        .max(min_width)
        .min((canvas.width - 8.0).max(0.0));
    let tallest = ui.state.popup.options.tallest;
    let height = height.min(tallest).min((canvas.height - 8.0).max(0.0));
    let margin = 4.0f32.min(canvas.width / 2.0).min(canvas.height / 2.0);
    if ui.state.popup.nested {
        let x = if anchor.right() + width <= canvas.right() - margin {
            anchor.right()
        } else {
            anchor.x - width
        };
        return Rect::new(
            x.clamp(margin, (canvas.right() - width - margin).max(margin)),
            anchor
                .y
                .clamp(margin, (canvas.bottom() - height - margin).max(margin)),
            width,
            height,
        );
    }
    place_beside(anchor, width, height, canvas)
}

/// A `width` by `height` box under `anchor`, or over it when the canvas has no room below.
pub(super) fn place_beside(anchor: Rect, width: f32, height: f32, canvas: Rect) -> Rect {
    let margin = 4.0f32.min(canvas.width / 2.0).min(canvas.height / 2.0);
    let x = anchor
        .x
        .clamp(margin, (canvas.right() - width - margin).max(margin));
    let below = anchor.bottom() + 4.0;
    let y = if below + height <= canvas.bottom() - 4.0 {
        below
    } else {
        (anchor.y - 4.0 - height).max(margin)
    };
    Rect::new(x, y, width, height)
}

/// The width row `i` needs for its label, shortcut, badge and submenu arrow.
fn row_width<Id: WidgetId>(ui: &mut Ui<'_, Id>, i: usize, m: &Metrics) -> f32 {
    let fonts = ui.fonts();
    let pad = ui.theme.padding;
    let label = mem::take(&mut ui.state.popup.rows[i].label);
    let shortcut = mem::take(&mut ui.state.popup.rows[i].shortcut);
    let badge = ui.state.popup.rows[i].badge.take();
    let mut width = ui.text_width(&label, &fonts.text);
    if !shortcut.is_empty() {
        width += ui.text_width(&shortcut, &fonts.small) + pad * 2.0;
    }
    if let Some(badge) = &badge {
        width += badge.view().width(ui) + pad;
    }
    let row = &mut ui.state.popup.rows[i];
    if row.has_children {
        width += m.row;
    }
    (row.label, row.shortcut, row.badge) = (label, shortcut, badge);
    width
}

/// Takes the wheel and keeps a highlighted row in view; says how far the rows can scroll.
fn scroll<Id: WidgetId>(ui: &mut Ui<'_, Id>, rect: Rect, m: &Metrics) -> f32 {
    let p = &ui.state.popup;
    let mut total = m.pad * 2.0;
    for row in &p.rows[..p.len] {
        total += m.height(row.separator);
    }
    let room = (total - rect.height).max(0.0);
    let over = ui.pointer().is_some_and(|at| rect.contains(at));
    // a wheel click moves a row, a trackpad its pixels; up is positive
    let wheel = if over {
        let up = ui.scroll_delta_stepped(Point::new(m.row, m.row)).y;
        let _ = ui.take_scroll_delta();
        up
    } else {
        0.0
    };
    let p = &mut ui.state.popup;
    p.scroll = (p.scroll - wheel).clamp(0.0, room);
    if wheel != 0.0 {
        p.fling = None;
    }
    if p.reveal
        && let Some(index) = p.highlight
    {
        let top = m.pad
            + p.rows[..index]
                .iter()
                .map(|row| m.height(row.separator))
                .sum::<f32>();
        let bottom = top + m.height(p.rows[index].separator);
        if top < p.scroll + m.pad {
            p.scroll = (top - m.pad).max(0.0);
        }
        if bottom > p.scroll + rect.height - m.pad {
            p.scroll = (bottom - rect.height + m.pad).clamp(0.0, room);
        }
    }
    p.reveal = false;
    room
}

/// A finger scrolls the rows and picks nothing. A mouse does too when `touch_scrolling` is set.
/// A pen picks as ever.
fn finger_drag<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    level: usize,
    room: f32,
    mut input: Interaction,
) -> Interaction {
    let fingers = match ui.pointer_kind() {
        PointerKind::Touch => true,
        PointerKind::Pen => false,
        _ => ui.state.touch_scrolling,
    };
    if !fingers || room <= 0.0 {
        return input;
    }
    let now = clock::now();
    let mine = ui.state.popup.drag.filter(|drag| drag.level == level);
    let pointer = ui.pointer().filter(|_| input.held);
    if let Some(at) = pointer {
        let mut drag = mine.unwrap_or(Drag {
            level,
            start: at.y,
            last: at.y,
            dragging: false,
            throw: Throw::new(now),
        });
        ui.state.popup.fling = None;
        let slop = ui.state.popup.options.drag_slop;
        drag.dragging = drag.dragging || (at.y - drag.start).abs() > slop;
        if drag.dragging {
            input.hovered = false;
            let moved = at.y - drag.last;
            // the rows' offset goes against the finger
            drag.throw.moved(-moved, now);
            drag.last = at.y;
            let p = &mut ui.state.popup;
            p.scroll = (p.scroll - moved).clamp(0.0, room);
            ui.mark_changed();
        }
        ui.state.popup.drag = Some(drag);
    } else if let Some(drag) = mine {
        ui.state.popup.drag = None;
        if drag.dragging {
            input.hovered = false;
            input.clicked = false;
            let thrown = drag.throw.release(now, ui.is_motion_reduced());
            let decay = ui.state.popup.options.fling_decay;
            ui.state.popup.fling = thrown.map(|fling| Thrown {
                level,
                fling: fling.decay(decay),
            });
            ui.mark_changed();
        }
    }
    input
}

/// Moves the rows on after a finger let them go. The speed decays with time until it stops or
/// the rows hit an end.
fn fling<Id: WidgetId>(ui: &mut Ui<'_, Id>, level: usize, room: f32) {
    let p = &mut ui.state.popup;
    let Some(mut thrown) = p.fling.filter(|thrown| thrown.level == level) else {
        return;
    };
    let (travel, moving) = thrown.fling.step(clock::now());
    p.scroll = (p.scroll + travel).clamp(0.0, room);
    let going = moving && p.scroll > 0.0 && p.scroll < room;
    p.fling = going.then_some(thrown);
    ui.mark_changed();
    if going {
        ui.keep_animating();
    }
}

/// A thin thumb at the edge when rows are cut off, so a finger knows there are more.
fn cut_off_hint<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    rect: Rect,
    room: f32,
    shown: f32,
) -> AureaResult<()> {
    if room <= 0.0 {
        return Ok(());
    }
    let total = room + rect.height;
    let length = (rect.height * rect.height / total)
        .max(16.0)
        .min(rect.height);
    let y = rect.y + (rect.height - length) * (ui.state.popup.scroll / room);
    let thumb = Rect::new(rect.right() - 4.0, y, 2.0, length);
    let color = ui.theme.palette.border.fade(shown);
    ui.fill(thumb, color)
}

fn rows<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    rect: Rect,
    m: &Metrics,
    shown: f32,
    input: Interaction,
    level: usize,
) -> AureaResult<Option<(usize, bool)>> {
    let p = ui.theme.palette;
    let pad = ui.theme.padding;
    let leads = has_leading(&ui.state.popup.rows[..ui.state.popup.len]);
    let mut y = rect.y + m.pad - ui.state.popup.scroll;
    let mut action = None;
    for i in 0..ui.state.popup.len {
        let row = &ui.state.popup.rows[i];
        let separator = row.separator;
        let h = m.height(separator);
        let cell = Rect::new(rect.x + m.pad, y, (rect.width - m.pad * 2.0).max(0.0), h);
        y += h;
        ui.state.popup.rows[i].rect = cell;
        if separator {
            let line = Rect::new(
                cell.x + pad / 2.0,
                cell.center().y,
                (cell.width - pad).max(0.0),
                1.0,
            );
            ui.fill(line, p.border.fade(shown))?;
            continue;
        }
        if cell.bottom() < rect.y || cell.y > rect.bottom() {
            continue;
        }
        if row_action(ui, rect, cell, i, input) {
            action = Some((i, input.clicked));
        }
        ui.accessible_menu_row(cell, i, level);
        paint_row(ui, cell, m, shown, i, leads)?;
    }
    Ok(action)
}

fn paint_row<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    cell: Rect,
    m: &Metrics,
    shown: f32,
    i: usize,
    leads: bool,
) -> AureaResult<()> {
    let p = ui.theme.palette;
    let style = ui
        .state
        .popup
        .style
        .unwrap_or_else(|| PopupStyle::new(ui.theme));
    let pad = ui.theme.padding;
    let row = &ui.state.popup.rows[i];
    let (enabled, checked, children) = (row.enabled, row.checked, row.has_children);
    let h = cell.height;
    let lit = ui.state.popup.highlight == Some(i) && enabled;
    if lit {
        ui.round(cell, ui.theme.radius.min(5.0), style.highlight.fade(shown))?;
    }
    let ink = if enabled { p.text } else { p.faint };
    let check = Rect::new(cell.x, cell.y, m.column(), h);
    if checked {
        Mark::new(MarkShape::Check, style.check.fade(shown)).paint(ui, check.inset(4.0))?;
    }
    let slot = Rect::new(
        check.right(),
        cell.y,
        if leads { m.column() } else { 0.0 },
        h,
    );
    let leading = mem::take(&mut ui.state.popup.rows[i].leading);
    let drawn = paint_leading(ui, slot, leading.view(), ink, shown);
    ui.state.popup.rows[i].leading = leading;
    drawn?;
    let end = cell.right() - pad / 2.0 - if children { m.column() } else { 0.0 };
    let badge_w = badge_width(ui, i);
    let badge_at = Rect::new(end - badge_w, cell.y, badge_w, h);
    let text_end = if badge_w > 0.0 {
        badge_at.x - pad / 2.0
    } else {
        end
    };
    let text = Rect::new(slot.right(), cell.y, (text_end - slot.right()).max(0.0), h);
    let label = mem::take(&mut ui.state.popup.rows[i].label);
    let drawn = Label::new(&label, ink.fade(shown)).paint(ui, text);
    ui.state.popup.rows[i].label = label;
    drawn?;
    let shortcut = mem::take(&mut ui.state.popup.rows[i].shortcut);
    let drawn = if shortcut.is_empty() {
        Ok(())
    } else {
        Label::new(&shortcut, p.dim.fade(shown))
            .small()
            .align(Align::End)
            .paint(ui, text)
    };
    ui.state.popup.rows[i].shortcut = shortcut;
    drawn?;
    paint_badge(ui, i, badge_at)?;
    if children {
        Label::new("›", ink.fade(shown))
            .align(Align::End)
            .paint(ui, cell)?;
    }
    Ok(())
}

/// The width row `i`'s badge takes, zero when it has none.
fn badge_width<Id: WidgetId>(ui: &mut Ui<'_, Id>, i: usize) -> f32 {
    let Some(badge) = ui.state.popup.rows[i].badge.take() else {
        return 0.0;
    };
    let width = badge.view().width(ui);
    ui.state.popup.rows[i].badge = Some(badge);
    width
}

fn paint_badge<Id: WidgetId>(ui: &mut Ui<'_, Id>, i: usize, at: Rect) -> AureaResult<()> {
    let Some(badge) = ui.state.popup.rows[i].badge.take() else {
        return Ok(());
    };
    let drawn = badge.view().paint(ui, at);
    ui.state.popup.rows[i].badge = Some(badge);
    drawn
}

fn row_action<Id: WidgetId>(
    ui: &Ui<'_, Id>,
    rect: Rect,
    cell: Rect,
    i: usize,
    input: Interaction,
) -> bool {
    let row = &ui.state.popup.rows[i];
    // A touch reports MouseExited immediately after release. Choose the row at
    // the accepted click, rather than requiring a hover pointer to remain alive.
    let at = if input.clicked {
        ui.state.click_at.or_else(|| ui.pointer())
    } else {
        ui.pointer()
    };
    let over = at.is_some_and(|point| rect.inset(1.0).contains(point) && cell.contains(point));
    row.enabled
        && over
        && (input.clicked
            || (input.hovered
                && (ui.state.popup.highlight != Some(i)
                    || (row.has_children && !row.children.is_empty()))))
}
/// An open card being drawn, from [`Ui::begin_popup_card`] or
/// [`Ui::begin_popup_card_beside`]. [`Self::end`] or dropping it lifts the clip.
#[must_use = "the card ends as soon as this is dropped"]
pub struct PopupCard<'u, 'a, Id: WidgetId = u32> {
    ui: &'u mut Ui<'a, Id>,
    /// `None` once ended.
    open: Option<OpenCard<Id>>,
    rect: Rect,
}

impl<'u, 'a, Id: WidgetId> PopupCard<'u, 'a, Id> {
    pub(super) fn over(ui: &'u mut Ui<'a, Id>, open: OpenCard<Id>) -> Self {
        let rect = open.rect;
        Self {
            ui,
            open: Some(open),
            rect,
        }
    }

    /// The [`Ui`], clipped to the card.
    pub fn ui(&mut self) -> &mut Ui<'a, Id> {
        self.ui
    }

    /// The whole card.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// The card inset by the theme's padding.
    pub fn content(&self) -> Rect {
        self.rect.inset(self.ui.theme.padding)
    }

    /// Ends the card.
    pub fn end(mut self) -> AureaResult<()> {
        self.finish()
    }

    fn finish(&mut self) -> AureaResult<()> {
        match self.open.take() {
            Some(open) => open.close(self.ui),
            None => Ok(()),
        }
    }
}

/// A card's clip in force, apart from the [`Ui`] so that a guard can hold both.
pub(super) struct OpenCard<Id> {
    outer: Option<Rect>,
    pub(super) rect: Rect,
    /// The card that keeps what is drawn here in its Tab order, and where that starts; `None`
    /// for a card beside a widget, which takes no focus.
    focus: Option<(Key<Id>, usize)>,
}

impl<Id: WidgetId> OpenCard<Id> {
    /// Clips to the card at `rect`, not its content, so a button at the edge keeps its ring.
    pub(super) fn clip(
        ui: &mut Ui<'_, Id>,
        rect: Rect,
        owner: Option<Key<Id>>,
    ) -> AureaResult<Self> {
        let focus = owner.map(|owner| (owner, ui.state.order.len()));
        Ok(Self {
            outer: ui.push_clip(rect)?,
            rect,
            focus,
        })
    }

    /// Lifts the clip in a panic, with nothing else.
    pub(super) fn unclip(self, ui: &mut Ui<'_, Id>) {
        let _ = ui.pop_clip(self.outer);
    }

    pub(super) fn close(self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        let restored = ui.pop_clip(self.outer);
        let Some((owner, start)) = self.focus else {
            return restored;
        };
        let state = &mut *ui.state;
        let order = match state.popup.under_card(owner) {
            Some((_, order)) => order,
            None => &mut state.popup.focus_order,
        };
        order.clear();
        order.extend_from_slice(&state.order[start..]);
        state.tab_places.arrange(order);
        if state.popup.is_card()
            && state.popup.is_open_for(owner)
            && !state.popup.owns_focus(state.focus)
        {
            let focus = state.popup.next_focus(None, false);
            if state.focus != focus {
                state.give_focus(focus);
                state.focus_visible = true;
                state.changed = true;
            }
        }
        restored
    }
}

impl<Id: WidgetId> fmt::Debug for PopupCard<'_, '_, Id> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PopupCard").finish_non_exhaustive()
    }
}

impl<Id: WidgetId> Drop for PopupCard<'_, '_, Id> {
    fn drop(&mut self) {
        if thread::panicking() {
            if let Some(open) = self.open.take() {
                open.unclip(self.ui);
            }
        } else if let Err(e) = self.finish() {
            log::warn!("popup card: {e}");
        }
    }
}

impl<Id: WidgetId> Ui<'_, Id> {
    /// Opens a card at logical canvas coordinates.
    pub fn open_popup_card(&mut self, id: Id, rect: Rect) {
        let focus = self.state.focus;
        self.state
            .popup
            .open_card(Key::new(id, MENU_PART), rect, focus);
        self.state.give_focus(None);
        self.mark_changed();
    }

    /// [`Self::begin_popup_card`] around `content`, which gets [`PopupCard::content`].
    pub fn popup_card<R>(
        &mut self,
        id: Id,
        content: impl FnOnce(&mut Self, Rect) -> AureaResult<R>,
    ) -> AureaResult<Option<R>> {
        let Some(mut card) = self.begin_popup_card(id)? else {
            return Ok(None);
        };
        let inner = card.content();
        let value = content(card.ui(), inner);
        card.end()?;
        value.map(Some)
    }
}

impl<'a, Id: WidgetId> Ui<'a, Id> {
    /// Begins open card `id`; `None` while it is closed. Call it last in the frame, so the card
    /// is over everything.
    ///
    /// ```rust,no_run
    /// use aurea::{AureaResult, Rect};
    /// use aurea::ui::{Slider, Ui};
    /// fn brush_card(ui: &mut Ui<'_>, radius: &mut f32, open: bool) -> AureaResult<()> {
    ///     if open {
    ///         ui.open_popup_card(10, Rect::new(100.0, 80.0, 240.0, 80.0));
    ///     }
    ///     if let Some(mut card) = ui.begin_popup_card(10)? {
    ///         let content = card.content();
    ///         Slider::new(radius, 1.0..=200.0).show(card.ui(), 11, content)?;
    ///         card.end()?;
    ///     }
    ///     Ok(())
    /// }
    /// ```
    pub fn begin_popup_card(&mut self, id: Id) -> AureaResult<Option<PopupCard<'_, 'a, Id>>> {
        let open = self.open_card_body(id)?;
        Ok(open.map(|open| PopupCard::over(self, open)))
    }

    /// [`Self::begin_popup_card`] without the guard.
    pub(super) fn open_card_body(&mut self, id: Id) -> AureaResult<Option<OpenCard<Id>>> {
        let owner = Key::new(id, MENU_PART);
        if !self.state.popup.has_card(owner) {
            return Ok(None);
        }
        let under = match self.state.popup.under_card(owner) {
            Some((drawn, _)) => {
                *drawn = true;
                true
            }
            None => {
                self.state.popup.card_drawn = true;
                false
            }
        };
        #[allow(clippy::cast_precision_loss)]
        let canvas = Rect::new(0.0, 0.0, self.ctx.width() as f32, self.ctx.height() as f32);
        if under || self.state.popup.held {
            self.interact_without_focus(id, BACKDROP_PART, canvas, Sense::Hover, true);
        } else {
            self.interact(id, BACKDROP_PART, canvas, Sense::Hover, true);
        }
        // Over a list or menu the press outside is theirs, even with the card's own id.
        if !under && self.press(id, BACKDROP_PART).is_some() {
            if self.state.popup.held {
                self.state.popup.close_asked = true;
            } else {
                self.close_popup();
                return Ok(None);
            }
        }
        let requested = self.state.popup.card_anchor();
        let width = requested.width.max(0.0).min(canvas.width);
        let height = requested.height.max(0.0).min(canvas.height);
        let rect = Rect::new(
            requested.x.clamp(0.0, (canvas.width - width).max(0.0)),
            requested.y.clamp(0.0, (canvas.height - height).max(0.0)),
            width,
            height,
        );
        card(self.theme).paint(self, rect)?;
        self.interact(id, CARD_PART, rect, Sense::Hover, true);
        OpenCard::clip(self, rect, Some(owner)).map(Some)
    }
}

impl<Id: WidgetId> Ui<'_, Id> {
    /// Leaves closing the open card to the app: Escape and a press outside only ask, read with
    /// [`Self::popup_card_close_asked`], and [`Self::close_popup`] closes it. Tab still stays in it.
    /// A list or menu opened from the card opens over it and gives it back when it closes, and
    /// losing the window's focus closes only that.
    ///
    /// Call it after [`Self::open_popup_card`]. With no card open it does nothing, and says so at
    /// the `debug` log level.
    pub fn hold_popup_card(&mut self) {
        if self.state.popup.is_card() {
            self.state.popup.held = true;
        } else {
            log::debug!("hold_popup_card with no card open: call it after open_popup_card");
        }
    }

    /// Whether Escape or a press outside asked held card `id` to close, once.
    #[must_use = "the ask is handed out once"]
    pub fn popup_card_close_asked(&mut self, id: Id) -> bool {
        self.state.popup.take_close_asked(Key::new(id, MENU_PART))
    }

    /// How every menu and dropdown list behaves from now on.
    pub fn set_menu_options(&mut self, options: MenuOptions) {
        self.state.popup.options = options;
    }

    /// Opens a context menu for `id` at `at`, usually where the secondary button went down.
    pub fn open_menu<'a>(
        &mut self,
        id: Id,
        at: Point,
        items: impl IntoIterator<Item = MenuItem<'a>>,
    ) {
        let focus = self.state.focus;
        let anchor = Rect::new(at.x, at.y - 4.0, 0.0, 0.0);
        self.state
            .popup
            .open(Key::new(id, MENU_PART), anchor, 0.0, items, focus);
        self.mark_changed();
    }

    /// Opens a context menu built from data, nested as deep as it goes.
    pub fn open_owned_menu(&mut self, id: Id, at: Point, items: &[OwnedMenuItem]) {
        self.open_menu(id, at, items.iter().map(OwnedMenuItem::item));
        for (row, item) in self.state.popup.rows.iter_mut().zip(items) {
            row.assign_owned(item);
        }
    }

    /// Opens a context menu built from data with explicit check and highlight colors.
    pub fn open_owned_menu_styled(
        &mut self,
        id: Id,
        at: Point,
        items: &[OwnedMenuItem],
        style: PopupStyle,
    ) {
        self.open_owned_menu(id, at, items);
        self.state.popup.style = Some(style);
    }

    /// Opens a context menu with explicit check and highlight colors.
    pub fn open_menu_styled<'a>(
        &mut self,
        id: Id,
        at: Point,
        items: impl IntoIterator<Item = MenuItem<'a>>,
        style: PopupStyle,
    ) {
        self.open_menu(id, at, items);
        self.state.popup.style = Some(style);
    }

    /// The row picked from `id`'s context menu, once.
    #[must_use = "the pick is handed out once"]
    pub fn menu_picked(&mut self, id: Id) -> Option<usize> {
        self.state.popup.take_pick(Key::new(id, MENU_PART))
    }

    /// The selected leaf's indices, from the root through its submenus, once.
    #[must_use = "the pick is handed out once"]
    pub fn menu_picked_path(&mut self, id: Id) -> Option<Vec<usize>> {
        self.state.popup.take_path(Key::new(id, MENU_PART))
    }

    /// The tag of the row picked from `id`'s context menu, at any depth, once; `None` too when the
    /// picked row has no tag.
    #[must_use = "the pick is handed out once"]
    pub fn menu_picked_tag(&mut self, id: Id) -> Option<u64> {
        self.state.popup.take_tag(Key::new(id, MENU_PART))
    }

    /// Whether `id`'s context menu is open, or its held card with a list or menu over it.
    pub fn is_menu_open(&self, id: Id) -> bool {
        let key = Key::new(id, MENU_PART);
        self.state.popup.is_open_for(key) || self.state.popup.has_card(key)
    }

    /// Old name of [`is_menu_open`](Self::is_menu_open).
    #[deprecated(since = "0.2.0", note = "use `is_menu_open`")]
    pub fn menu_open(&self, id: Id) -> bool {
        self.is_menu_open(id)
    }

    /// Closes whatever popup is open, and a held card under a list or menu with it.
    pub fn close_popup(&mut self) {
        if self.state.popup.is_open() {
            let focus = self.state.popup.close_all();
            self.state.give_focus(focus);
            self.mark_changed();
        }
    }
}

/// Widget id of a context menu's owner, the key its picks are read by.
pub(crate) const MENU_PART: u16 = 0xFFFE;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{CpuRasterizer, Icon};
    use crate::ui::rig::{Rig, key_down, left_button, mouse_move};
    use crate::ui::{Button, TextField};
    use crate::window::{Modifiers, MouseButton, PointerKind, WindowEvent};

    fn menu_frame(rig: &mut Rig) {
        rig.frame(|ui| {
            Button::new("Background")
                .show(ui, 1, Rect::new(0.0, 210.0, 80.0, 30.0))
                .expect("background");
        });
    }

    /// A menu too tall for its canvas, on a touch host.
    fn long_menu() -> Rig {
        let mut rig = Rig::new(320, 240).still();
        rig.state.touch_scrolling = true;
        rig.frame(|ui| {
            ui.open_menu(
                9,
                Point::new(10.0, 10.0),
                iter::repeat_n(MenuItem::new("Row"), 40),
            );
        });
        menu_frame(&mut rig);
        rig
    }

    #[test]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn a_cards_content_can_reach_into_its_padding() {
        let mut rig = Rig::new(300, 200).still();
        let card = Rect::new(40.0, 40.0, 200.0, 100.0);
        let red = Color::rgb(255, 0, 0);
        let frame = |rig: &mut Rig| {
            rig.frame(|ui| {
                ui.open_popup_card(10, card);
                ui.popup_card(10, |ui, content| {
                    // A button at the content's edge, with its ring just outside.
                    ui.fill(content.inset(-3.0), red)
                })
                .expect("card");
            });
        };
        frame(&mut rig);
        frame(&mut rig);
        let padding = rig.theme.padding;
        let y = (card.y + card.height / 2.0) as u32;
        let inside = rig.pixel((card.x + card.width / 2.0) as u32, y);
        let edge = rig.pixel((card.x + padding - 2.0) as u32, y);
        assert_eq!(edge, inside, "the ring is not cut at the padding");
        assert_ne!(
            rig.pixel((card.x - 10.0) as u32, y),
            inside,
            "nothing past the card"
        );
    }

    #[test]
    fn a_finger_scrolls_a_long_menu_and_picks_nothing() {
        let mut rig = long_menu();
        rig.button(50.0, 150.0, true);
        menu_frame(&mut rig);
        rig.drag_to(50.0, 90.0);
        menu_frame(&mut rig);
        assert_eq!(rig.state.popup.scroll, 60.0);
        rig.button(50.0, 90.0, false);
        rig.send(WindowEvent::MouseExited);
        menu_frame(&mut rig);
        assert!(rig.state.popup.is_open(), "the lift picks nothing");
        assert_eq!(rig.state.popup.take_pick(Key::new(9, MENU_PART)), None);
    }

    #[test]
    fn a_move_from_one_row_to_the_next_asks_for_a_frame_and_lights_it() {
        let mut rig = long_menu();
        for row in [1, 2] {
            let at = rig.state.popup.rows[row].rect.center();
            assert!(rig.send(mouse_move(at.x, at.y, 0)), "onto row {row}");
            menu_frame(&mut rig);
            assert_eq!(rig.state.popup.highlight, Some(row));
            assert!(!rig.send(mouse_move(at.x + 2.0, at.y, 0)), "within it");
        }
    }

    #[test]
    fn a_tap_within_the_slop_still_picks_a_row() {
        let mut rig = long_menu();
        let at = rig.state.popup.rows[2].rect.center();
        rig.button(at.x, at.y, true);
        menu_frame(&mut rig);
        rig.drag_to(at.x, at.y + 3.0);
        menu_frame(&mut rig);
        rig.button(at.x, at.y + 3.0, false);
        rig.send(WindowEvent::MouseExited);
        menu_frame(&mut rig);
        assert_eq!(rig.state.popup.take_pick(Key::new(9, MENU_PART)), Some(2));
    }

    #[test]
    fn a_wider_slop_lets_a_wobbling_tap_pick() {
        let mut rig = long_menu();
        rig.frame(|ui| ui.set_menu_options(MenuOptions::new().drag_slop(30.0)));
        let at = rig.state.popup.rows[2].rect.center();
        rig.button(at.x, at.y, true);
        menu_frame(&mut rig);
        rig.drag_to(at.x, at.y + 20.0);
        menu_frame(&mut rig);
        assert_eq!(rig.state.popup.scroll, 0.0, "inside the slop");
        rig.drag_to(at.x, at.y + 3.0);
        menu_frame(&mut rig);
        rig.button(at.x, at.y + 3.0, false);
        rig.send(WindowEvent::MouseExited);
        menu_frame(&mut rig);
        assert_eq!(rig.state.popup.take_pick(Key::new(9, MENU_PART)), Some(2));
    }

    #[test]
    fn a_mouse_on_the_desktop_does_not_drag_rows() {
        let mut rig = long_menu();
        rig.state.touch_scrolling = false;
        rig.button(50.0, 150.0, true);
        menu_frame(&mut rig);
        rig.drag_to(50.0, 90.0);
        menu_frame(&mut rig);
        assert_eq!(rig.state.popup.scroll, 0.0);
    }

    #[test]
    fn a_fling_carries_on_slows_and_stops_at_a_press() {
        let mut rig = long_menu();
        // the rows' offset going down the list
        rig.state.popup.fling = Some(Thrown {
            level: 0,
            fling: Fling::new(2000.0, clock::now() - Duration::from_millis(20)),
        });
        menu_frame(&mut rig);
        let first = rig.state.popup.scroll;
        assert!(first > 0.0);
        let speed = rig.state.popup.fling.expect("still going").fling.speed();
        assert!(speed < 2000.0, "{speed}");
        rig.button(50.0, 150.0, true);
        menu_frame(&mut rig);
        assert!(rig.state.popup.fling.is_none());
    }

    #[test]
    fn a_fling_stops_at_the_end() {
        let mut rig = long_menu();
        // back past the top
        rig.state.popup.fling = Some(Thrown {
            level: 0,
            fling: Fling::new(-1000.0, clock::now() - Duration::from_millis(20)),
        });
        menu_frame(&mut rig);
        assert_eq!(rig.state.popup.scroll, 0.0);
        assert!(rig.state.popup.fling.is_none());
    }

    #[test]
    fn touch_release_selects_menu_after_pointer_exit() {
        let mut rig = Rig::new(320, 240).still();
        rig.frame(|ui| {
            ui.open_menu(
                9,
                Point::new(10.0, 10.0),
                [MenuItem::new("Open"), MenuItem::new("Settings")],
            );
        });
        let at = rig.state.popup.rows[1].rect.center();
        for pressed in [true, false] {
            rig.button(at.x, at.y, pressed);
        }
        // Touch and Pencil report pointer exit immediately after the release.
        rig.send(WindowEvent::MouseExited);
        menu_frame(&mut rig);
        assert_eq!(rig.state.popup.take_pick(Key::new(9, MENU_PART)), Some(1));
        assert!(!rig.state.popup.is_open());
    }

    #[test]
    fn popup_selection_colors_are_applied_and_do_not_leak_to_the_next_menu() {
        let mut rig = Rig::new(320, 240).still();
        rig.frame(|ui| {
            ui.open_menu_styled(
                9,
                Point::new(20.0, 20.0),
                [MenuItem::new("Picked").checked(true)],
                PopupStyle {
                    check: Color::rgb(255, 0, 255),
                    highlight: Color::rgb(0, 255, 0),
                },
            );
        });
        assert!(
            rig.raster.pixels().contains(&0xff00_ff00),
            "custom highlight"
        );
        assert!(
            rig.raster
                .pixels()
                .iter()
                .any(|pixel| pixel & 0x00ff_00ff == 0x00ff_00ff),
            "custom check"
        );
        rig.state.popup.open(
            Key::new(9, MENU_PART),
            Rect::default(),
            0.0,
            [MenuItem::new("Plain")],
            None,
        );
        assert!(rig.state.popup.style.is_none());
    }

    #[test]
    fn an_owned_menu_takes_the_popup_colors_too() {
        let mut rig = Rig::new(320, 240).still();
        rig.frame(|ui| {
            ui.open_owned_menu_styled(
                9,
                Point::new(20.0, 20.0),
                &[OwnedMenuItem::new("Picked").checked(true)],
                PopupStyle {
                    check: Color::rgb(255, 0, 255),
                    highlight: Color::rgb(0, 255, 0),
                },
            );
        });
        assert!(rig.raster.pixels().contains(&0xff00_ff00));
        assert!(rig.state.popup.style.is_some());
    }

    #[test]
    fn header_rows_are_skipped_and_never_picked() {
        let owner = Key::new(9u8, MENU_PART);
        let items = [MenuItem::header("Edit"), MenuItem::new("Copy")];
        let mut popup = Popup::default();
        popup.open(owner, Rect::default(), 0.0, items, None);
        popup.key(KeyCode::Down);
        assert_eq!(popup.highlight, Some(1));
        popup.key(KeyCode::Up);
        assert_eq!(popup.highlight, Some(1));
        assert_eq!(popup.pick(0), None);
        assert!(popup.is_open());
        assert_eq!(popup.take_pick(owner), None);
    }

    #[test]
    fn a_pointer_click_on_a_header_row_does_not_pick_it() {
        let mut rig = Rig::new(320, 240).still();
        rig.frame(|ui| {
            ui.open_menu(
                9,
                Point::new(10.0, 10.0),
                [MenuItem::header("Edit"), MenuItem::new("Copy")],
            );
        });
        let at = rig.state.popup.rows[0].rect.center();
        for pressed in [true, false] {
            rig.button(at.x, at.y, pressed);
        }
        menu_frame(&mut rig);
        assert_eq!(rig.state.popup.take_pick(Key::new(9, MENU_PART)), None);
        assert!(rig.state.popup.is_open());
    }

    #[test]
    fn nested_keyboard_menus_return_leaf_paths() {
        let leaves = [
            MenuItem::new("Disabled").enabled(false),
            MenuItem::new("Leaf"),
        ];
        let children = [
            MenuItem::separator(),
            MenuItem::new("Deep").submenu(&leaves),
        ];
        let items = [
            MenuItem::new("Branch").submenu(&children),
            MenuItem::new("Root leaf"),
        ];
        let owner = Key::new(9u8, MENU_PART);
        let focus = Key::new(1, 0);
        let mut popup = Popup::default();
        popup.open(owner, Rect::default(), 0.0, items, Some(focus));
        popup.key(KeyCode::Down);
        assert_eq!(popup.key(KeyCode::Right), (true, None));
        assert_eq!(popup.highlight, Some(1));
        popup.key(KeyCode::Enter);
        assert_eq!(popup.parents.len(), 2);
        assert_eq!(popup.highlight, Some(1));
        assert_eq!(popup.key(KeyCode::Enter), (true, Some(Some(focus))));
        assert!(!popup.is_open());
        assert_eq!(
            popup.take_pick(owner),
            None,
            "legacy calls must not lose a nested pick"
        );
        assert_eq!(popup.take_path(owner), Some(vec![0, 1, 1]));
        assert_eq!(popup.take_path(owner), None);
    }

    #[test]
    fn owned_menus_nest_at_any_depth() {
        let leaf = OwnedMenuItem::new("Leaf").tag(7);
        let mid = OwnedMenuItem::new("Mid").submenu(vec![leaf]);
        let items = [OwnedMenuItem::new("Top").submenu(vec![mid])];
        let owner = Key::new(9u8, MENU_PART);
        let mut popup = Popup::default();
        popup.open(
            owner,
            Rect::default(),
            0.0,
            items.iter().map(OwnedMenuItem::item),
            None,
        );
        popup.rows[0].assign_owned(&items[0]);
        popup.key(KeyCode::Down);
        popup.key(KeyCode::Right);
        popup.key(KeyCode::Right);
        popup.key(KeyCode::Enter);
        assert_eq!(popup.take_path(owner), Some(vec![0, 0, 0]));
    }

    #[test]
    fn picked_rows_hand_back_their_tags() {
        let leaves = [MenuItem::new("Leaf").tag(42)];
        let items = [
            MenuItem::new("Branch").submenu(&leaves),
            MenuItem::new("Plain"),
        ];
        let owner = Key::new(9u8, MENU_PART);
        let mut popup = Popup::default();
        popup.open(owner, Rect::default(), 0.0, items, None);
        popup.key(KeyCode::Home);
        popup.key(KeyCode::Right);
        popup.key(KeyCode::Enter);
        assert_eq!(popup.take_tag(Key::new(8u8, MENU_PART)), None);
        assert_eq!(popup.take_tag(owner), Some(42));
        assert_eq!(popup.take_tag(owner), None);
        popup.open(owner, Rect::default(), 0.0, items, None);
        popup.key(KeyCode::End);
        popup.key(KeyCode::Enter);
        assert_eq!(popup.take_tag(owner), None, "an untagged row has none");
    }

    #[test]
    fn left_and_escape_return_to_the_parent_before_dismissing() {
        let leaves = [MenuItem::new("Leaf")];
        let items = [MenuItem::new("Branch").submenu(&leaves)];
        let mut popup = Popup::default();
        popup.open(Key::new(9u8, MENU_PART), Rect::default(), 0.0, items, None);
        popup.key(KeyCode::Home);
        popup.key(KeyCode::Right);
        popup.key(KeyCode::Left);
        assert_eq!(popup.highlight, Some(0));
        popup.key(KeyCode::Enter);
        assert_eq!(popup.key(KeyCode::Escape), (true, None));
        assert!(popup.is_open());
        assert_eq!(popup.key(KeyCode::Escape), (true, Some(None)));
    }

    #[test]
    fn tab_dismissal_skips_the_closed_menu_in_the_focus_order() {
        let mut rig = Rig::new(320, 240).still();
        rig.state.focus(1, 0);
        rig.state.popup.open(
            Key::new(9, MENU_PART),
            Rect::default(),
            0.0,
            [MenuItem::new("Leaf")],
            Some(Key::new(1, 0)),
        );
        menu_frame(&mut rig);
        rig.key(KeyCode::Tab);
        menu_frame(&mut rig);
        assert!(!rig.state.popup.is_open());
        assert_eq!(rig.state.focus, Some(Key::new(1, 0)));
    }

    #[test]
    fn pointer_can_open_checked_submenus_and_pick_without_clicking_through() {
        let children = [MenuItem::new("Child")];
        let items = [MenuItem::new("Branch").checked(true).submenu(&children)];
        let mut rig = Rig::new(320, 240).still();
        rig.state.popup.open(
            Key::new(9, MENU_PART),
            Rect::new(250.0, 20.0, 0.0, 0.0),
            0.0,
            items,
            None,
        );
        menu_frame(&mut rig);
        let point = rig.state.popup.rows[0].rect.center();
        rig.at(point.x, point.y);
        menu_frame(&mut rig);
        assert_eq!(rig.state.popup.parents.len(), 1);
        menu_frame(&mut rig);
        let point = rig.state.popup.rows[0].rect.center();
        assert!(
            point.x < rig.state.popup.parents[0].rows[0].rect.x,
            "child flips left at the edge"
        );
        for pressed in [true, false] {
            rig.button(point.x, point.y, pressed);
            menu_frame(&mut rig);
        }
        assert!(!rig.state.popup.is_open());
        assert_eq!(
            rig.state.popup.take_path(Key::new(9, MENU_PART)),
            Some(vec![0, 0])
        );
    }

    #[test]
    fn keyboard_reveals_scrolled_rows_and_tiny_menu_canvases_stay_valid() {
        let items = (0..80).map(|_| MenuItem::new("Row"));
        let mut rig = Rig::new(320, 240).still();
        rig.state
            .popup
            .open(Key::new(9, MENU_PART), Rect::default(), 0.0, items, None);
        menu_frame(&mut rig);
        rig.state.popup.key(KeyCode::End);
        menu_frame(&mut rig);
        assert!(rig.state.popup.scroll > 0.0);
        let last = rig.state.popup.rows[79].rect;
        assert!(last.bottom() <= 240.0);
        rig.raster = CpuRasterizer::with_size((2, 3));
        rig.frame(|ui| {
            let rect = place(
                ui,
                Rect::new(0.0, 0.0, 2.0, 3.0),
                &Metrics::of(ui.theme.control_height),
            );
            assert!(rect.width >= 0.0 && rect.height >= 0.0);
        });
    }

    fn menu_width(items: &[MenuItem<'_>]) -> f32 {
        let mut rig = Rig::new(320, 240).still();
        rig.state.popup.open(
            Key::new(9, MENU_PART),
            Rect::default(),
            0.0,
            items.iter().copied(),
            None,
        );
        rig.frame(|ui| {
            let m = Metrics::of(ui.theme.control_height);
            place(ui, Rect::new(0.0, 0.0, 320.0, 240.0), &m).width
        })
    }

    #[test]
    fn a_mark_column_is_kept_only_where_a_row_has_a_mark() {
        let column = Metrics::of(Theme::dark().control_height).column();
        let plain = menu_width(&[MenuItem::new("Copy"), MenuItem::new("Paste")]);
        let iconned = menu_width(&[
            MenuItem::new("Copy").icon(Icon::Plus),
            MenuItem::new("Paste"),
        ]);
        let swatched = menu_width(&[
            MenuItem::new("Copy"),
            MenuItem::new("Paste").swatch(Color::rgb(0, 200, 0)),
        ]);
        assert!((iconned - plain - column).abs() < 0.01, "{plain} {iconned}");
        assert_eq!(
            swatched, iconned,
            "every row keeps the column once one has a mark"
        );
        let alone = menu_width(&[MenuItem::new("Copy")]);
        let badged = menu_width(&[MenuItem::new("Copy").badge(Badge::new("3"))]);
        assert!(badged > alone + 10.0, "{alone} {badged}");
    }

    struct Card {
        rig: Rig,
        background: String,
        text: String,
        background_clicks: usize,
        card_clicks: usize,
    }

    impl Card {
        fn new() -> Self {
            let mut card = Self {
                rig: Rig::new(320, 240).still(),
                background: "background".into(),
                text: String::new(),
                background_clicks: 0,
                card_clicks: 0,
            };
            card.rig.state.focus(1, 0);
            card.frame(false, false);
            card.frame(true, true);
            card
        }

        fn frame(&mut self, open: bool, show: bool) {
            self.rig.frame(|ui| {
                if Button::new("Behind")
                    .show(ui, 8, Rect::new(0.0, 0.0, 320.0, 240.0))
                    .expect("background")
                    .clicked
                {
                    self.background_clicks += 1;
                }
                TextField::new(&mut self.background)
                    .show(ui, 1, Rect::new(0.0, 0.0, 50.0, 35.0))
                    .expect("background field");
                if open {
                    ui.open_popup_card(9, Rect::new(60.0, 50.0, 150.0, 130.0));
                }
                if show {
                    ui.popup_card(9, |ui, rect| {
                        TextField::new(&mut self.text).show(
                            ui,
                            2,
                            Rect::new(rect.x, rect.y, rect.width, 30.0),
                        )?;
                        if Button::new("Apply")
                            .show(ui, 3, Rect::new(rect.x, rect.y + 38.0, rect.width, 30.0))?
                            .clicked
                        {
                            self.card_clicks += 1;
                        }
                        Ok(())
                    })
                    .expect("card");
                }
            });
        }

        fn key(&mut self, key: KeyCode, shift: bool) {
            assert!(
                self.rig
                    .state
                    .handle_input(&key_down(
                        key,
                        Modifiers {
                            shift,
                            ..Modifiers::default()
                        }
                    ))
                    .consumed
            );
            self.frame(false, true);
        }

        fn button(&mut self, x: f64, y: f64, pressed: bool) {
            self.rig.state.handle_input(&left_button(x, y, pressed));
            self.frame(false, true);
        }
    }

    #[test]
    fn card_contents_edit_and_tab_without_reaching_background_controls() {
        let mut card = Card::new();
        assert_eq!(card.rig.state.focus, Some(Key::new(2, 0)));
        assert!(
            card.rig
                .state
                .handle_input(&WindowEvent::TextInput {
                    text: "brush".into()
                })
                .consumed
        );
        card.frame(false, true);
        assert_eq!(card.text, "brush");
        assert_eq!(card.background, "background");
        card.key(KeyCode::Tab, false);
        assert_eq!(card.rig.state.focus, Some(Key::new(3, 0)));
        card.key(KeyCode::Enter, false);
        assert_eq!(card.card_clicks, 1);
        card.key(KeyCode::Tab, false);
        assert_eq!(card.rig.state.focus, Some(Key::new(2, 0)));
        card.key(KeyCode::Tab, true);
        assert_eq!(card.rig.state.focus, Some(Key::new(3, 0)));
    }

    #[test]
    fn card_dismissal_restores_focus_and_does_not_click_the_canvas_behind_it() {
        let mut card = Card::new();
        card.button(180.0, 170.0, true);
        card.button(180.0, 170.0, false);
        assert!(
            card.rig.state.is_popup_open(),
            "empty card space is not outside"
        );
        card.button(290.0, 200.0, true);
        card.button(290.0, 200.0, false);
        assert!(!card.rig.state.is_popup_open());
        assert_eq!(card.background_clicks, 0);
        assert_eq!(card.rig.state.focus, Some(Key::new(1, 0)));
    }

    #[test]
    fn escape_and_omission_close_cards_without_invisible_input_capture() {
        let mut card = Card::new();
        card.key(KeyCode::Escape, false);
        assert!(!card.rig.state.is_popup_open());
        assert_eq!(card.rig.state.focus, Some(Key::new(1, 0)));
        card.frame(true, true);
        card.frame(false, false);
        assert!(!card.rig.state.is_popup_open());
        assert_eq!(card.rig.state.focus, Some(Key::new(1, 0)));
    }

    #[test]
    fn a_held_card_only_asks_to_close() {
        let mut card = Card::new();
        card.rig.state.popup.held = true;
        card.key(KeyCode::Tab, false);
        card.key(KeyCode::Escape, false);
        assert!(card.rig.state.is_popup_open(), "Escape asks");
        card.button(290.0, 200.0, true);
        card.button(290.0, 200.0, false);
        assert!(card.rig.state.is_popup_open(), "a press outside asks");
        assert_eq!(card.background_clicks, 0);
        assert_eq!(card.rig.state.focus, Some(Key::new(3, 0)));
        assert!(card.rig.frame(|ui| ui.popup_card_close_asked(9)));
    }

    fn right_click(card: &mut Card, x: f64, y: f64) {
        card.rig.state.handle_input(&WindowEvent::MouseButton {
            button: MouseButton::Right,
            pressed: true,
            modifiers: Modifiers::default(),
            x,
            y,
            click_count: 1,
            pointer: PointerKind::Mouse,
            time: Default::default(),
        });
        card.frame(false, true);
    }

    fn held_card_with_menu() -> Card {
        let mut card = Card::new();
        card.rig.state.popup.held = true;
        card.rig.frame(|ui| {
            ui.popup_card(9, |ui, _| {
                ui.open_menu(7, Point::new(100.0, 100.0), [MenuItem::new("Copy")]);
                Ok(())
            })
            .expect("card");
        });
        card.frame(false, true);
        card
    }

    #[test]
    fn a_right_click_leaves_a_held_card_open_and_outside_only_asks() {
        let mut card = Card::new();
        card.rig.state.popup.held = true;
        right_click(&mut card, 180.0, 170.0);
        assert!(card.rig.state.is_popup_open());
        assert!(!card.rig.state.popup.close_asked);
        right_click(&mut card, 290.0, 200.0);
        assert!(card.rig.state.is_popup_open());
        assert!(card.rig.state.popup.close_asked);
    }

    #[test]
    fn a_menu_over_a_held_card_gives_it_back_when_it_closes() {
        let mut card = held_card_with_menu();
        let key = |id| Key::new(id, MENU_PART);
        assert!(card.rig.state.popup.is_open_for(key(7)));
        assert!(card.rig.state.popup.has_card(key(9)));
        card.key(KeyCode::Escape, false);
        assert!(card.rig.state.popup.is_held_card());
        card.key(KeyCode::Tab, false);
        assert_eq!(card.rig.state.focus, Some(Key::new(3, 0)));
    }

    #[test]
    fn losing_focus_closes_the_menu_over_a_held_card_but_not_the_card() {
        let mut card = held_card_with_menu();
        card.rig.state.handle_input(&WindowEvent::Unfocused);
        card.frame(false, true);
        assert!(card.rig.state.popup.is_held_card());
        card.rig.state.handle_input(&WindowEvent::Unfocused);
        assert!(card.rig.state.popup.is_held_card(), "nothing over it");
    }

    #[test]
    fn close_popup_closes_the_menu_and_the_held_card_under_it() {
        let mut card = held_card_with_menu();
        card.rig.frame(|ui| ui.close_popup());
        assert!(!card.rig.state.is_popup_open());
    }

    #[test]
    fn a_click_on_a_row_over_a_held_card_gives_focus_back() {
        let mut card = Card::new();
        card.rig.state.popup.held = true;
        let owner = Key::new(4, 0);
        card.rig.frame(|ui| {
            ui.popup_card(9, |ui, _| {
                let rows = [MenuItem::new("Small"), MenuItem::new("Large")];
                let at = Rect::new(60.0, 60.0, 80.0, 24.0);
                ui.state.popup.open(owner, at, 80.0, rows, Some(owner));
                Ok(())
            })
            .expect("card");
        });
        card.frame(false, true);
        let row = card.rig.state.popup.rows[1].rect;
        let (x, y) = (f64::from(row.x) + 4.0, f64::from(row.y) + 4.0);
        card.button(x, y, true);
        card.button(x, y, false);
        assert!(card.rig.state.popup.is_held_card());
        assert_eq!(card.rig.state.popup.take_pick(owner), Some(1));
        assert_eq!(card.rig.state.focus, Some(owner));
    }

    #[test]
    fn a_menu_with_the_id_of_the_held_card_closes_alone() {
        let mut card = Card::new();
        card.rig.state.popup.held = true;
        card.rig.frame(|ui| {
            ui.popup_card(9, |ui, _| {
                ui.open_menu(9, Point::new(100.0, 100.0), [MenuItem::new("Copy")]);
                Ok(())
            })
            .expect("card");
        });
        card.frame(false, true);
        assert!(!card.rig.state.popup.is_held_card());
        card.button(290.0, 200.0, true);
        card.button(290.0, 200.0, false);
        assert!(card.rig.state.popup.is_held_card());
        assert!(!card.rig.state.popup.close_asked);
    }

    #[test]
    fn a_held_card_keeps_its_place_under_a_menu_and_a_list() {
        let mut card = Card::new();
        card.rig.state.popup.held = true;
        let mut seen = Vec::new();
        let list = Key::new(4, 0);
        for over in 0..3 {
            card.rig.frame(|ui| {
                ui.popup_card(9, |ui, rect| {
                    seen.push(rect);
                    if over == 0 {
                        ui.open_menu(7, Point::new(100.0, 100.0), [MenuItem::new("Copy")]);
                    } else if over == 1 {
                        let at = Rect::new(60.0, 60.0, 80.0, 24.0);
                        ui.state.popup.close();
                        ui.state
                            .popup
                            .open(list, at, 80.0, [MenuItem::new("A")], Some(list));
                    }
                    Ok(())
                })
                .expect("card");
            });
        }
        assert_eq!(seen.len(), 3);
        assert!(seen.iter().all(|rect| *rect == seen[0]), "{seen:?}");
    }

    #[test]
    fn a_card_that_is_not_held_closes_when_a_menu_opens_over_it() {
        let mut card = Card::new();
        card.rig.frame(|ui| {
            ui.open_menu(7, Point::new(100.0, 100.0), [MenuItem::new("Copy")]);
        });
        card.key(KeyCode::Escape, false);
        assert!(!card.rig.state.is_popup_open());
    }

    #[test]
    fn an_empty_card_does_not_request_frames_forever() {
        let mut rig = Rig::new(320, 240).still();
        for frame in 0..2 {
            rig.frame(|ui| {
                if frame == 0 {
                    ui.open_popup_card(9, Rect::new(10.0, 10.0, 80.0, 50.0));
                }
                ui.popup_card(9, |_, _| Ok(())).expect("card");
            });
        }
        assert!(rig.state.is_popup_open());
        assert!(!rig.state.wants_frame());
    }
}
