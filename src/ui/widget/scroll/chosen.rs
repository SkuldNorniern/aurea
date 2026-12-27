//! What is picked in a list and where its keys are, and how keys and clicks move both.

use super::Picks;
use crate::ui::frame::Ui;
use crate::ui::state::WidgetId;
use crate::window::{KeyCode, Modifiers};

/// Where a list keeps what is picked.
enum Pick<'v> {
    None,
    One(&'v mut Option<usize>),
    /// One pick the list holds itself, for a guard that maps it to something else and takes
    /// Enter.
    Own(Option<usize>),
    Many(&'v mut Picks),
}

/// Where a list keeps the row its keys are at.
enum Cursor<'v> {
    /// It is the pick.
    Picked,
    /// Apart from the pick.
    Apart(&'v mut Option<usize>),
    /// Apart from the pick, held by the list.
    Own(Option<usize>),
}

/// How a list is laid out, for the keys that move in it.
#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub count: usize,
    pub columns: usize,
    /// How many rows are in sight.
    pub page: f32,
}

impl Layout {
    /// The row `key` leads to from `at`, when it moves in a list at all.
    fn step(self, key: KeyCode, at: Option<usize>) -> Option<usize> {
        let last = self.count.checked_sub(1)?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let page = (self.page.floor() as usize)
            .max(1)
            .saturating_mul(self.columns);
        let from = at.unwrap_or(0);
        Some(match key {
            KeyCode::Down | KeyCode::Right if at.is_none() => 0,
            KeyCode::Down => from.saturating_add(self.columns).min(last),
            KeyCode::Up => from.saturating_sub(self.columns),
            KeyCode::Right if self.columns > 1 => (from + 1).min(last),
            KeyCode::Left if self.columns > 1 => from.saturating_sub(1),
            KeyCode::PageDown => from.saturating_add(page).min(last),
            KeyCode::PageUp => from.saturating_sub(page),
            KeyCode::Home => 0,
            KeyCode::End => last,
            _ => return None,
        })
    }
}

/// What the keys did.
#[derive(Clone, Copy, Default)]
pub(super) struct Keyed {
    /// The pick changed.
    pub changed: bool,
    /// The cursor moved.
    pub moved: bool,
    /// Enter was pressed on a row.
    pub activated: bool,
    /// The row taken with Enter or Space, as a click takes one.
    pub taken: Option<usize>,
}

/// What is picked in a list, and the row its keys are at.
pub(super) struct Chosen<'v> {
    pick: Pick<'v>,
    cursor: Cursor<'v>,
}

impl<'v> Chosen<'v> {
    pub(super) const fn none() -> Self {
        Self {
            pick: Pick::None,
            cursor: Cursor::Picked,
        }
    }

    pub(super) fn one(&mut self, picked: &'v mut Option<usize>) {
        self.pick = Pick::One(picked);
    }

    pub(super) fn many(&mut self, picks: &'v mut Picks) {
        self.pick = Pick::Many(picks);
    }

    pub(super) fn apart(&mut self, cursor: &'v mut Option<usize>) {
        self.cursor = Cursor::Apart(cursor);
    }

    /// A pick the list holds itself, with the cursor at `apart` when that is apart from it.
    pub(super) const fn own(picked: Option<usize>, apart: Option<Option<usize>>) -> Self {
        Self {
            pick: Pick::Own(picked),
            cursor: match apart {
                Some(at) => Cursor::Own(at),
                None => Cursor::Picked,
            },
        }
    }

    pub(super) fn contains(&self, index: usize) -> bool {
        match &self.pick {
            Pick::Many(picks) => picks.contains(index),
            _ => self.picked() == Some(index),
        }
    }

    /// The pick, or the one last picked of several.
    pub(super) fn picked(&self) -> Option<usize> {
        match &self.pick {
            Pick::None => None,
            Pick::One(picked) => **picked,
            Pick::Own(picked) => *picked,
            Pick::Many(picks) => picks.cursor(),
        }
    }

    /// The row the keys are at.
    pub(super) fn cursor(&self) -> Option<usize> {
        match &self.cursor {
            Cursor::Picked => self.picked(),
            Cursor::Apart(at) => **at,
            Cursor::Own(at) => *at,
        }
    }

    const fn is_apart(&self) -> bool {
        !matches!(self.cursor, Cursor::Picked)
    }

    fn move_to(&mut self, index: Option<usize>) {
        match &mut self.cursor {
            Cursor::Picked => return,
            Cursor::Apart(at) => **at = index,
            Cursor::Own(at) => *at = index,
        }
        if let (Pick::Many(picks), Some(index)) = (&mut self.pick, index) {
            picks.move_to(index);
        }
    }

    /// Whether the list takes the keyboard.
    pub(super) const fn takes_keys(&self) -> bool {
        self.is_apart() || !matches!(self.pick, Pick::None)
    }

    /// A list that shrank: what was past its end goes to its last row, or none.
    pub(super) fn keep_below(&mut self, count: usize) {
        let last = count.checked_sub(1);
        let kept = |at: Option<usize>| at.and_then(|at| last.map(|last| at.min(last)));
        match &mut self.pick {
            Pick::None => {}
            Pick::One(picked) => **picked = kept(**picked),
            Pick::Own(picked) => *picked = kept(*picked),
            Pick::Many(picks) => picks.keep_below(count),
        }
        match &mut self.cursor {
            Cursor::Picked => {}
            Cursor::Apart(at) => **at = kept(**at),
            Cursor::Own(at) => *at = kept(*at),
        }
    }

    /// Puts a cursor that is nowhere on the pick, or else the first of `count` rows. True when it
    /// moved.
    pub(super) fn settle(&mut self, count: usize) -> bool {
        if !self.is_apart() || self.cursor().is_some() || count == 0 {
            return false;
        }
        self.move_to(Some(self.picked().unwrap_or(0)));
        true
    }

    /// Follows the keys.
    pub(super) fn keys<Id: WidgetId>(&mut self, ui: &Ui<'_, Id>, layout: Layout) -> Keyed {
        let mut keyed = Keyed {
            moved: self.settle(layout.count),
            ..Keyed::default()
        };
        for (key, modifiers) in ui.keys() {
            let modifiers = ui.state.with_sticky(modifiers);
            if let Some(to) = layout.step(key, self.cursor()) {
                keyed.moved |= self.cursor() != Some(to);
                keyed.changed |= self.walk(to, modifiers);
            } else {
                self.press(key, modifiers, layout.count, &mut keyed);
            }
        }
        keyed
    }

    /// Moves the cursor to `to`; true if the pick changed. It is picked too unless the cursor is
    /// apart; of several, ctrl leaves the picks alone and shift takes the rows on the way.
    fn walk(&mut self, to: usize, modifiers: Modifiers) -> bool {
        let is_apart = self.is_apart();
        let changed = match &mut self.pick {
            Pick::One(picked) if !is_apart => picked.replace(to) != Some(to),
            Pick::Own(picked) if !is_apart => picked.replace(to) != Some(to),
            Pick::Many(picks) => change(picks, |picks| {
                if modifiers.shift {
                    picks.extend_to(to);
                } else if is_apart || modifiers.ctrl {
                    picks.move_to(to);
                } else {
                    picks.pick(to);
                }
            }),
            _ => false,
        };
        self.move_to(Some(to));
        changed
    }

    /// A key that stays where it is: Enter, Space, or the one that picks all.
    fn press(&mut self, key: KeyCode, modifiers: Modifiers, count: usize, keyed: &mut Keyed) {
        if let (KeyCode::A, Pick::Many(picks)) = (key, &mut self.pick)
            && modifiers.command()
        {
            keyed.changed |= change(picks, |picks| picks.pick_all(count));
            return;
        }
        let Some(at) = self.cursor() else { return };
        let is_apart = self.is_apart();
        match (key, &mut self.pick) {
            (KeyCode::Enter, _) if !is_apart => {}
            // its guard takes Enter
            (KeyCode::Enter, Pick::Own(_)) => {}
            (KeyCode::Enter, Pick::Many(picks)) if picks.contains(at) => keyed.taken = Some(at),
            (KeyCode::Enter, _) => {
                keyed.changed |= self.click(at, Modifiers::default());
                keyed.taken = Some(at);
            }
            (KeyCode::Space, Pick::Many(picks)) if is_apart || modifiers.ctrl => {
                picks.toggle(at);
                keyed.changed = true;
                keyed.taken = Some(at);
            }
            (KeyCode::Space, _) if is_apart => {
                keyed.changed |= self.click(at, Modifiers::default());
                keyed.taken = Some(at);
            }
            _ => return,
        }
        keyed.activated |= key == KeyCode::Enter;
    }

    /// Follows a click on `index`; true if the pick changed.
    pub(super) fn click(&mut self, index: usize, modifiers: Modifiers) -> bool {
        let changed = match &mut self.pick {
            Pick::None => false,
            Pick::One(picked) => picked.replace(index) != Some(index),
            Pick::Own(picked) => picked.replace(index) != Some(index),
            Pick::Many(picks) => change(picks, |picks| {
                if modifiers.shift {
                    picks.extend_to(index);
                } else if modifiers.command() {
                    picks.toggle(index);
                } else {
                    picks.pick(index);
                }
            }),
        };
        self.move_to(Some(index));
        changed
    }

    /// Follows a click on `index` that only moves a cursor that is apart; else [`Self::click`].
    pub(super) fn touch(&mut self, index: usize, modifiers: Modifiers) -> bool {
        if self.is_apart() {
            self.move_to(Some(index));
            return false;
        }
        self.click(index, modifiers)
    }
}

/// Runs `edit` on `picks`; true if other rows are picked after it.
fn change(picks: &mut Picks, edit: impl FnOnce(&mut Picks)) -> bool {
    let before = picks.ranges().to_vec();
    edit(picks);
    picks.ranges() != before
}
