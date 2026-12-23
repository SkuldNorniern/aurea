//! A card or list beside a widget that keeps the keyboard: the suggestions under a text field, or
//! an app's own card. It takes no focus; a press outside closes it.

use std::mem;

use super::popup::{FADE, Metrics, OpenCard, PopupCard, PopupStyle, place_beside};
use crate::AureaResult;
use crate::render::{Point, Rect};
use crate::ui::accessibility::Role;
use crate::ui::component::card;
use crate::ui::frame::Ui;
use crate::ui::paint::{Component, Label};
use crate::ui::state::{Key, Sense, WidgetId};
use crate::window::{KeyCode, Modifiers};

/// The card's own hit, so a press on it reaches nothing under it.
const CARD_PART: u16 = 0xEFFD;
/// First widget part of a list's rows.
const ROW_PART: u16 = 0xE000;
/// Most rows a list shows; the parts stay clear of a menu's.
pub(crate) const MAX_ROWS: usize = 0x0800;

/// How the keys and the pointer have moved a list this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Nav {
    pub(crate) len: usize,
    pub(crate) highlight: Option<usize>,
    /// Escape or a pick closed it; typing opens it again.
    pub(crate) closed: bool,
    pub(crate) picked: Option<usize>,
}

impl Nav {
    /// Takes `key` if the list uses it; whether it did.
    pub(crate) fn key(&mut self, key: KeyCode, mods: Modifiers) -> bool {
        if self.closed || self.len == 0 || mods.ctrl || mods.alt || mods.command() {
            return false;
        }
        match key {
            KeyCode::Down | KeyCode::Up if mods.shift => false,
            KeyCode::Down => {
                self.highlight = Some(self.highlight.map_or(0, |at| (at + 1) % self.len));
                true
            }
            KeyCode::Up => {
                let last = self.len - 1;
                self.highlight = Some(self.highlight.map_or(last, |at| (at + last) % self.len));
                true
            }
            KeyCode::Enter => {
                let Some(at) = self.highlight.filter(|at| *at < self.len) else {
                    return false;
                };
                self.pick(at);
                true
            }
            KeyCode::Escape => {
                self.closed = true;
                self.highlight = None;
                true
            }
            _ => false,
        }
    }

    fn pick(&mut self, at: usize) {
        self.picked = Some(at);
        self.closed = true;
        self.highlight = None;
    }
}

#[derive(Clone, Copy, Debug)]
struct Open<Id> {
    id: Id,
    owner: Id,
    /// The card, or the field a list hangs from.
    rect: Rect,
    drawn: bool,
    listed: bool,
    /// Closes when the keyboard leaves `owner`, which had it when this opened.
    follows: bool,
}

#[derive(Debug)]
struct List<Id> {
    owner: Option<Id>,
    nav: Nav,
    rows: Vec<String>,
    len: usize,
    style: Option<PopupStyle>,
    scroll: f32,
    /// Where the pointer was in the last frame the rows were drawn; only a move highlights.
    rest: Option<Option<Point>>,
    seen: Option<usize>,
}

impl<Id> Default for List<Id> {
    fn default() -> Self {
        Self {
            owner: None,
            nav: Nav::default(),
            rows: Vec::new(),
            len: 0,
            style: None,
            scroll: 0.0,
            rest: None,
            seen: None,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Beside<Id> {
    open: Option<Open<Id>>,
    list: List<Id>,
}

impl<Id> Default for Beside<Id> {
    fn default() -> Self {
        Self {
            open: None,
            list: List::default(),
        }
    }
}

impl<Id: WidgetId> Beside<Id> {
    pub(crate) fn begin_frame(&mut self) {
        if let Some(open) = &mut self.open {
            open.drawn = false;
        }
    }

    pub(crate) fn close(&mut self) {
        self.open = None;
    }

    /// Closes on a press at `at`, unless it lands on the owner or inside; whether it closed.
    pub(crate) fn press(&mut self, at: Point, hit: Option<Id>) -> bool {
        let outside = self
            .open
            .is_some_and(|open| !open.rect.contains(at) && hit != Some(open.owner));
        if outside {
            self.open = None;
        }
        outside
    }

    /// The keys' and clicks' state for the list of field `id` with `len` rows, kept from frame to
    /// frame while the field has the keyboard.
    pub(crate) fn nav(&mut self, id: Id, len: usize) -> Nav {
        if self.list.owner != Some(id) {
            self.list = List {
                owner: Some(id),
                ..List::default()
            };
        }
        let nav = &mut self.list.nav;
        nav.len = len;
        nav.highlight = nav.highlight.filter(|at| *at < len);
        *nav
    }

    pub(crate) fn keep(&mut self, nav: Nav) {
        self.list.nav = nav;
    }

    /// Forgets the list of field `id`, which lost the keyboard or has nothing to suggest.
    pub(crate) fn release(&mut self, id: Id) {
        if self.list.owner == Some(id) {
            self.list = List::default();
        }
    }

    /// Shows `items` under field `id` at `field` this frame.
    pub(crate) fn show_list(
        &mut self,
        id: Id,
        field: Rect,
        items: &[&str],
        style: Option<PopupStyle>,
    ) {
        self.open = Some(Open {
            id,
            owner: id,
            rect: field,
            drawn: true,
            listed: true,
            follows: true,
        });
        let list = &mut self.list;
        list.style = style;
        list.len = items.len();
        while list.rows.len() < items.len() {
            list.rows.push(String::new());
        }
        for (row, item) in list.rows.iter_mut().zip(items) {
            if row != item {
                row.clear();
                row.push_str(item);
            }
        }
    }

    /// The field whose list is open.
    #[cfg(feature = "accessibility")]
    pub(crate) fn listed_owner(&self) -> Option<Id> {
        self.open.filter(|open| open.listed).map(|open| open.owner)
    }

    /// The keys of the list of field `id`, and of its rows.
    #[cfg(feature = "accessibility")]
    pub(crate) fn keys(&self, id: Id) -> Vec<Key<Id>> {
        let rows = (ROW_PART..CARD_PART).take(self.list.len);
        rows.chain([CARD_PART])
            .map(|part| Key::new(id, part))
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn listed(&self) -> bool {
        self.open.is_some_and(|open| open.listed)
    }

    fn is_card(&self, id: Id) -> bool {
        self.open.is_some_and(|open| open.id == id && !open.listed)
    }
}

impl<'a, Id: WidgetId> Ui<'a, Id> {
    /// Opens card `id` at `rect` beside `owner`, a widget that keeps the keyboard: typing and keys
    /// go on reaching it, and the app routes them to the card itself. A press outside the card and
    /// `owner` closes it, and so does the keyboard leaving `owner` if `owner` had it now. Escape
    /// is the app's: [`Self::close_popup_card_beside`]. Draw it each frame with
    /// [`Self::begin_popup_card_beside`], or it closes.
    pub fn open_popup_card_beside(&mut self, id: Id, rect: Rect, owner: Id) {
        let follows = self.state.focus.is_some_and(|key| key.id == owner);
        self.state.beside.open = Some(Open {
            id,
            owner,
            rect,
            drawn: false,
            listed: false,
            follows,
        });
        self.mark_changed();
    }

    /// [`Self::begin_popup_card_beside`] around `content`, which gets [`PopupCard::content`].
    pub fn popup_card_beside<R>(
        &mut self,
        id: Id,
        content: impl FnOnce(&mut Self, Rect) -> AureaResult<R>,
    ) -> AureaResult<Option<R>> {
        let Some(mut card) = self.begin_popup_card_beside(id)? else {
            return Ok(None);
        };
        let inner = card.content();
        let value = content(card.ui(), inner)?;
        card.end()?;
        Ok(Some(value))
    }

    /// Begins open card `id` beside its owner; `None` while it is closed. Call it last in the
    /// frame, so it is over everything.
    ///
    /// ```rust,no_run
    /// # use aurea::{AureaResult, Rect};
    /// # use aurea::ui::{Label, TextField, Ui};
    /// # fn f(ui: &mut Ui<'_>, host: &mut String) -> AureaResult<()> {
    /// let field = Rect::new(20.0, 20.0, 240.0, 30.0);
    /// if TextField::new(host).show(ui, 1, field)?.changed {
    ///     ui.open_popup_card_beside(2, Rect::new(20.0, 54.0, 240.0, 90.0), 1);
    /// }
    /// if let Some(mut card) = ui.begin_popup_card_beside(2)? {
    ///     let content = card.content();
    ///     let ui = card.ui();
    ///     Label::new("known machines", ui.theme.palette.text).paint(ui, content)?;
    ///     card.end()?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn begin_popup_card_beside(
        &mut self,
        id: Id,
    ) -> AureaResult<Option<PopupCard<'_, 'a, Id>>> {
        if !self.state.beside.is_card(id) {
            return Ok(None);
        }
        #[allow(clippy::cast_precision_loss)]
        let canvas = Rect::new(0.0, 0.0, self.ctx.width() as f32, self.ctx.height() as f32);
        let Some(open) = &mut self.state.beside.open else {
            return Ok(None);
        };
        let width = open.rect.width.max(0.0).min(canvas.width);
        let height = open.rect.height.max(0.0).min(canvas.height);
        let rect = Rect::new(
            open.rect.x.clamp(0.0, (canvas.width - width).max(0.0)),
            open.rect.y.clamp(0.0, (canvas.height - height).max(0.0)),
            width,
            height,
        );
        open.rect = rect;
        open.drawn = true;
        card(self.theme).paint(self, rect)?;
        self.interact_without_focus(id, CARD_PART, rect, Sense::Hover, true);
        let open = OpenCard::clip(self, rect, None)?;
        Ok(Some(PopupCard::over(self, open)))
    }

    /// Closes card `id` beside its owner.
    pub fn close_popup_card_beside(&mut self, id: Id) {
        if self.state.beside.open.is_some_and(|open| open.id == id) {
            self.state.beside.close();
            self.mark_changed();
        }
    }

    /// Whether card `id` beside its owner is open.
    pub fn is_popup_card_beside_open(&self, id: Id) -> bool {
        self.state.beside.is_card(id)
    }

    /// Old name of [`is_popup_card_beside_open`](Self::is_popup_card_beside_open).
    #[deprecated(since = "0.2.0", note = "use `is_popup_card_beside_open`")]
    pub fn popup_card_beside_open(&self, id: Id) -> bool {
        self.is_popup_card_beside_open(id)
    }
}

/// Draws what is open beside its owner, and closes what was not drawn this frame.
pub(crate) fn draw<Id: WidgetId>(ui: &mut Ui<'_, Id>) -> AureaResult<()> {
    let Some(open) = ui.state.beside.open else {
        return Ok(());
    };
    let lost = open.follows && ui.state.focus.is_none_or(|key| key.id != open.owner);
    // A popup closes it, but not the card its owner is drawn in.
    let covered = ui.state.popup.is_open() && !ui.state.popup.card_holds(open.owner);
    if !open.drawn || lost || covered {
        ui.state.beside.close();
        ui.mark_changed();
        return Ok(());
    }
    if open.listed {
        paint_list(ui, open)?;
    }
    Ok(())
}

fn paint_list<Id: WidgetId>(ui: &mut Ui<'_, Id>, open: Open<Id>) -> AureaResult<()> {
    let id = open.id;
    let m = Metrics::of(ui.theme.control_height);
    #[allow(clippy::cast_precision_loss)]
    let canvas = Rect::new(0.0, 0.0, ui.ctx.width() as f32, ui.ctx.height() as f32);
    #[allow(clippy::cast_precision_loss)]
    let total = m.pad * 2.0 + ui.state.beside.list.len as f32 * m.row;
    let height = total
        .min(ui.state.popup.options.tallest)
        .min((canvas.height - 8.0).max(0.0));
    let width = open.rect.width.min((canvas.width - 8.0).max(0.0));
    let rect = place_beside(open.rect, width, height, canvas);
    let room = (total - rect.height).max(0.0);
    let over = ui.pointer().is_some_and(|at| rect.contains(at));
    let wheel = if over {
        let up = ui.scroll_delta_stepped(Point::new(m.row, m.row)).y;
        let _ = ui.take_scroll_delta();
        up
    } else {
        0.0
    };
    let list = &mut ui.state.beside.list;
    list.scroll = (list.scroll - wheel).clamp(0.0, room);
    if list.nav.highlight != list.seen
        && let Some(at) = list.nav.highlight
    {
        #[allow(clippy::cast_precision_loss)]
        let top = m.pad + at as f32 * m.row;
        let bottom = top + m.row;
        if top < list.scroll + m.pad {
            list.scroll = (top - m.pad).max(0.0);
        }
        if bottom > list.scroll + rect.height - m.pad {
            list.scroll = (bottom - rect.height + m.pad).clamp(0.0, room);
        }
    }
    let style = list.style.unwrap_or_else(|| PopupStyle::new(ui.theme));
    let rate = ui.theme.motion.focus * 1.5;
    let shown = ui
        .state
        .tweens
        .from_to((Key::new(id, CARD_PART), FADE), 0.0, 1.0, rate);
    card(ui.theme).fade(shown).paint(ui, rect)?;
    ui.interact_without_focus(id, CARD_PART, rect, Sense::Hover, true);
    ui.clipped(rect.inset(1.0), |ui| rows(ui, id, rect, &m, shown, style))?;
    let list = &mut ui.state.beside.list;
    list.seen = list.nav.highlight;
    Ok(())
}

fn rows<Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    id: Id,
    rect: Rect,
    m: &Metrics,
    shown: f32,
    style: PopupStyle,
) -> AureaResult<()> {
    let ink = ui.theme.palette.text;
    let lead = (ui.theme.padding - m.pad).max(0.0);
    let radius = ui.theme.radius.min(5.0);
    let (len, scroll) = (ui.state.beside.list.len, ui.state.beside.list.scroll);
    let mut hovered = None;
    let mut picked = None;
    for i in 0..len {
        #[allow(clippy::cast_precision_loss)]
        let y = rect.y + m.pad - scroll + i as f32 * m.row;
        if y + m.row < rect.y || y > rect.bottom() {
            continue;
        }
        let cell = Rect::new(
            rect.x + m.pad,
            y,
            (rect.width - m.pad * 2.0).max(0.0),
            m.row,
        );
        #[allow(clippy::cast_possible_truncation)]
        let part = ROW_PART + i as u16;
        let input = ui.interact_without_focus(id, part, cell, Sense::Click, true);
        hovered = hovered.or(input.hovered.then_some(i));
        picked = picked.or(input.clicked.then_some(i));
        let lit = ui.state.beside.list.nav.highlight == Some(i);
        if lit {
            ui.round(cell, radius, style.highlight.fade(shown))?;
        }
        let label = mem::take(&mut ui.state.beside.list.rows[i]);
        ui.with_accessible(id, part, |node| {
            node.set_role(Role::MenuItem);
            if node.label() != Some(label.as_str()) {
                node.set_label(label.as_str());
            }
            node.set_selected(lit);
        });
        let text = Rect::new(
            cell.x + lead,
            cell.y,
            (cell.width - lead).max(0.0),
            cell.height,
        );
        let drawn = Label::new(&label, ink.fade(shown)).paint(ui, text);
        ui.state.beside.list.rows[i] = label;
        drawn?;
    }
    let at = ui.pointer();
    let list = &mut ui.state.beside.list;
    let moved = list.rest.is_some_and(|rest| rest != at);
    list.rest = Some(at);
    if moved && hovered.is_some() && hovered != list.nav.highlight {
        list.nav.highlight = hovered;
        ui.mark_changed();
    }
    if let Some(at) = picked {
        ui.state.beside.list.nav.pick(at);
        ui.mark_changed();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::render::Rect;
    use crate::ui::TextField;
    use crate::ui::rig::Rig;
    use crate::window::KeyCode;

    const FIELD: Rect = Rect::new(20.0, 20.0, 200.0, 30.0);
    const CARD: Rect = Rect::new(20.0, 54.0, 200.0, 80.0);

    fn frame(rig: &mut Rig, text: &mut String, open: bool) -> (bool, bool) {
        rig.frame(|ui| {
            let field = TextField::new(text).show(ui, 1, FIELD).expect("field");
            if open && !ui.is_popup_card_beside_open(2) {
                ui.open_popup_card_beside(2, CARD, 1);
            }
            ui.popup_card_beside(2, |_, _| Ok(())).expect("card");
            (field.focused, ui.is_popup_card_beside_open(2))
        })
    }

    fn opened() -> (Rig, String) {
        let mut rig = Rig::new((320, 240)).still();
        let mut text = String::new();
        rig.state.focus(1, 0);
        frame(&mut rig, &mut text, false);
        frame(&mut rig, &mut text, true);
        (rig, text)
    }

    #[test]
    fn the_card_leaves_the_keyboard_and_the_typing_in_the_owner() {
        let (mut rig, mut text) = opened();
        rig.type_text("a");
        rig.key(KeyCode::Down);
        let (focused, open) = frame(&mut rig, &mut text, true);
        assert!(focused && open);
        assert_eq!(text, "a");
    }

    #[test]
    fn a_press_outside_closes_it_and_one_inside_does_not() {
        let (mut rig, mut text) = opened();
        rig.click(CARD.x + 30.0, CARD.y + 30.0);
        let (focused, open) = frame(&mut rig, &mut text, false);
        assert!(focused && open, "inside, the owner keeps the keyboard");
        rig.click(FIELD.x + 10.0, FIELD.y + 10.0);
        let (_, open) = frame(&mut rig, &mut text, false);
        assert!(open, "on the owner");
        rig.click(300.0, 220.0);
        let (focused, open) = frame(&mut rig, &mut text, false);
        assert!(!open && !focused);
    }

    #[test]
    fn it_closes_when_the_app_stops_drawing_it_or_asks() {
        let (mut rig, mut text) = opened();
        rig.frame(|ui| ui.close_popup_card_beside(2));
        assert!(!frame(&mut rig, &mut text, false).1);
        let (mut rig, mut text) = opened();
        rig.frame(|ui| {
            TextField::new(&mut text).show(ui, 1, FIELD).expect("field");
        });
        assert!(!frame(&mut rig, &mut text, false).1, "not drawn, so closed");
    }

    #[test]
    fn it_closes_when_the_keyboard_leaves_the_owner() {
        let (mut rig, mut text) = opened();
        rig.key(KeyCode::Escape);
        rig.key(KeyCode::Escape);
        frame(&mut rig, &mut text, false);
        assert!(!frame(&mut rig, &mut text, false).1);
    }
}
