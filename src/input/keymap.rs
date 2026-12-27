//! Keyboard shortcuts: a [`Chord`] is a key with modifiers, and a [`Keymap`] maps chords to the
//! app's own actions. Menus read the same keymap, so a menu row shows the chord that runs it.
//!
//! ```rust,no_run
//! use aurea::input::keymap::{Chord, Keymap};
//! use aurea::{KeyCode, Window};
//!
//! # fn main() -> aurea::AureaResult<()> {
//! let window = Window::new("Notes", (640, 480))?;
//! let mut keys = Keymap::new();
//! keys.bind(Chord::key(KeyCode::F5), "reload");
//! keys.bind(Chord::DELETE, "delete");
//! window.on_event(move |event| {
//!     if let Some(action) = keys.resolve(event, false) {
//!         println!("{action}");
//!     }
//! });
//! window.run()
//! # }
//! ```
//!
//! A binding can be limited to a [`Scope`] and can be a sequence of chords. The canvas UI says
//! which scopes the focused widget is in:
//!
//! ```rust,no_run
//! use aurea::input::keymap::{Chord, Dispatch, Keymap, Scope};
//! use aurea::ui::UiState;
//! use aurea::{KeyCode, WindowEvent};
//!
//! const TREE: Scope = Scope("tree");
//!
//! let mut keys = Keymap::new();
//! keys.bind(Chord::DELETE, "delete text")
//!     .bind_in(TREE, Chord::DELETE, "delete file")
//!     .bind_sequence(
//!         &[Chord::command(KeyCode::K), Chord::command(KeyCode::C)],
//!         "comment line",
//!     );
//! let mut state = UiState::<u8>::new();
//! state.set_scopes(7, 0, &[TREE]); // the file tree is widget 7
//! # let event = WindowEvent::CloseRequested;
//! match keys.dispatch(&event, state.focus_scopes(), state.is_text_focused()) {
//!     Dispatch::Action(action) => println!("{action}"),
//!     Dispatch::Pending => println!("{}…", Chord::sequence_label(keys.pending())),
//!     _ => {}
//! }
//! ```

use std::collections::HashMap;
use std::hash::Hash;
use std::mem;
use std::time::{Duration, Instant};

use crate::AureaResult;
use crate::clock;
use crate::window::{KeyCode, Modifiers, Window, WindowEvent};

/// A key and the modifiers held with it.
///
/// ```
/// use aurea::input::keymap::Chord;
/// use aurea::KeyCode;
///
/// let redo = Chord::command(KeyCode::Z).shift();
/// assert!(redo.modifiers.shift);
/// assert!(Chord::key(KeyCode::Left).alt().edits_text());
/// assert!(!Chord::key(KeyCode::F5).edits_text());
/// assert_eq!(Chord::key(KeyCode::Slash).label(), "/");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    /// The key pressed.
    pub key: KeyCode,
    /// Modifiers held with the key.
    pub modifiers: Modifiers,
}

impl Chord {
    /// The key alone.
    pub const fn key(key: KeyCode) -> Self {
        Self {
            key,
            modifiers: Modifiers {
                shift: false,
                ctrl: false,
                alt: false,
                meta: false,
            },
        }
    }

    /// The key with the platform's shortcut key: Command on macOS and iOS, Ctrl elsewhere.
    pub const fn command(key: KeyCode) -> Self {
        let apple = cfg!(any(target_os = "macos", target_os = "ios"));
        let mut chord = Self::key(key);
        chord.modifiers.ctrl = !apple;
        chord.modifiers.meta = apple;
        chord
    }

    /// The key with the shortcut keys of an app whose plain Ctrl keys belong to what it shows,
    /// as a terminal's do: Command on macOS and iOS, Ctrl+Shift elsewhere.
    pub const fn app_command(key: KeyCode) -> Self {
        let apple = cfg!(any(target_os = "macos", target_os = "ios"));
        let mut chord = Self::command(key);
        chord.modifiers.shift = !apple;
        chord
    }

    /// Adds Shift to the chord.
    #[must_use]
    pub const fn shift(mut self) -> Self {
        self.modifiers.shift = true;
        self
    }

    /// Adds Alt to the chord.
    #[must_use]
    pub const fn alt(mut self) -> Self {
        self.modifiers.alt = true;
        self
    }

    /// Adds Ctrl to the chord.
    #[must_use]
    pub const fn ctrl(mut self) -> Self {
        self.modifiers.ctrl = true;
        self
    }

    /// The chord a key press is, if `event` is one.
    pub fn of(event: &WindowEvent) -> Option<Self> {
        match *event {
            WindowEvent::KeyInput {
                key,
                pressed: true,
                modifiers,
            } => Some(Self { key, modifiers }),
            _ => None,
        }
    }

    /// Whether a focused text field uses this chord itself.
    pub fn edits_text(self) -> bool {
        let m = self.modifiers;
        let navigates = matches!(
            self.key,
            KeyCode::Left
                | KeyCode::Right
                | KeyCode::Up
                | KeyCode::Down
                | KeyCode::Home
                | KeyCode::End
                | KeyCode::PageUp
                | KeyCode::PageDown
                | KeyCode::Backspace
                | KeyCode::Delete
                | KeyCode::Enter
                | KeyCode::Space
        );
        if navigates {
            return true;
        }
        if !(m.ctrl || m.alt || m.meta) {
            return !matches!(
                self.key,
                KeyCode::Escape
                    | KeyCode::Tab
                    | KeyCode::F1
                    | KeyCode::F2
                    | KeyCode::F3
                    | KeyCode::F4
                    | KeyCode::F5
                    | KeyCode::F6
                    | KeyCode::F7
                    | KeyCode::F8
                    | KeyCode::F9
                    | KeyCode::F10
                    | KeyCode::F11
                    | KeyCode::F12
            );
        }
        m.command()
            && !m.alt
            && matches!(
                self.key,
                KeyCode::A | KeyCode::C | KeyCode::V | KeyCode::X | KeyCode::Y | KeyCode::Z
            )
    }

    /// How the platform writes the chord: `⇧⌘S` on Apple systems, `Ctrl+Shift+S` elsewhere.
    pub fn label(self) -> String {
        let m = self.modifiers;
        let mut out = String::new();
        if cfg!(any(target_os = "macos", target_os = "ios")) {
            for (held, sign) in [(m.ctrl, '⌃'), (m.alt, '⌥'), (m.shift, '⇧'), (m.meta, '⌘')]
            {
                if held {
                    out.push(sign);
                }
            }
        } else {
            let meta = if cfg!(windows) { "Win" } else { "Super" };
            for (held, name) in [
                (m.ctrl, "Ctrl"),
                (m.alt, "Alt"),
                (m.shift, "Shift"),
                (m.meta, meta),
            ] {
                if held {
                    out.push_str(name);
                    out.push('+');
                }
            }
        }
        out.push_str(key_name(self.key));
        out
    }
}

fn key_name(key: KeyCode) -> &'static str {
    const LETTERS: [&str; 26] = [
        "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R",
        "S", "T", "U", "V", "W", "X", "Y", "Z",
    ];
    let apple = cfg!(any(target_os = "macos", target_os = "ios"));
    match key {
        KeyCode::Key0 => "0",
        KeyCode::Key1 => "1",
        KeyCode::Key2 => "2",
        KeyCode::Key3 => "3",
        KeyCode::Key4 => "4",
        KeyCode::Key5 => "5",
        KeyCode::Key6 => "6",
        KeyCode::Key7 => "7",
        KeyCode::Key8 => "8",
        KeyCode::Key9 => "9",
        KeyCode::Space => "Space",
        KeyCode::Enter if apple => "↩",
        KeyCode::Enter => "Enter",
        KeyCode::Escape if apple => "⎋",
        KeyCode::Escape => "Esc",
        KeyCode::Tab => "Tab",
        KeyCode::Backspace if apple => "⌫",
        KeyCode::Backspace => "Backspace",
        KeyCode::Delete if apple => "⌦",
        KeyCode::Delete => "Del",
        KeyCode::Insert => "Ins",
        KeyCode::Home => "Home",
        KeyCode::End => "End",
        KeyCode::PageUp => "PgUp",
        KeyCode::PageDown => "PgDn",
        KeyCode::Up => "↑",
        KeyCode::Down => "↓",
        KeyCode::Left => "←",
        KeyCode::Right => "→",
        KeyCode::F1 => "F1",
        KeyCode::F2 => "F2",
        KeyCode::F3 => "F3",
        KeyCode::F4 => "F4",
        KeyCode::F5 => "F5",
        KeyCode::F6 => "F6",
        KeyCode::F7 => "F7",
        KeyCode::F8 => "F8",
        KeyCode::F9 => "F9",
        KeyCode::F10 => "F10",
        KeyCode::F11 => "F11",
        KeyCode::F12 => "F12",
        KeyCode::Minus => "-",
        KeyCode::Equals => "=",
        KeyCode::LeftBracket => "[",
        KeyCode::RightBracket => "]",
        KeyCode::Backslash => "\\",
        KeyCode::Semicolon => ";",
        KeyCode::Apostrophe => "'",
        KeyCode::Grave => "`",
        KeyCode::Comma => ",",
        KeyCode::Period => ".",
        KeyCode::Slash => "/",
        KeyCode::CapsLock => "Caps Lock",
        KeyCode::Shift | KeyCode::Control | KeyCode::Alt | KeyCode::Meta | KeyCode::Unknown(_) => {
            ""
        }
        letter => letter_index(letter).map_or("", |i| LETTERS[i]),
    }
}

fn letter_index(key: KeyCode) -> Option<usize> {
    const ORDER: [KeyCode; 26] = [
        KeyCode::A,
        KeyCode::B,
        KeyCode::C,
        KeyCode::D,
        KeyCode::E,
        KeyCode::F,
        KeyCode::G,
        KeyCode::H,
        KeyCode::I,
        KeyCode::J,
        KeyCode::K,
        KeyCode::L,
        KeyCode::M,
        KeyCode::N,
        KeyCode::O,
        KeyCode::P,
        KeyCode::Q,
        KeyCode::R,
        KeyCode::S,
        KeyCode::T,
        KeyCode::U,
        KeyCode::V,
        KeyCode::W,
        KeyCode::X,
        KeyCode::Y,
        KeyCode::Z,
    ];
    ORDER.iter().position(|k| *k == key)
}

impl Chord {
    /// How a sequence reads: `Ctrl+K Ctrl+C`.
    pub fn sequence_label(chords: &[Self]) -> String {
        let mut out = String::new();
        for chord in chords {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&chord.label());
        }
        out
    }
}

/// A named part of the app a binding is limited to, such as a file tree or an editor. The app
/// tells [`Keymap::dispatch`] which scopes the keyboard is in, most specific first;
/// [`crate::ui::UiState::focus_scopes`] has the ones a focused widget declared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Scope(pub &'static str);

/// What a key press did to a [`Keymap`].
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Dispatch<'a, A> {
    /// The press completed a binding.
    Action(&'a A),
    /// The press began or continued a sequence; wait for the next chord. See
    /// [`Keymap::pending`].
    Pending,
    /// Escape ended a pending sequence.
    Cancelled,
    /// Nothing is bound to it.
    Unhandled,
}

#[derive(Clone, Debug)]
struct Binding<A> {
    scope: Option<Scope>,
    chords: Vec<Chord>,
    action: A,
}

impl<A> Binding<A> {
    fn is_global_chord(&self) -> bool {
        self.scope.is_none() && self.chords.len() == 1
    }
}

#[derive(Clone, Debug)]
struct Pending {
    chords: Vec<Chord>,
    scopes: Vec<Scope>,
    since: Option<Instant>,
}

/// Chords bound to the app's actions, alone or as sequences, globally or in a [`Scope`].
///
/// On Windows a native menu bar takes Alt+letter for its mnemonics, so those chords may never
/// reach the app.
#[derive(Clone, Debug)]
pub struct Keymap<A> {
    bindings: Vec<Binding<A>>,
    pending: Pending,
    timeout: Duration,
}

// The usual chords, so every app starts the same.
impl Chord {
    /// Select all.
    pub const SELECT_ALL: Self = Self::command(KeyCode::A);
    /// Select nothing.
    pub const DESELECT: Self = Self::command(KeyCode::A).shift();
    /// Duplicate.
    pub const DUPLICATE: Self = Self::command(KeyCode::D);
    /// Delete.
    pub const DELETE: Self = Self::key(KeyCode::Delete);
    /// Group.
    pub const GROUP: Self = Self::command(KeyCode::G);
    /// Ungroup.
    pub const UNGROUP: Self = Self::command(KeyCode::G).shift();
    /// Undo.
    pub const UNDO: Self = Self::command(KeyCode::Z);
    /// Redo.
    pub const REDO: Self = Self::command(KeyCode::Z).shift();
    /// Zoom in.
    pub const ZOOM_IN: Self = Self::command(KeyCode::Equals);
    /// Zoom out.
    pub const ZOOM_OUT: Self = Self::command(KeyCode::Minus);
    /// Fit on screen.
    pub const FIT: Self = Self::command(KeyCode::Key0);
    /// Actual size.
    pub const ACTUAL_SIZE: Self = Self::command(KeyCode::Key1);
}

impl<A> Default for Keymap<A> {
    fn default() -> Self {
        Self::new()
    }
}

impl<A> Keymap<A> {
    /// Creates an empty keymap.
    pub const fn new() -> Self {
        Self {
            bindings: Vec::new(),
            pending: Pending {
                chords: Vec::new(),
                scopes: Vec::new(),
                since: None,
            },
            timeout: Duration::from_millis(1500),
        }
    }

    /// Binds `chord` to `action` in `scope` only. In that scope it wins over a global binding of
    /// the same chord, and it may take chords a focused text field edits with.
    pub fn bind_in(&mut self, scope: Scope, chord: Chord, action: A) -> &mut Self {
        self.put(Some(scope), vec![chord], action);
        self
    }

    /// Binds a sequence of chords, such as Ctrl+K then Ctrl+C, to `action`. A native menu cannot
    /// run a sequence, so it only shows its label.
    pub fn bind_sequence(&mut self, chords: &[Chord], action: A) -> &mut Self {
        self.put(None, chords.to_vec(), action);
        self
    }

    /// Binds a sequence of chords to `action` in `scope` only.
    pub fn bind_sequence_in(&mut self, scope: Scope, chords: &[Chord], action: A) -> &mut Self {
        self.put(Some(scope), chords.to_vec(), action);
        self
    }

    fn put(&mut self, scope: Option<Scope>, chords: Vec<Chord>, action: A) -> Option<A> {
        if chords.is_empty() {
            return Some(action);
        }
        match self
            .bindings
            .iter_mut()
            .find(|b| b.scope == scope && b.chords == chords)
        {
            Some(slot) => Some(mem::replace(&mut slot.action, action)),
            None => {
                self.bindings.push(Binding {
                    scope,
                    chords,
                    action,
                });
                None
            }
        }
    }

    /// How long a half-typed sequence waits for its next chord.
    pub const fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Sets how long a half-typed sequence waits for its next chord; 1.5 seconds at first.
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    /// The chords of the sequence waiting for its next one, empty when none is.
    pub fn pending(&self) -> &[Chord] {
        &self.pending.chords
    }

    /// Drops a half-typed sequence.
    pub fn cancel_pending(&mut self) {
        self.pending.chords.clear();
        self.pending.scopes.clear();
        self.pending.since = None;
    }

    /// Drops a half-typed sequence that has waited past the timeout at `now`. Whether it did,
    /// for an app that clears its "Ctrl+K…" hint.
    pub fn expire(&mut self, now: Instant) -> bool {
        let late = self
            .pending
            .since
            .is_some_and(|since| now.saturating_duration_since(since) > self.timeout);
        if late {
            self.cancel_pending();
        }
        late
    }

    /// What a key press does, with the scopes the keyboard is in, most specific first, and
    /// whether a text field has it. See [`Self::dispatch_at`].
    pub fn dispatch(
        &mut self,
        event: &WindowEvent,
        scopes: &[Scope],
        typing: bool,
    ) -> Dispatch<'_, A> {
        self.dispatch_at(event, scopes, typing, clock::now())
    }

    /// Like [`Self::dispatch`] at a given time. A scoped binding wins over a global one, the
    /// innermost scope first. With `typing` set, global bindings leave the chords a text field
    /// edits with; scoped ones keep them. A press that starts a sequence gives
    /// [`Dispatch::Pending`]. The next press completes it, or ends it and looks up on its own;
    /// so do a change of `scopes` and the timeout, and Escape ends it alone. Pressing only a
    /// modifier changes nothing.
    pub fn dispatch_at(
        &mut self,
        event: &WindowEvent,
        scopes: &[Scope],
        typing: bool,
        now: Instant,
    ) -> Dispatch<'_, A> {
        let Some(chord) = Chord::of(event) else {
            return Dispatch::Unhandled;
        };
        if matches!(
            chord.key,
            KeyCode::Shift | KeyCode::Control | KeyCode::Alt | KeyCode::Meta
        ) {
            return Dispatch::Unhandled;
        }
        self.expire(now);
        if !self.pending.chords.is_empty() && self.pending.scopes != scopes {
            self.cancel_pending();
        }
        let continuing = !self.pending.chords.is_empty();
        if continuing && chord.key == KeyCode::Escape {
            self.cancel_pending();
            return Dispatch::Cancelled;
        }
        let mut seq = mem::take(&mut self.pending.chords);
        seq.push(chord);
        let skip_global = !continuing && typing && chord.edits_text();
        let levels = scopes.iter().map(|s| Some(*s)).chain([None]);
        let mut found = None;
        for level in levels {
            if level.is_none() && skip_global {
                break;
            }
            if let Some(i) = self
                .bindings
                .iter()
                .position(|b| b.scope == level && b.chords == seq)
            {
                found = Some(Some(i));
                break;
            }
            if self.bindings.iter().any(|b| {
                b.scope == level && b.chords.len() > seq.len() && b.chords.starts_with(&seq)
            }) {
                found = Some(None);
                break;
            }
        }
        match found {
            Some(Some(i)) => {
                self.cancel_pending();
                Dispatch::Action(&self.bindings[i].action)
            }
            Some(None) => {
                self.pending = Pending {
                    chords: seq,
                    scopes: scopes.to_vec(),
                    since: Some(now),
                };
                Dispatch::Pending
            }
            None if continuing => {
                self.cancel_pending();
                self.dispatch_at(event, scopes, typing, now)
            }
            None => Dispatch::Unhandled,
        }
    }

    /// How the first global binding of `action` reads, a sequence as `Ctrl+K Ctrl+C`.
    pub fn label_for(&self, action: &A) -> Option<String>
    where
        A: PartialEq,
    {
        self.bindings
            .iter()
            .find(|b| b.scope.is_none() && b.action == *action)
            .map(|b| Chord::sequence_label(&b.chords))
    }

    /// Binds `chord` to `action`, replacing what it was bound to; debug builds warn when it was
    /// bound already. [`Self::insert`] hands the old action back, and [`Self::try_bind`] refuses
    /// a clash in every build. On Windows the menu bar takes Alt and a letter of its titles
    /// before any binding hears it.
    pub fn bind(&mut self, chord: Chord, action: A) -> &mut Self {
        if self.insert(chord, action).is_some() && cfg!(debug_assertions) {
            log::warn!("{chord:?} was bound already; the new action replaces the old one");
        }
        self
    }

    /// Binds `chord` to `action` unless it is bound already. A clash hands `action` back and leaves
    /// the binding alone, in every build; [`Self::bind`] replaces it.
    ///
    /// ```
    /// use aurea::input::keymap::{Chord, Keymap};
    ///
    /// let mut keys = Keymap::new();
    /// keys.try_bind(Chord::DELETE, "delete").expect("free chord");
    /// assert_eq!(keys.try_bind(Chord::DELETE, "remove").err(), Some("remove"));
    /// assert_eq!(keys.action(Chord::DELETE), Some(&"delete"));
    /// ```
    ///
    /// # Errors
    ///
    /// `action`, when `chord` is bound already.
    pub fn try_bind(&mut self, chord: Chord, action: A) -> Result<&mut Self, A> {
        if self.action(chord).is_some() {
            return Err(action);
        }
        self.put(None, vec![chord], action);
        Ok(self)
    }

    /// Binds `chord` to `action`, returning what it was bound to before.
    pub fn insert(&mut self, chord: Chord, action: A) -> Option<A> {
        self.put(None, vec![chord], action)
    }

    /// Drops what `chord` was bound to.
    pub fn unbind(&mut self, chord: Chord) {
        self.bindings
            .retain(|b| !(b.is_global_chord() && b.chords[0] == chord));
    }

    /// The action a global single-chord binding gives a key press, for a keymap with no scopes or
    /// sequences; [`Self::dispatch`] does all of them. With `typing` set, a focused text field has
    /// the keys it edits with, so those give `None`.
    pub fn resolve(&self, event: &WindowEvent, typing: bool) -> Option<&A> {
        let chord = Chord::of(event)?;
        if typing && chord.edits_text() {
            return None;
        }
        self.action(chord)
    }

    /// What `chord` alone is bound to, globally.
    pub fn action(&self, chord: Chord) -> Option<&A> {
        self.bindings
            .iter()
            .find(|b| b.is_global_chord() && b.chords[0] == chord)
            .map(|b| &b.action)
    }

    /// Every action's first chord, as [`Self::chord_for`] finds it, for looking up many at once.
    pub fn chord_index(&self) -> HashMap<&A, Chord>
    where
        A: Eq + Hash,
    {
        let mut index = HashMap::with_capacity(self.bindings.len());
        for (chord, action) in self.iter() {
            index.entry(action).or_insert(chord);
        }
        index
    }

    /// The first chord bound to `action`. This walks the map; a menu asking for many rows wants
    /// [`Self::chord_index`].
    pub fn chord_for(&self, action: &A) -> Option<Chord>
    where
        A: PartialEq,
    {
        self.iter().find(|(_, a)| *a == action).map(|(c, _)| c)
    }

    /// Iterates over the global single-chord bindings.
    pub fn iter(&self) -> impl Iterator<Item = (Chord, &A)> {
        self.bindings
            .iter()
            .filter(|b| b.is_global_chord())
            .map(|b| (b.chords[0], &b.action))
    }

    /// Keeps the chords that are not text editing reaching `window` while a child view has the
    /// keyboard. Every binding's first chord counts. A chord on [`KeyCode::Unknown`] is left out
    /// and logged.
    pub fn install(&self, window: &Window) -> AureaResult<()> {
        window.set_shortcuts(&self.window_shortcuts())
    }

    /// The first chords [`Self::install`] hands to the window.
    fn window_shortcuts(&self) -> Vec<(KeyCode, Modifiers)> {
        self.bindings
            .iter()
            .map(|b| b.chords[0])
            .filter(|c| !c.edits_text())
            .filter(|c| {
                let known = c.key.to_raw().is_some();
                if !known {
                    log::warn!(
                        "Keymap::install: left out {:?}, which has no native code",
                        c.key
                    );
                }
                known
            })
            .map(|c| (c.key, c.modifiers))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_leaves_out_only_the_keys_without_a_native_code() {
        let mut map = Keymap::new();
        map.bind(Chord::key(KeyCode::Unknown(900)), "odd");
        map.bind(Chord::key(KeyCode::F5), "reload");
        assert_eq!(
            map.window_shortcuts(),
            [(KeyCode::F5, Modifiers::default())]
        );
    }

    #[test]
    fn the_chord_index_agrees_with_chord_for() {
        let mut map = Keymap::new();
        map.bind(Chord::UNDO, "undo");
        map.bind(Chord::REDO, "redo");
        map.bind(Chord::key(KeyCode::F2), "undo");
        let index = map.chord_index();
        assert_eq!(index.len(), 2);
        for action in ["undo", "redo"] {
            assert_eq!(index.get(&action).copied(), map.chord_for(&action));
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Act {
        Save,
        Undo,
        Brush,
    }

    fn press(chord: Chord) -> WindowEvent {
        WindowEvent::KeyInput {
            key: chord.key,
            pressed: true,
            modifiers: chord.modifiers,
        }
    }

    fn keymap() -> Keymap<Act> {
        let mut map = Keymap::new();
        map.bind(Chord::command(KeyCode::S), Act::Save)
            .bind(Chord::command(KeyCode::Z), Act::Undo)
            .bind(Chord::key(KeyCode::B), Act::Brush);
        map
    }

    #[test]
    fn presses_resolve_to_their_action() {
        let map = keymap();
        assert_eq!(
            map.resolve(&press(Chord::key(KeyCode::B)), false),
            Some(&Act::Brush)
        );
        assert_eq!(
            map.resolve(&press(Chord::command(KeyCode::S)), false),
            Some(&Act::Save)
        );
        assert_eq!(
            map.resolve(&press(Chord::command(KeyCode::S).shift()), false),
            None
        );
        let release = WindowEvent::KeyInput {
            key: KeyCode::B,
            pressed: false,
            modifiers: Modifiers::default(),
        };
        assert_eq!(map.resolve(&release, false), None);
    }

    #[test]
    fn a_text_field_keeps_its_own_keys() {
        let map = keymap();
        assert_eq!(map.resolve(&press(Chord::key(KeyCode::B)), true), None);
        assert_eq!(map.resolve(&press(Chord::command(KeyCode::Z)), true), None);
        assert_eq!(
            map.resolve(&press(Chord::command(KeyCode::S)), true),
            Some(&Act::Save)
        );
        assert!(!Chord::key(KeyCode::F5).edits_text());
        assert!(Chord::key(KeyCode::Left).alt().edits_text());
    }

    const TREE: Scope = Scope("tree");
    const EDITOR: Scope = Scope("editor");

    fn ctrl(key: KeyCode) -> Chord {
        Chord::key(key).ctrl()
    }

    fn scoped() -> Keymap<&'static str> {
        let mut map = Keymap::new();
        map.bind(Chord::DELETE, "delete text")
            .bind_in(TREE, Chord::DELETE, "delete item")
            .bind_sequence(&[ctrl(KeyCode::K), ctrl(KeyCode::C)], "comment")
            .bind_in(EDITOR, ctrl(KeyCode::Z), "editor undo");
        map
    }

    fn act<'a>(
        map: &'a mut Keymap<&'static str>,
        chord: Chord,
        scopes: &[Scope],
    ) -> Option<&'a str> {
        match map.dispatch(&press(chord), scopes, false) {
            Dispatch::Action(a) => Some(*a),
            _ => None,
        }
    }

    #[test]
    fn a_scoped_binding_wins_in_its_scope_only() {
        let mut map = scoped();
        assert_eq!(act(&mut map, Chord::DELETE, &[TREE]), Some("delete item"));
        assert_eq!(
            act(&mut map, Chord::DELETE, &[EDITOR, TREE]),
            Some("delete item")
        );
        assert_eq!(act(&mut map, Chord::DELETE, &[EDITOR]), Some("delete text"));
        assert_eq!(act(&mut map, Chord::DELETE, &[]), Some("delete text"));
    }

    #[test]
    fn a_sequence_completes_and_waits_between() {
        let mut map = scoped();
        let now = Instant::now();
        let first = press(ctrl(KeyCode::K));
        assert_eq!(map.dispatch_at(&first, &[], false, now), Dispatch::Pending);
        assert_eq!(map.pending(), [ctrl(KeyCode::K)]);
        let shift = press(Chord::key(KeyCode::Control));
        assert_eq!(
            map.dispatch_at(&shift, &[], false, now),
            Dispatch::Unhandled
        );
        assert_eq!(map.pending().len(), 1, "a modifier alone changes nothing");
        let second = press(ctrl(KeyCode::C));
        assert_eq!(
            map.dispatch_at(&second, &[], false, now),
            Dispatch::Action(&"comment")
        );
        assert!(map.pending().is_empty());
    }

    #[test]
    fn a_wrong_chord_ends_a_sequence_and_is_looked_up() {
        let mut map = scoped();
        let now = Instant::now();
        map.dispatch_at(&press(ctrl(KeyCode::K)), &[], false, now);
        assert_eq!(
            map.dispatch_at(&press(Chord::DELETE), &[], false, now),
            Dispatch::Action(&"delete text")
        );
        assert!(map.pending().is_empty());
        map.dispatch_at(&press(ctrl(KeyCode::K)), &[], false, now);
        assert_eq!(
            map.dispatch_at(&press(Chord::key(KeyCode::Q)), &[], false, now),
            Dispatch::Unhandled
        );
        assert!(map.pending().is_empty());
    }

    #[test]
    fn a_sequence_ends_on_a_scope_change_escape_and_timeout() {
        let mut map = scoped();
        let now = Instant::now();
        let start = press(ctrl(KeyCode::K));
        let end = press(ctrl(KeyCode::C));
        map.dispatch_at(&start, &[TREE], false, now);
        assert_eq!(
            map.dispatch_at(&end, &[EDITOR], false, now),
            Dispatch::Unhandled
        );
        assert!(map.pending().is_empty());

        map.dispatch_at(&start, &[], false, now);
        let esc = press(Chord::key(KeyCode::Escape));
        assert_eq!(map.dispatch_at(&esc, &[], false, now), Dispatch::Cancelled);
        assert_eq!(map.dispatch_at(&end, &[], false, now), Dispatch::Unhandled);

        map.dispatch_at(&start, &[], false, now);
        let late = now + map.timeout() + Duration::from_millis(1);
        assert_eq!(map.dispatch_at(&end, &[], false, late), Dispatch::Unhandled);
        map.dispatch_at(&start, &[], false, now);
        assert!(map.expire(late));
        assert!(map.pending().is_empty());
    }

    #[test]
    fn a_text_field_keeps_delete_from_global_bindings_only() {
        let mut map = scoped();
        let event = press(Chord::DELETE);
        assert_eq!(map.dispatch(&event, &[EDITOR], true), Dispatch::Unhandled);
        assert_eq!(
            map.dispatch(&event, &[TREE], true),
            Dispatch::Action(&"delete item")
        );
        let undo = press(ctrl(KeyCode::Z));
        assert_eq!(
            map.dispatch(&undo, &[EDITOR], true),
            Dispatch::Action(&"editor undo")
        );
    }

    #[test]
    fn a_sequence_reads_with_spaces() {
        let map = scoped();
        let chords = [ctrl(KeyCode::K), ctrl(KeyCode::C)];
        let label = Chord::sequence_label(&chords);
        assert_eq!(
            label,
            format!("{} {}", chords[0].label(), chords[1].label())
        );
        assert_eq!(map.label_for(&"comment"), Some(label));
        assert_eq!(map.chord_for(&"comment"), None);
    }

    #[test]
    fn binding_again_replaces() {
        let mut map = keymap();
        assert_eq!(
            map.insert(Chord::key(KeyCode::B), Act::Save),
            Some(Act::Brush)
        );
        assert_eq!(map.iter().count(), 3);
        assert_eq!(map.chord_for(&Act::Save), Some(Chord::command(KeyCode::S)));
        assert_eq!(map.chord_for(&Act::Brush), None);
        assert_eq!(map.insert(Chord::key(KeyCode::Q), Act::Brush), None);
        assert_eq!(map.chord_for(&Act::Brush), Some(Chord::key(KeyCode::Q)));
        map.unbind(Chord::command(KeyCode::S));
        assert_eq!(map.chord_for(&Act::Save), Some(Chord::key(KeyCode::B)));
        map.unbind(Chord::key(KeyCode::B));
        assert_eq!(map.chord_for(&Act::Save), None);
    }

    #[test]
    fn a_clash_is_caught_in_every_build() {
        let mut map = Keymap::new();
        map.try_bind(Chord::command(KeyCode::S), Act::Save)
            .and_then(|map| map.try_bind(Chord::key(KeyCode::B), Act::Brush))
            .expect("free chords bind");
        assert_eq!(
            map.try_bind(Chord::command(KeyCode::S), Act::Undo).err(),
            Some(Act::Undo)
        );
        assert_eq!(map.action(Chord::command(KeyCode::S)), Some(&Act::Save));
        assert_eq!(map.iter().count(), 2);
    }
}
