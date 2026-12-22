//! Menu and tray commands read as values: [`MenuEntry`] names one, [`picked`] says it was chosen.

use std::cell::RefCell;
use std::collections::VecDeque;

use super::MenuShortcut;
#[cfg(all(any(target_os = "ios", target_os = "android"), feature = "ui-core"))]
use crate::app::redraw;
#[cfg(all(
    not(any(target_os = "ios", target_os = "android")),
    feature = "ui-core"
))]
use crate::app::redraw_here;
use crate::input::keymap::Chord;
use crate::window::WindowId;

#[cfg(all(not(target_os = "android"), feature = "ui-core"))]
use crate::app;

thread_local! {
    static PICKED: RefCell<VecDeque<u32>> = const { RefCell::new(VecDeque::new()) };
}

/// The command of the next [`MenuEntry`] picked from a menu or a tray icon, oldest first; `None`
/// when there is no more. Read it on the UI thread: a pick asks for a frame.
///
/// This is for a program that drives its own windows. An [`App`](crate::app::App) gets its picks
/// in [`App::command`](crate::app::App::command), and none are left here.
///
/// ```rust,no_run
/// use aurea::menu::{self, MenuEntry};
///
/// const SAVE: u32 = 1;
///
/// # fn main() -> aurea::AureaResult<()> {
/// let mut window = aurea::Window::new("Notes", (640, 480))?;
/// let mut file = window.create_menu_bar()?.add_submenu("File")?;
/// file.add(MenuEntry::new("Save", SAVE))?;
/// window.show();
/// loop {
///     window.wait_events(None);
///     while let Some(command) = menu::picked() {
///         if command == SAVE {
///             println!("save");
///         }
///     }
/// }
/// # }
/// ```
pub fn picked() -> Option<u32> {
    PICKED.with_borrow_mut(VecDeque::pop_front)
}

/// Hands a pick from the bar of `window`, or from a tray, to an app, else keeps it for
/// [`picked`].
pub(crate) fn pick(command: u32, window: Option<WindowId>) {
    #[cfg(all(not(target_os = "android"), feature = "ui-core"))]
    if app::command(command, window) {
        return;
    }
    #[cfg(any(target_os = "android", not(feature = "ui-core")))]
    let _ = window;
    PICKED.with_borrow_mut(|picked| picked.push_back(command));
    wake_app();
}

/// Has an app draw, so it reads the pick.
pub(super) fn wake_app() {
    // a menu answers on the UI thread
    #[cfg(all(
        not(any(target_os = "ios", target_os = "android")),
        feature = "ui-core"
    ))]
    redraw_here();
    #[cfg(all(any(target_os = "ios", target_os = "android"), feature = "ui-core"))]
    redraw();
}

/// An item to add to a menu or tray with [`SubMenu::add`](super::SubMenu::add): its title and the
/// command it sends to [`App::command`](crate::app::App::command) or [`picked`]. The command is
/// the app's own number, not [`MenuItem::id`](super::MenuItem::id).
///
/// ```
/// use aurea::menu::{MenuEntry, MenuShortcut, ShortcutKey};
///
/// let save = MenuEntry::new("Save", 1)
///     .shortcut(MenuShortcut::new(ShortcutKey::Char('s')).primary());
/// let grid = MenuEntry::new("Grid", 2).checked(true);
/// ```
#[derive(Clone, Debug)]
#[must_use]
pub struct MenuEntry {
    pub(crate) title: String,
    pub(crate) command: u32,
    pub(super) shortcut: Option<MenuShortcut>,
    pub(super) sequence: Option<String>,
    /// The tick, and whether it is one of a radio set.
    pub(super) check: Option<(bool, bool)>,
}

impl MenuEntry {
    /// An item called `title` that sends `command` when chosen.
    pub fn new(title: &str, command: u32) -> Self {
        Self {
            title: title.to_owned(),
            command,
            shortcut: None,
            sequence: None,
            check: None,
        }
    }

    /// Shows `shortcut` and lets it choose the item.
    pub fn shortcut(mut self, shortcut: MenuShortcut) -> Self {
        self.shortcut = Some(shortcut);
        self
    }

    /// The shortcut for a keymap chord, so the menu and the keys agree.
    pub fn chord(mut self, chord: Chord) -> Self {
        self.shortcut = MenuShortcut::from_chord(chord);
        self
    }

    /// Text such as `Ctrl+K Ctrl+S` where a shortcut goes. It only labels, as
    /// [`MenuItem::set_sequence`](super::MenuItem::set_sequence).
    pub fn sequence(mut self, sequence: &str) -> Self {
        self.sequence = Some(sequence.to_owned());
        self
    }

    /// Gives it a check mark, `checked` to start with.
    pub fn checked(mut self, checked: bool) -> Self {
        self.check = Some((checked, false));
        self
    }

    /// Like [`checked`](Self::checked), marked as one choice of several.
    pub fn radio(mut self, checked: bool) -> Self {
        self.check = Some((checked, true));
        self
    }

    /// Whether it is a title and a command alone, which is all a tray's menu shows.
    #[cfg(feature = "tray")]
    pub(crate) fn is_plain(&self) -> bool {
        self.shortcut.is_none() && self.sequence.is_none() && self.check.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_are_read_once_in_order() {
        pick(7, None);
        pick(3, None);
        assert_eq!((picked(), picked(), picked()), (Some(7), Some(3), None));
    }
}
