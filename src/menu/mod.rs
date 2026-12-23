//! Native menu bars and submenus for a window, with items that run callbacks, take shortcuts and
//! show ticks or badges. [`crate::Window::create_menu_bar`] makes the bar. iOS and Android have
//! no native bar; `MenuSpec` (with `ui-core`) draws the same tree as an in-app popup there.
//!
//! ```rust,no_run
//! use aurea::menu::{MenuShortcut, ShortcutKey};
//!
//! # fn main() -> aurea::AureaResult<()> {
//! let mut window = aurea::Window::new("Notes", (640, 480))?;
//! let mut file = window.create_menu_bar()?.add_submenu("File")?;
//! let save = MenuShortcut::new(ShortcutKey::Char('S')).primary();
//! file.add_item_with_shortcut("Save", save, || println!("save"))?;
//! window.show();
//! window.run()
//! # }
//! ```

mod pick;
// The menu tree also draws an in-app popup, a `ui` widget, so it needs `ui-core` too.
#[cfg(feature = "ui-core")]
mod spec;

#[cfg(feature = "tray")]
pub(crate) use pick::pick;
pub use pick::{MenuEntry, picked};
#[cfg(feature = "ui-core")]
pub use spec::{MenuPicks, MenuPopup, MenuRow, MenuSpec, NativeMenus};

// The native calls come from `on`, or from `off` without `menu`: same names, and no menu is made.
#[cfg(not(feature = "menu"))]
mod off;
#[cfg(feature = "menu")]
mod on;

use crate::ffi::c_title;
use crate::registry::menu::{next_menu_item_id, register_menu_callback, unregister_menu_callback};
use crate::render::{Color, Image};
use crate::window::WindowId;
use crate::{AureaError, AureaResult};
#[cfg(not(feature = "menu"))]
use off::*;
#[cfg(feature = "menu")]
use on::*;
use std::cell::{Cell, RefCell};
use std::os::raw::c_int;
use std::os::raw::c_void;
use std::ptr;
use std::rc::{Rc, Weak};

#[cfg(test)]
thread_local! {
    /// Makes `insert_item` see the platform refuse its move.
    static FAIL_MOVE: Cell<bool> = const { Cell::new(false) };
}

use crate::input::keymap::Chord;
use crate::window::KeyCode;

use log::debug;

/// A keyboard shortcut key for menu items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShortcutKey {
    /// A character key.
    Char(char),
    /// A function key, by number.
    F(u8),
    /// The Enter key.
    Enter,
    /// The Tab key.
    Tab,
    /// The Escape key.
    Escape,
    /// The Space bar.
    Space,
    /// The Backspace key.
    Backspace,
    /// The Delete key.
    Delete,
    /// The Insert key.
    Insert,
    /// The Home key.
    Home,
    /// The End key.
    End,
    /// The Page Up key.
    PageUp,
    /// The Page Down key.
    PageDown,
    /// The up arrow.
    Up,
    /// The down arrow.
    Down,
    /// The left arrow.
    Left,
    /// The right arrow.
    Right,
}

/// A portable menu shortcut description.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuShortcut {
    key: ShortcutKey,
    primary: bool,
    shift: bool,
    alt: bool,
    ctrl: bool,
    meta: bool,
}

impl MenuShortcut {
    /// Starts a shortcut on the given key, with no modifiers.
    pub fn new(key: ShortcutKey) -> Self {
        Self {
            key,
            primary: false,
            shift: false,
            alt: false,
            ctrl: false,
            meta: false,
        }
    }

    /// Adds the primary modifier: Cmd on macOS, Ctrl elsewhere.
    pub fn primary(mut self) -> Self {
        self.primary = true;
        self
    }

    /// Adds the Shift modifier.
    pub fn shift(mut self) -> Self {
        self.shift = true;
        self
    }

    /// Adds the Alt modifier.
    pub fn alt(mut self) -> Self {
        self.alt = true;
        self
    }

    /// Adds the Ctrl modifier.
    pub fn ctrl(mut self) -> Self {
        self.ctrl = true;
        self
    }

    /// Adds the Meta modifier.
    pub fn meta(mut self) -> Self {
        self.meta = true;
        self
    }

    fn encode_for_platform(self) -> String {
        let mut parts: Vec<String> = Vec::new();

        if self.primary {
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            {
                parts.push("Cmd".to_string());
            }
            #[cfg(not(any(target_os = "macos", target_os = "ios")))]
            {
                parts.push("Ctrl".to_string());
            }
        }

        let apple = cfg!(any(target_os = "macos", target_os = "ios"));
        // off Apple the primary modifier already is Ctrl
        if self.ctrl && (apple || !self.primary) {
            parts.push(if apple { "Control" } else { "Ctrl" }.to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.meta {
            parts.push("Meta".to_string());
        }

        let key = match self.key {
            ShortcutKey::Char(c) => c.to_ascii_uppercase().to_string(),
            ShortcutKey::F(n) => format!("F{}", n),
            ShortcutKey::Enter => "Enter".to_string(),
            ShortcutKey::Tab => "Tab".to_string(),
            ShortcutKey::Escape => "Escape".to_string(),
            ShortcutKey::Space => "Space".to_string(),
            ShortcutKey::Backspace => "Backspace".to_string(),
            ShortcutKey::Delete => "Delete".to_string(),
            ShortcutKey::Insert => "Insert".to_string(),
            ShortcutKey::Home => "Home".to_string(),
            ShortcutKey::End => "End".to_string(),
            ShortcutKey::PageUp => "PageUp".to_string(),
            ShortcutKey::PageDown => "PageDown".to_string(),
            ShortcutKey::Up => "Up".to_string(),
            ShortcutKey::Down => "Down".to_string(),
            ShortcutKey::Left => "Left".to_string(),
            ShortcutKey::Right => "Right".to_string(),
        };
        parts.push(key);

        parts.join("+")
    }
}

impl MenuShortcut {
    /// The shortcut a keymap chord stands for, so a menu shows what the keymap does.
    ///
    /// ```
    /// use aurea::input::keymap::Chord;
    /// use aurea::menu::{MenuShortcut, ShortcutKey};
    /// use aurea::KeyCode;
    ///
    /// let save_as = MenuShortcut::from_chord(Chord::command(KeyCode::S).shift());
    /// assert_eq!(save_as, Some(MenuShortcut::new(ShortcutKey::Char('S')).primary().shift()));
    /// ```
    pub fn from_chord(chord: Chord) -> Option<Self> {
        let key = shortcut_key(chord.key)?;
        let m = chord.modifiers;
        let mut shortcut = Self::new(key);
        let apple = cfg!(any(target_os = "macos", target_os = "ios"));
        let (primary, other) = if apple {
            (m.meta, m.ctrl)
        } else {
            (m.ctrl, m.meta)
        };
        shortcut.primary = primary;
        shortcut.shift = m.shift;
        shortcut.alt = m.alt;
        if apple {
            shortcut.ctrl = other;
        } else {
            shortcut.meta = other;
        }
        Some(shortcut)
    }
}

fn shortcut_key(key: KeyCode) -> Option<ShortcutKey> {
    if let Some(code @ 0..=25) = key.to_raw() {
        return char::from_u32(u32::from('A') + code).map(ShortcutKey::Char);
    }
    let digits = [
        KeyCode::Key0,
        KeyCode::Key1,
        KeyCode::Key2,
        KeyCode::Key3,
        KeyCode::Key4,
        KeyCode::Key5,
        KeyCode::Key6,
        KeyCode::Key7,
        KeyCode::Key8,
        KeyCode::Key9,
    ];
    if let Some(n) = digits.iter().position(|&d| d == key) {
        return char::from_digit(u32::try_from(n).ok()?, 10).map(ShortcutKey::Char);
    }
    let functions = [
        KeyCode::F1,
        KeyCode::F2,
        KeyCode::F3,
        KeyCode::F4,
        KeyCode::F5,
        KeyCode::F6,
        KeyCode::F7,
        KeyCode::F8,
        KeyCode::F9,
        KeyCode::F10,
        KeyCode::F11,
        KeyCode::F12,
    ];
    if let Some(n) = functions.iter().position(|&f| f == key) {
        return u8::try_from(n + 1).ok().map(ShortcutKey::F);
    }
    Some(match key {
        KeyCode::Enter => ShortcutKey::Enter,
        KeyCode::Tab => ShortcutKey::Tab,
        KeyCode::Escape => ShortcutKey::Escape,
        KeyCode::Space => ShortcutKey::Space,
        KeyCode::Backspace => ShortcutKey::Backspace,
        KeyCode::Delete => ShortcutKey::Delete,
        KeyCode::Insert => ShortcutKey::Insert,
        KeyCode::Home => ShortcutKey::Home,
        KeyCode::End => ShortcutKey::End,
        KeyCode::PageUp => ShortcutKey::PageUp,
        KeyCode::PageDown => ShortcutKey::PageDown,
        KeyCode::Up => ShortcutKey::Up,
        KeyCode::Down => ShortcutKey::Down,
        KeyCode::Left => ShortcutKey::Left,
        KeyCode::Right => ShortcutKey::Right,
        KeyCode::Minus => ShortcutKey::Char('-'),
        KeyCode::Equals => ShortcutKey::Char('='),
        KeyCode::LeftBracket => ShortcutKey::Char('['),
        KeyCode::RightBracket => ShortcutKey::Char(']'),
        KeyCode::Backslash => ShortcutKey::Char('\\'),
        KeyCode::Semicolon => ShortcutKey::Char(';'),
        KeyCode::Apostrophe => ShortcutKey::Char('\''),
        KeyCode::Grave => ShortcutKey::Char('`'),
        KeyCode::Comma => ShortcutKey::Char(','),
        KeyCode::Period => ShortcutKey::Char('.'),
        KeyCode::Slash => ShortcutKey::Char('/'),
        _ => return None,
    })
}

/// What a native row shows beside its text: an image or a colour in front, and a badge after.
/// An image is scaled to fit the menu's icon size. iOS and Android have no native menu bar, so
/// they show neither.
#[derive(Clone, Copy, Debug, Default)]
pub struct MenuAdornment<'a> {
    leading: Leading<'a>,
    badge: Option<&'a str>,
}

/// The mark in front of a native row.
#[derive(Clone, Copy, Debug, Default)]
enum Leading<'a> {
    #[default]
    None,
    Image(&'a Image),
    Swatch(Color),
}

impl<'a> MenuAdornment<'a> {
    /// Nothing extra: plain text.
    pub const NONE: Self = Self {
        leading: Leading::None,
        badge: None,
    };

    /// An RGBA image in front. Replaces a swatch.
    #[must_use]
    pub const fn image(mut self, image: &'a Image) -> Self {
        self.leading = Leading::Image(image);
        self
    }

    /// A filled square of `color` in front. Replaces an image.
    #[must_use]
    pub const fn swatch(mut self, color: Color) -> Self {
        self.leading = Leading::Swatch(color);
        self
    }

    /// A badge after the text, such as a count.
    #[must_use]
    pub const fn badge(mut self, text: &'a str) -> Self {
        self.badge = Some(text);
        self
    }

    fn is_plain(&self) -> bool {
        matches!(self.leading, Leading::None) && self.badge.is_none()
    }
}

/// The size and RGBA bytes of `image`, which must hold every pixel it says it has.
fn image_pixels(image: &Image) -> AureaResult<(u32, u32, &[u8])> {
    let rgba: &[u8] = image.data.shared_bytes();
    let count = u64::from(image.width)
        .checked_mul(u64::from(image.height))
        .and_then(|n| n.checked_mul(4));
    if count.and_then(|n| usize::try_from(n).ok()) != Some(rgba.len()) {
        return Err(AureaError::ElementOperationFailed);
    }
    Ok((image.width, image.height, rgba))
}

type ItemIds = Rc<RefCell<Vec<u32>>>;

#[derive(Default)]
struct Branch {
    removed: Cell<bool>,
    ids: RefCell<Vec<u32>>,
    children: RefCell<Vec<Rc<Branch>>>,
}

impl Branch {
    fn clear(&self, removed: &mut Vec<u32>) {
        removed.extend(self.ids.borrow_mut().drain(..));
        for child in self.children.borrow_mut().drain(..) {
            child.removed.set(true);
            child.clear(removed);
        }
    }
}

/// A native menu bar attached to a window.
pub struct MenuBar {
    /// The native menu bar handle.
    handle: *mut c_void,
    item_ids: ItemIds,
    /// The window it is in, so its picks reach that window's app. `None` for the iOS bar.
    owner: Option<WindowId>,
}

/// A submenu inside a menu bar.
pub struct SubMenu {
    /// The native submenu handle.
    handle: *mut c_void,
    /// The menu this one hangs in, and whether that is the bar.
    parent: *mut c_void,
    top: bool,
    item_ids: Weak<RefCell<Vec<u32>>>,
    own: Rc<Branch>,
    owner: Option<WindowId>,
}

/// One item of a submenu, to change after it is added: greyed out, checked, relabelled or removed.
#[derive(Clone)]
pub struct MenuItem {
    menu: *mut c_void,
    id: u32,
    text: Rc<RefCell<Text>>,
    item_ids: Weak<RefCell<Vec<u32>>>,
}

/// An item's title, shortcut and badge. Kept together, so a change to one keeps the others.
struct Text {
    title: String,
    shortcut: Option<MenuShortcut>,
    /// Key sequence text shown where a shortcut goes. No shortcut at the same time.
    sequence: Option<String>,
    badge: Option<String>,
}

impl Text {
    /// What follows the tab: the shortcut, or the sequence text.
    fn tab(&self) -> Option<String> {
        match (self.shortcut, &self.sequence) {
            (Some(shortcut), _) => Some(shortcut.encode_for_platform()),
            (None, sequence) => sequence.clone(),
        }
    }
}

impl MenuBar {
    /// Takes a native menu bar the caller made.
    pub(crate) fn new(handle: *mut c_void, owner: Option<WindowId>) -> Self {
        Self {
            handle,
            owner,
            item_ids: Rc::new(RefCell::new(Vec::new())),
        }
    }

    /// Adds a top-level menu called `title`, to add items to. On Windows its first letter is the
    /// Alt mnemonic unless `title` marks another with `&`.
    pub fn add_submenu(&mut self, title: &str) -> AureaResult<SubMenu> {
        let native = if cfg!(windows) {
            windows_submenu_title(title)
        } else {
            title.to_string()
        };
        let title = c_title(native)?;
        let handle = unsafe { ng_platform_create_submenu(self.handle, title.as_ptr()) };

        if handle.is_null() {
            return Err(AureaError::MenuItemAddFailed);
        }

        debug!("Added submenu '{}'", title.to_string_lossy());

        Ok(SubMenu {
            handle,
            parent: self.handle,
            top: true,
            item_ids: Rc::downgrade(&self.item_ids),
            own: Rc::default(),
            owner: self.owner,
        })
    }

    /// The native handle.
    pub fn handle(&self) -> *mut c_void {
        self.handle
    }
}

impl SubMenu {
    /// A new title for this menu, in the bar or in its parent: another language, say. Called from
    /// the thread that built the menu, like [`MenuItem::set_label`]. A top-level title on Windows
    /// gets its first letter as mnemonic unless it marks one with `&`, as in
    /// [`MenuBar::add_submenu`].
    ///
    /// # Errors
    ///
    /// [`AureaError::ElementOperationFailed`] when the menu bar is gone or the platform has no such
    /// menu title to change, and [`AureaError::InvalidTitle`] for a NUL byte in `title`.
    pub fn set_label(&self, label: &str) -> AureaResult<()> {
        self.alive()?;
        let native = if cfg!(windows) && self.top {
            windows_submenu_title(label)
        } else {
            label.to_string()
        };
        let title = c_title(native)?;
        if unsafe { ng_platform_menu_set_submenu_title(self.parent, self.handle, title.as_ptr()) }
            != 0
        {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }

    /// See [`set_label`](Self::set_label).
    #[deprecated(since = "0.2.0", note = "use `set_label`")]
    pub fn set_title(&self, title: &str) -> AureaResult<()> {
        self.set_label(title)
    }

    /// Adds a submenu inside this one, called `title`.
    pub fn add_submenu(&mut self, title: &str) -> AureaResult<SubMenu> {
        self.alive()?;
        let title = c_title(title)?;
        let handle = unsafe { ng_platform_create_submenu(self.handle, title.as_ptr()) };
        if handle.is_null() {
            return Err(AureaError::MenuItemAddFailed);
        }
        let own = Rc::new(Branch::default());
        self.own.children.borrow_mut().push(Rc::clone(&own));
        Ok(SubMenu {
            handle,
            parent: self.handle,
            top: false,
            item_ids: self.item_ids.clone(),
            own,
            owner: self.owner,
        })
    }

    /// Adds `entry`. When the person chooses it, the command goes to the window's
    /// [`App::command`](crate::app::App::command), or without an app to [`picked`]. The returned
    /// [`MenuItem`] changes it later.
    ///
    /// ```rust,no_run
    /// use aurea::menu::MenuEntry;
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let mut window = aurea::Window::new("Notes", (640, 480))?;
    /// let mut file = window.create_menu_bar()?.add_submenu("File")?;
    /// file.add(MenuEntry::new("Save", 1))?;
    /// file.add_separator()?;
    /// file.add(MenuEntry::new("Quit", 2))?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn add(&mut self, entry: MenuEntry) -> AureaResult<MenuItem> {
        let kind = entry
            .check
            .map_or(Kind::Plain, |(checked, radio)| Kind::Check {
                checked,
                radio,
            });
        let (command, owner) = (entry.command, self.owner);
        let item = self.push(&entry.title, entry.shortcut, kind, move || {
            pick::pick(command, owner);
        })?;
        if let Some(sequence) = &entry.sequence {
            item.set_sequence(Some(sequence))?;
        }
        Ok(item)
    }

    /// [`add`](Self::add) at row `index`, counting separators, or last when past the end: a
    /// dynamic list such as open recent can stay in place among other rows.
    pub fn insert(&mut self, index: usize, entry: MenuEntry) -> AureaResult<MenuItem> {
        let item = self.add(entry)?;
        self.move_last(item, index)
    }

    /// The closure form of [`add`](Self::add).
    ///
    /// ```rust,no_run
    /// # fn main() -> aurea::AureaResult<()> {
    /// let mut window = aurea::Window::new("Notes", (640, 480))?;
    /// let bar = window.create_menu_bar()?;
    /// let mut file = bar.add_submenu("File")?;
    /// file.add_item("Save", || println!("save"))?;
    /// file.add_separator()?;
    /// file.add_item("Quit", || std::process::exit(0))?;
    /// window.show();
    /// window.run()
    /// # }
    /// ```
    pub fn add_item<F>(&mut self, title: &str, callback: F) -> AureaResult<MenuItem>
    where
        F: Fn() + 'static,
    {
        self.push(title, None, Kind::Plain, callback)
    }

    /// Adds an item like [`Self::add_item`], with an image or a colour in front and a badge after.
    pub fn add_item_with_adornment<F>(
        &mut self,
        title: &str,
        adornment: MenuAdornment<'_>,
        callback: F,
    ) -> AureaResult<MenuItem>
    where
        F: Fn() + 'static,
    {
        let item = self.push(title, None, Kind::Plain, callback)?;
        item.adorn(adornment)
    }

    /// Add a clickable menu item at row `index`, counting separators, or last when past the end:
    /// a dynamic list such as open recent can stay in place among other rows.
    pub fn insert_item<F>(
        &mut self,
        index: usize,
        title: &str,
        callback: F,
    ) -> AureaResult<MenuItem>
    where
        F: Fn() + 'static,
    {
        self.insert_item_with_adornment(index, title, MenuAdornment::NONE, callback)
    }

    /// Like [`insert_item`](Self::insert_item), with an image or a colour in front and a badge
    /// after.
    pub fn insert_item_with_adornment<F>(
        &mut self,
        index: usize,
        title: &str,
        adornment: MenuAdornment<'_>,
        callback: F,
    ) -> AureaResult<MenuItem>
    where
        F: Fn() + 'static,
    {
        let item = self.push(title, None, Kind::Plain, callback)?;
        let item = item.adorn(adornment)?;
        self.move_last(item, index)
    }

    /// Add a clickable menu item with a portable keyboard shortcut.
    pub fn add_item_with_shortcut<F>(
        &mut self,
        title: &str,
        shortcut: MenuShortcut,
        callback: F,
    ) -> AureaResult<MenuItem>
    where
        F: Fn() + 'static,
    {
        self.push(title, Some(shortcut), Kind::Plain, callback)
    }

    /// Add an item showing a keymap chord, so the menu and the keys agree.
    pub fn add_item_with_chord<F>(
        &mut self,
        title: &str,
        chord: Chord,
        callback: F,
    ) -> AureaResult<MenuItem>
    where
        F: Fn() + 'static,
    {
        self.push(
            title,
            MenuShortcut::from_chord(chord),
            Kind::Plain,
            callback,
        )
    }

    /// Adds an item that shows `sequence`, such as `Ctrl+K Ctrl+S`, where a shortcut goes. The text
    /// only labels: see [`MenuItem::set_sequence`].
    pub fn add_item_with_sequence<F>(
        &mut self,
        title: &str,
        sequence: &str,
        callback: F,
    ) -> AureaResult<MenuItem>
    where
        F: Fn() + 'static,
    {
        let item = self.push(title, None, Kind::Plain, callback)?;
        item.set_sequence(Some(sequence))?;
        Ok(item)
    }

    /// Like [`Self::add_item_with_sequence`], with a check mark, `checked` to start with.
    pub fn add_check_item_with_sequence<F>(
        &mut self,
        title: &str,
        sequence: &str,
        checked: bool,
        callback: F,
    ) -> AureaResult<MenuItem>
    where
        F: Fn() + 'static,
    {
        let kind = Kind::Check {
            checked,
            radio: false,
        };
        let item = self.push(title, None, kind, callback)?;
        item.set_sequence(Some(sequence))?;
        Ok(item)
    }

    /// Add an item with a check mark, `checked` to start with.
    pub fn add_check_item<F>(
        &mut self,
        title: &str,
        checked: bool,
        callback: F,
    ) -> AureaResult<MenuItem>
    where
        F: Fn() + 'static,
    {
        self.push(
            title,
            None,
            Kind::Check {
                checked,
                radio: false,
            },
            callback,
        )
    }

    /// Like [`add_check_item`](Self::add_check_item), showing a keymap chord, as for a toggle
    /// that has a key.
    pub fn add_check_item_with_chord<F>(
        &mut self,
        title: &str,
        chord: Chord,
        checked: bool,
        callback: F,
    ) -> AureaResult<MenuItem>
    where
        F: Fn() + 'static,
    {
        let kind = Kind::Check {
            checked,
            radio: false,
        };
        self.push(title, MenuShortcut::from_chord(chord), kind, callback)
    }

    /// Like [`add_check_item`](Self::add_check_item), marked as one choice of several where the
    /// platform draws those differently.
    pub fn add_radio_item<F>(
        &mut self,
        title: &str,
        checked: bool,
        callback: F,
    ) -> AureaResult<MenuItem>
    where
        F: Fn() + 'static,
    {
        self.push(
            title,
            None,
            Kind::Check {
                checked,
                radio: true,
            },
            callback,
        )
    }

    /// Add a visual separator in the submenu.
    pub fn add_separator(&mut self) -> AureaResult<()> {
        self.alive()?;
        let result = unsafe { ng_platform_add_menu_separator(self.handle) };
        if result != 0 {
            return Err(AureaError::MenuItemAddFailed);
        }
        Ok(())
    }

    /// Remove every item, to fill the submenu again.
    pub fn clear(&mut self) -> AureaResult<()> {
        let ids = self.alive()?;
        if unsafe { ng_platform_menu_clear(self.handle) } != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        let mut removed = Vec::new();
        self.own.clear(&mut removed);
        ids.borrow_mut().retain(|id| !removed.contains(id));
        for id in removed {
            unregister_menu_callback(id);
        }
        Ok(())
    }

    /// The native handle.
    pub fn handle(&self) -> *mut c_void {
        self.handle
    }

    fn alive(&self) -> AureaResult<ItemIds> {
        if self.own.removed.get() {
            return Err(AureaError::ElementOperationFailed);
        }
        self.item_ids
            .upgrade()
            .ok_or(AureaError::ElementOperationFailed)
    }

    /// Moves the item just added to row `index`.
    fn move_last(&self, item: MenuItem, index: usize) -> AureaResult<MenuItem> {
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        #[cfg(test)]
        let refused = FAIL_MOVE.get();
        #[cfg(not(test))]
        let refused = false;
        if refused || unsafe { ng_platform_menu_move_last(self.handle, index) } != 0 {
            // all or nothing: the row goes too, so a retry does not add a second one
            let _ = item.remove();
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(item)
    }

    fn push<F>(
        &mut self,
        title: &str,
        shortcut: Option<MenuShortcut>,
        kind: Kind,
        callback: F,
    ) -> AureaResult<MenuItem>
    where
        F: Fn() + 'static,
    {
        let ids = self.alive()?;
        let id = next_menu_item_id();
        let label = c_title(label(title, shortcut, None))?;
        let result = match kind {
            Kind::Plain => unsafe { ng_platform_add_menu_item(self.handle, label.as_ptr(), id) },
            Kind::Check { checked, radio } => unsafe {
                ng_platform_add_menu_check_item(
                    self.handle,
                    label.as_ptr(),
                    id,
                    c_int::from(checked),
                    c_int::from(radio),
                )
            },
        };
        if result != 0 {
            return Err(AureaError::MenuItemAddFailed);
        }
        register_menu_callback(id, callback);
        ids.borrow_mut().push(id);
        self.own.ids.borrow_mut().push(id);
        debug!(
            "Added menu item '{}' with id {}",
            label.to_string_lossy(),
            id
        );
        Ok(MenuItem {
            menu: self.handle,
            id,
            text: Rc::new(RefCell::new(Text {
                title: title.to_string(),
                shortcut,
                sequence: None,
                badge: None,
            })),
            item_ids: Rc::downgrade(&ids),
        })
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Plain,
    Check { checked: bool, radio: bool },
}

fn windows_submenu_title(title: &str) -> String {
    if title.contains('&') {
        return title.to_string();
    }
    match title.char_indices().find(|(_, c)| c.is_alphanumeric()) {
        Some((i, _)) => {
            let (head, tail) = title.split_at(i);
            format!("{head}&{tail}")
        }
        None => title.to_string(),
    }
}

/// The label a native row is given: the title, the shortcut after a tab, and on Windows the badge
/// in the title, as the tab holds the shortcut.
fn label(title: &str, shortcut: Option<MenuShortcut>, badge: Option<&str>) -> String {
    tabbed(
        title,
        shortcut.map(MenuShortcut::encode_for_platform),
        badge,
    )
}

/// [`label`] with `tab` already text.
fn tabbed(title: &str, tab: Option<String>, badge: Option<&str>) -> String {
    let title = match badge {
        Some(badge) if cfg!(windows) => format!("{title} ({})", badge.replace('&', "&&")),
        _ => title.to_string(),
    };
    match tab {
        Some(tab) => format!("{title}\t{tab}"),
        None => title,
    }
}

impl MenuItem {
    /// The id its callback is registered under.
    pub fn id(&self) -> u32 {
        self.id
    }

    /// Shows `adornment` beside the text, replacing any image or colour and badge it had. On
    /// Windows the badge is part of the title.
    pub fn set_adornment(&self, adornment: MenuAdornment<'_>) -> AureaResult<()> {
        let swatch;
        let icon = match adornment.leading {
            Leading::None => None,
            Leading::Image(image) => Some(image_pixels(image)?),
            Leading::Swatch(color) => {
                swatch = color.to_rgba8();
                Some((1, 1, &swatch[..]))
            }
        };
        let (width, height, rgba) =
            icon.map_or((0, 0, ptr::null()), |(w, h, px)| (w, h, px.as_ptr()));
        self.native(|menu, id| unsafe {
            ng_platform_menu_item_set_icon(menu, id, width, height, rgba)
        })?;
        self.set_badge(adornment.badge)
    }

    /// A new badge after the text, or none. The image or colour stays.
    pub fn set_badge(&self, badge: Option<&str>) -> AureaResult<()> {
        let (title, tab) = {
            let text = self.text.borrow();
            (text.title.clone(), text.tab())
        };
        self.show_text(&title, tab, badge)?;
        self.text.borrow_mut().badge = badge.map(str::to_string);
        Ok(())
    }

    /// A new shortcut, or none, the title and badge kept. The native row and its key follow. Any
    /// key sequence text goes.
    pub fn set_shortcut(&self, shortcut: Option<MenuShortcut>) -> AureaResult<()> {
        let (title, badge) = {
            let text = self.text.borrow();
            if text.shortcut == shortcut && text.sequence.is_none() {
                return Ok(());
            }
            (text.title.clone(), text.badge.clone())
        };
        self.show_text(
            &title,
            shortcut.map(MenuShortcut::encode_for_platform),
            badge.as_deref(),
        )?;
        let mut text = self.text.borrow_mut();
        text.shortcut = shortcut;
        text.sequence = None;
        Ok(())
    }

    /// Shows `sequence`, such as `Ctrl+K Ctrl+S`, where a shortcut goes, or nothing, the title and
    /// badge kept. It is text only: no platform runs a chord from a menu, so the app's keymap
    /// does. Write the chords with a space between, which is how the platform layer tells it from
    /// a shortcut. On macOS the text follows the title, as a key equivalent cannot be a chord. Any
    /// shortcut goes.
    pub fn set_sequence(&self, sequence: Option<&str>) -> AureaResult<()> {
        let sequence = sequence
            .map(|s| s.replace(['\t', '\n', '\r'], " ").trim().to_string())
            .filter(|s| !s.is_empty());
        let (title, badge) = {
            let text = self.text.borrow();
            if text.shortcut.is_none() && text.sequence == sequence {
                return Ok(());
            }
            (text.title.clone(), text.badge.clone())
        };
        self.show_text(&title, sequence.clone(), badge.as_deref())?;
        let mut text = self.text.borrow_mut();
        text.shortcut = None;
        text.sequence = sequence;
        Ok(())
    }

    /// Like [`Self::set_shortcut`], with what a keymap's chord stands for. A chord with no
    /// shortcut for its key takes it away.
    pub fn set_chord(&self, chord: Option<Chord>) -> AureaResult<()> {
        self.set_shortcut(chord.and_then(MenuShortcut::from_chord))
    }

    /// Gives an item made with an adornment the adornment, or takes it back out again when the
    /// platform refuses it.
    fn adorn(self, adornment: MenuAdornment<'_>) -> AureaResult<Self> {
        if adornment.is_plain() {
            return Ok(self);
        }
        match self.set_adornment(adornment) {
            Ok(()) => Ok(self),
            Err(error) => {
                let _ = self.clone().remove();
                Err(error)
            }
        }
    }

    /// Gives the native row `title` and `badge`. Windows takes the badge in the title; other
    /// platforms have a badge call of their own. Both are checked before either is sent, so a
    /// refused one leaves the row and the kept text as they were.
    fn show_text(&self, title: &str, tab: Option<String>, badge: Option<&str>) -> AureaResult<()> {
        let label = c_title(tabbed(title, tab, badge))?;
        let badge = badge.map(c_title).transpose()?;
        self.native(|menu, id| unsafe {
            ng_platform_menu_item_set_title(menu, id, label.as_ptr())
        })?;
        if cfg!(windows) {
            return Ok(());
        }
        let badge = badge.as_ref().map_or(ptr::null(), |b| b.as_ptr());
        self.native(|menu, id| unsafe { ng_platform_menu_item_set_badge(menu, id, badge) })
    }

    /// A disabled item is greyed out, and neither a click nor its shortcut calls it.
    pub fn set_enabled(&self, enabled: bool) -> AureaResult<()> {
        self.native(|menu, id| unsafe {
            ng_platform_menu_item_set_enabled(menu, id, c_int::from(enabled))
        })
    }

    /// Checks or unchecks the item.
    pub fn set_checked(&self, checked: bool) -> AureaResult<()> {
        self.native(|menu, id| unsafe {
            ng_platform_menu_item_set_checked(menu, id, c_int::from(checked))
        })
    }

    /// A new label, the shortcut and badge kept: "Undo Brush Stroke", or another language.
    pub fn set_label(&self, title: &str) -> AureaResult<()> {
        let (tab, badge) = {
            let text = self.text.borrow();
            (text.tab(), text.badge.clone())
        };
        self.show_text(title, tab, badge.as_deref())?;
        self.text.borrow_mut().title = title.to_string();
        Ok(())
    }

    /// Takes the item out of its menu, and its callback with it.
    pub fn remove(self) -> AureaResult<()> {
        self.native(|menu, id| unsafe { ng_platform_menu_item_remove(menu, id) })?;
        unregister_menu_callback(self.id);
        if let Some(ids) = self.item_ids.upgrade() {
            ids.borrow_mut().retain(|&id| id != self.id);
        }
        Ok(())
    }

    fn native(&self, f: impl FnOnce(*mut c_void, u32) -> c_int) -> AureaResult<()> {
        let ids = self
            .item_ids
            .upgrade()
            .ok_or(AureaError::ElementOperationFailed)?;
        if !ids.borrow().contains(&self.id) {
            return Err(AureaError::ElementOperationFailed);
        }
        if f(self.menu, self.id) != 0 {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(())
    }
}

/// Whether menus are built in.
pub(crate) const fn built() -> bool {
    cfg!(feature = "menu")
}

/// A menu bar for a window with native handle `window`, when the window's platform has one.
pub(crate) fn create_bar(window: *mut c_void, capable: bool) -> AureaResult<MenuBar> {
    if !built() {
        return Err(AureaError::unsupported("menu_bar"));
    }
    if !capable {
        return Err(AureaError::ElementOperationFailed);
    }
    let handle = unsafe { ng_platform_create_menu() };
    if handle.is_null() {
        return Err(AureaError::MenuCreationFailed);
    }
    let result = unsafe { ng_platform_attach_menu(window, handle) };
    if result != 0 {
        unsafe { ng_platform_destroy_menu(handle) };
        return Err(AureaError::MenuCreationFailed);
    }
    Ok(MenuBar::new(handle, WindowId::of_handle(window)))
}

/// Hides or shows the menu bar of the window with native handle `window`.
pub(crate) fn set_bar_visible(window: *mut c_void, visible: bool) -> AureaResult<()> {
    if !built() {
        return Err(AureaError::unsupported("menu_bar"));
    }
    if unsafe { ng_platform_window_set_menu_bar_visible(window, c_int::from(visible)) } != 0 {
        return Err(AureaError::ElementOperationFailed);
    }
    Ok(())
}

/// False while the bar is hidden by [`set_bar_visible`].
pub(crate) fn bar_visible(window: *mut c_void) -> bool {
    unsafe { ng_platform_window_menu_bar_visible(window) != 0 }
}

impl Drop for MenuBar {
    fn drop(&mut self) {
        for id in self.item_ids.borrow().iter() {
            unregister_menu_callback(*id);
        }
        if !self.handle.is_null() {
            unsafe {
                ng_platform_destroy_menu(self.handle);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[allow(unused_imports)]
    use super::*;

    #[cfg(test)]
    #[cfg(feature = "menu")]
    mod menu {
        use super::*;

        #[test]
        fn chords_become_shortcuts() {
            let save = MenuShortcut::from_chord(Chord::command(KeyCode::S)).expect("letter");
            assert_eq!(save, MenuShortcut::new(ShortcutKey::Char('S')).primary());
            let f5 = MenuShortcut::from_chord(Chord::key(KeyCode::F5)).expect("function key");
            assert_eq!(f5, MenuShortcut::new(ShortcutKey::F(5)));
            let zoom = MenuShortcut::from_chord(Chord::command(KeyCode::Key0)).expect("digit");
            assert_eq!(zoom, MenuShortcut::new(ShortcutKey::Char('0')).primary());
            let up = MenuShortcut::from_chord(Chord::key(KeyCode::Up)).expect("arrow");
            assert_eq!(up, MenuShortcut::new(ShortcutKey::Up));
            let bigger =
                MenuShortcut::from_chord(Chord::command(KeyCode::Equals)).expect("punctuation");
            assert_eq!(bigger, MenuShortcut::new(ShortcutKey::Char('=')).primary());
            assert_eq!(MenuShortcut::from_chord(Chord::key(KeyCode::Shift)), None);
        }

        #[cfg(any(windows, target_os = "linux"))]
        #[test]
        fn native_menus_read_every_shortcut_a_label_can_carry() {
            use crate::window::Modifiers;
            use std::ffi::{CString, c_char, c_int};
            unsafe extern "C" {
                fn ng_shortcut_parse(
                    title: *const c_char,
                    keycode: *mut u32,
                    modifiers: *mut u32,
                ) -> c_int;
            }
            let parse = |title: &str| {
                let title = CString::new(title).expect("title");
                let (mut key, mut mods) = (0, 0);
                (unsafe { ng_shortcut_parse(title.as_ptr(), &raw mut key, &raw mut mods) } == 1)
                    .then(|| (KeyCode::from_raw(key), Modifiers::from_bits(mods)))
            };
            let ctrl = Modifiers::from_bits(0x2);
            assert_eq!(parse("Zoom In\tCtrl++"), Some((KeyCode::Equals, ctrl)));
            assert_eq!(parse("Zoom In\tCtrl+Plus"), Some((KeyCode::Equals, ctrl)));
            assert_eq!(
                parse("Save\tCmd+S"),
                Some((KeyCode::S, ctrl)),
                "a title written for macOS"
            );
            assert_eq!(parse("Top\tCtrl + Home"), Some((KeyCode::Home, ctrl)));
            assert_eq!(
                parse("Back\tAlt+Left"),
                Some((KeyCode::Left, Modifiers::from_bits(0x4)))
            );
            assert_eq!(parse("Plain"), None);
            assert_eq!(parse("Odd\tCtrl+Hyper"), None);
            for key in [
                ShortcutKey::Char(','),
                ShortcutKey::Char('\\'),
                ShortcutKey::Insert,
                ShortcutKey::PageDown,
                ShortcutKey::Right,
                ShortcutKey::F(12),
            ] {
                let title = label("Item", Some(MenuShortcut::new(key).primary().shift()), None);
                assert!(parse(&title).is_some(), "{title:?}");
            }
        }

        #[cfg(any(windows, target_os = "linux"))]
        #[test]
        fn a_key_sequence_in_a_label_is_no_accelerator() {
            use std::ffi::{CString, c_char, c_int};
            unsafe extern "C" {
                fn ng_shortcut_parse(
                    title: *const c_char,
                    keycode: *mut u32,
                    modifiers: *mut u32,
                ) -> c_int;
            }
            let title =
                CString::new(tabbed("Comment", Some("Ctrl+K Ctrl+C".into()), None)).expect("title");
            let (mut key, mut mods) = (0, 0);
            let parsed = unsafe { ng_shortcut_parse(title.as_ptr(), &raw mut key, &raw mut mods) };
            assert_eq!(parsed, 0);
        }

        #[test]
        fn primary_and_ctrl_make_one_ctrl_off_apple() {
            let s = MenuShortcut::new(ShortcutKey::Char('S')).primary().ctrl();
            let expected = if cfg!(any(target_os = "macos", target_os = "ios")) {
                "Save\tCmd+Control+S"
            } else {
                "Save\tCtrl+S"
            };
            assert_eq!(label("Save", Some(s), None), expected);
        }

        #[test]
        fn a_badge_goes_in_the_title_on_windows_only() {
            if cfg!(windows) {
                assert_eq!(label("Inbox", None, Some("3")), "Inbox (3)");
                assert_eq!(label("Inbox", None, Some("a&b")), "Inbox (a&&b)");
                let s = MenuShortcut::new(ShortcutKey::Char('I')).primary();
                assert_eq!(label("Inbox", Some(s), Some("3")), "Inbox (3)\tCtrl+I");
            } else {
                assert_eq!(label("Inbox", None, Some("3")), "Inbox");
            }
        }

        #[test]
        fn an_image_must_hold_the_pixels_it_says_it_has() {
            let image = Image::new(2, 1, vec![0; 8]);
            let (width, height, rgba) = image_pixels(&image).expect("two pixels");
            assert_eq!((width, height, rgba.len()), (2, 1, 8));
            assert!(image_pixels(&Image::new(2, 2, vec![0; 8])).is_err());
        }

        #[test]
        fn windows_submenu_gets_a_mnemonic_on_its_first_letter() {
            assert_eq!(windows_submenu_title("File"), "&File");
            assert_eq!(windows_submenu_title("  Edit"), "  &Edit");
            assert_eq!(windows_submenu_title("2nd"), "&2nd");
            assert_eq!(windows_submenu_title("Файл"), "&Файл");
            assert_eq!(windows_submenu_title("..."), "...");
            assert_eq!(windows_submenu_title(""), "");
        }

        #[test]
        fn windows_submenu_keeps_a_title_with_an_ampersand() {
            assert_eq!(windows_submenu_title("&File"), "&File");
            assert_eq!(windows_submenu_title("Save &As"), "Save &As");
            assert_eq!(windows_submenu_title("R&&D"), "R&&D");
        }
    }

    #[cfg(test)]
    #[cfg(feature = "menu")]
    mod ownership {
        #[cfg(any(windows, target_os = "linux"))]
        use crate::menu::SubMenu;
        use crate::{AureaResult, Window};
        #[cfg(any(windows, target_os = "linux"))]
        use std::os::raw::c_void;

        #[test]
        #[ignore = "creates a native window; run on the platform UI thread"]
        fn clearing_a_parent_invalidates_descendants_and_releases_callbacks() -> AureaResult<()> {
            use std::rc::Rc;
            let mut window = Window::new("nested menus", (300, 200))?;
            let bar = window.create_menu_bar()?;
            let mut root = bar.add_submenu("Layers")?;
            for _ in 0..300 {
                let mut child = root.add_submenu("Adjustment")?;
                let mut grandchild = child.add_submenu("More")?;
                let captured = Rc::new(());
                let weak = Rc::downgrade(&captured);
                let item = grandchild.add_item_with_shortcut(
                    "Levels",
                    super::MenuShortcut::new(super::ShortcutKey::Char('L')).primary(),
                    move || {
                        let _ = &captured;
                    },
                )?;
                assert!(weak.upgrade().is_some());
                root.clear()?;
                assert!(weak.upgrade().is_none());
                assert!(child.add_separator().is_err());
                assert!(grandchild.clear().is_err());
                assert!(item.set_enabled(false).is_err());
                assert!(item.remove().is_err());
            }
            root.add_item("Still alive", || {})?;
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn setting_a_check_does_not_run_its_callback() -> AureaResult<()> {
            use std::cell::Cell;
            use std::rc::Rc;
            let mut window = Window::new("checks", (300, 200))?;
            let bar = window.create_menu_bar()?;
            let mut view = bar.add_submenu("View")?;
            let calls = Rc::new(Cell::new(0));
            let seen = Rc::clone(&calls);
            let grid = view.add_check_item("Grid", true, move || seen.set(seen.get() + 1))?;
            grid.set_checked(false)?;
            grid.set_checked(true)?;
            assert_eq!(calls.get(), 0);
            Ok(())
        }

        #[test]
        #[cfg(windows)]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_hidden_bar_comes_back_and_a_title_changes() -> AureaResult<()> {
            #[link(name = "user32")]
            unsafe extern "system" {
                fn GetMenu(window: *mut c_void) -> *mut c_void;
                fn GetMenuStringW(
                    menu: *mut c_void,
                    at: u32,
                    out: *mut u16,
                    max: i32,
                    flags: u32,
                ) -> i32;
            }
            let mut window = Window::new("bar", (300, 200))?;
            let bar = window.create_menu_bar()?;
            let handle = bar.handle();
            let file = bar.add_submenu("File")?;
            assert!(window.is_menu_bar_visible());
            window.set_menu_bar_visible(false)?;
            assert!(!window.is_menu_bar_visible());
            assert!(unsafe { GetMenu(window.handle()) }.is_null());
            window.set_menu_bar_visible(true)?;
            assert_eq!(unsafe { GetMenu(window.handle()) }, handle);
            file.set_label("Datei")?;
            let mut text = [0u16; 16];
            let len = unsafe { GetMenuStringW(handle, 0, text.as_mut_ptr(), 16, 0x400) };
            assert_eq!(
                String::from_utf16_lossy(&text[..usize::try_from(len).unwrap_or(0)]),
                "&Datei"
            );
            Ok(())
        }

        /// A menu item as `GetMenuItemInfoW` fills it, for reading back a row.
        #[cfg(windows)]
        #[repr(C)]
        struct WinMenuItem {
            size: u32,
            mask: u32,
            kind: u32,
            state: u32,
            id: u32,
            submenu: *mut c_void,
            checked: *mut c_void,
            unchecked: *mut c_void,
            data: usize,
            text: *mut u16,
            text_len: u32,
            bitmap: *mut c_void,
        }

        /// A bitmap as `GetObjectW` fills a `BITMAP`.
        #[cfg(windows)]
        #[repr(C)]
        struct WinBitmap {
            kind: i32,
            width: i32,
            height: i32,
            stride: i32,
            planes: u16,
            bits_per_pixel: u16,
            pixels: *mut c_void,
        }

        #[cfg(windows)]
        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetMenuItemInfoW(
                menu: *mut c_void,
                item: u32,
                by_position: i32,
                info: *mut WinMenuItem,
            ) -> i32;
            fn GetSystemMetrics(index: i32) -> i32;
        }

        #[cfg(windows)]
        #[link(name = "gdi32")]
        unsafe extern "system" {
            fn GetObjectW(object: *mut c_void, size: i32, out: *mut c_void) -> i32;
        }

        /// A row's title and bitmap, read back with `GetMenuItemInfoW`.
        #[cfg(windows)]
        fn read_row(menu: *mut c_void, id: u32) -> (String, *mut c_void) {
            use std::mem::{size_of, zeroed};
            const MIIM_STRING: u32 = 0x40;
            const MIIM_BITMAP: u32 = 0x80;
            let mut text = [0_u16; 128];
            let mut info: WinMenuItem = unsafe { zeroed() };
            info.size = u32::try_from(size_of::<WinMenuItem>()).unwrap_or(0);
            info.mask = MIIM_STRING | MIIM_BITMAP;
            info.text = text.as_mut_ptr();
            info.text_len = 128;
            assert_ne!(
                unsafe { GetMenuItemInfoW(menu, id + 1, 0, &raw mut info) },
                0
            );
            let len = usize::try_from(info.text_len).unwrap_or(0);
            (String::from_utf16_lossy(&text[..len]), info.bitmap)
        }

        /// The bitmap is a menu check square of 32-bit pixels.
        #[cfg(windows)]
        fn assert_check_sized(bitmap: *mut c_void) {
            use std::mem::{size_of, zeroed};
            const SM_CXMENUCHECK: i32 = 71;
            const SM_CYMENUCHECK: i32 = 72;
            let mut size: WinBitmap = unsafe { zeroed() };
            let bytes = i32::try_from(size_of::<WinBitmap>()).unwrap_or(0);
            assert!(unsafe { GetObjectW(bitmap, bytes, (&raw mut size).cast()) } > 0);
            assert_eq!(size.width, unsafe { GetSystemMetrics(SM_CXMENUCHECK) });
            assert_eq!(size.height, unsafe { GetSystemMetrics(SM_CYMENUCHECK) });
            assert_eq!(size.bits_per_pixel, 32);
            assert!(!size.pixels.is_null());
        }

        #[cfg(windows)]
        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn an_icon_and_a_badge_read_back_from_the_row() -> AureaResult<()> {
            use super::MenuAdornment;
            use crate::render::Image;

            let mut window = Window::new("adorned row", (200, 100))?;
            let bar = window.create_menu_bar()?;
            let mut file = bar.add_submenu("File")?;
            let image = Image::new(1, 1, vec![255, 0, 0, 255]);
            let adornment = MenuAdornment::NONE.image(&image).badge("3");
            let row = file.add_item_with_adornment("Inbox", adornment, || {})?;

            let (text, bitmap) = read_row(file.handle(), row.id());
            assert_eq!(text, "Inbox (3)");
            assert!(!bitmap.is_null(), "the image is a bitmap on the row");
            assert_check_sized(bitmap);

            row.set_badge(None)?;
            let (text, bitmap) = read_row(file.handle(), row.id());
            assert_eq!(text, "Inbox");
            assert!(!bitmap.is_null(), "a badge does not take the image");

            row.set_adornment(MenuAdornment::NONE)?;
            let (text, bitmap) = read_row(file.handle(), row.id());
            assert_eq!(text, "Inbox");
            assert!(bitmap.is_null(), "a plain adornment clears the image");

            assert!(row.set_badge(Some("a b")).is_err());
            row.set_label("Outbox")?;
            assert_eq!(
                read_row(file.handle(), row.id()).0,
                "Outbox",
                "a refused badge is not kept"
            );
            let huge = Image::new(1 << 31, 1 << 31, Vec::new());
            assert!(row.set_adornment(MenuAdornment::NONE.image(&huge)).is_err());
            Ok(())
        }

        /// The ids of a native menu's rows, top to bottom.
        #[cfg(windows)]
        fn row_ids(menu: &SubMenu) -> Vec<u32> {
            #[link(name = "user32")]
            unsafe extern "system" {
                fn GetMenuItemCount(menu: *mut c_void) -> i32;
                fn GetMenuItemID(menu: *mut c_void, at: i32) -> u32;
            }
            let count = unsafe { GetMenuItemCount(menu.handle()) };
            (0..count)
                .map(|at| unsafe { GetMenuItemID(menu.handle(), at) } - 1)
                .collect()
        }

        #[cfg(all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "android"))
        ))]
        fn row_ids(menu: &SubMenu) -> Vec<u32> {
            use std::ffi::c_char;
            #[repr(C)]
            struct GList {
                data: *mut c_void,
                next: *mut GList,
                prev: *mut GList,
            }
            unsafe extern "C" {
                fn gtk_container_get_children(container: *mut c_void) -> *mut c_void;
                fn g_list_free(list: *mut c_void);
                fn g_object_get_data(object: *mut c_void, key: *const c_char) -> *mut c_void;
            }
            let mut ids = Vec::new();
            unsafe {
                let rows = gtk_container_get_children(menu.handle());
                let mut at = rows.cast::<GList>();
                while !at.is_null() {
                    let id = g_object_get_data((*at).data, c"menu-id".as_ptr());
                    ids.push(u32::try_from(id as usize).unwrap_or(u32::MAX));
                    at = (*at).next;
                }
                g_list_free(rows);
            }
            ids
        }

        #[cfg(all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "android"))
        ))]
        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn rows_without_an_icon_line_up_with_one_that_has_it() -> AureaResult<()> {
            use crate::menu::MenuAdornment;
            use crate::render::Color;
            use std::ffi::c_char;
            unsafe extern "C" {
                fn g_object_get_data(object: *mut c_void, key: *const c_char) -> *mut c_void;
                fn gtk_container_get_children(container: *mut c_void) -> *mut c_void;
            }
            // whether each row of the menu has an empty icon in front
            let padded = |menu: &SubMenu| unsafe {
                #[repr(C)]
                struct GList {
                    data: *mut c_void,
                    next: *mut GList,
                    prev: *mut GList,
                }
                let mut pads = Vec::new();
                let mut at = gtk_container_get_children(menu.handle()).cast::<GList>();
                while !at.is_null() {
                    pads.push(!g_object_get_data((*at).data, c"aurea-pad".as_ptr()).is_null());
                    at = (*at).next;
                }
                pads
            };
            let mut window = Window::new("aligned", (200, 100))?;
            let bar = window.create_menu_bar()?;
            let mut menu = bar.add_submenu("File")?;
            menu.add_item("Plain", || {})?;
            assert_eq!(padded(&menu), [false], "no icon anywhere, no room for one");
            let red = MenuAdornment::NONE.swatch(Color::rgb(255, 0, 0));
            let marked = menu.add_item_with_adornment("Marked", red, || {})?;
            menu.add_item("Later", || {})?;
            assert_eq!(padded(&menu), [true, false, true]);
            marked.set_adornment(MenuAdornment::NONE)?;
            assert_eq!(padded(&menu), [false, false, false], "the last icon gone");
            Ok(())
        }

        #[cfg(all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "android"))
        ))]
        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_row_shows_its_shortcut_and_keeps_it_under_a_new_label() -> AureaResult<()> {
            use crate::menu::{MenuShortcut, ShortcutKey};
            use std::ffi::{CStr, c_char};
            unsafe extern "C" {
                fn g_object_get_data(object: *mut c_void, key: *const c_char) -> *mut c_void;
                fn gtk_container_get_children(container: *mut c_void) -> *mut c_void;
                fn gtk_label_get_text(label: *mut c_void) -> *const c_char;
            }
            // the shortcut label of the menu's first row
            let shown = |menu: &SubMenu| unsafe {
                let row = (*gtk_container_get_children(menu.handle()).cast::<*mut c_void>()).cast();
                let label = g_object_get_data(row, c"aurea-shortcut".as_ptr());
                (!label.is_null()).then(|| {
                    CStr::from_ptr(gtk_label_get_text(label))
                        .to_string_lossy()
                        .into_owned()
                })
            };
            let mut window = Window::new("shortcuts", (200, 100))?;
            let bar = window.create_menu_bar()?;
            let mut menu = bar.add_submenu("File")?;
            let print = MenuShortcut::new(ShortcutKey::Char('P')).primary();
            let item = menu.add_item_with_shortcut("Print", print, || {})?;
            assert_eq!(shown(&menu).as_deref(), Some("Ctrl+P"));
            item.set_label("Print all")?;
            assert_eq!(
                shown(&menu).as_deref(),
                Some("Ctrl+P"),
                "a new label keeps it"
            );
            Ok(())
        }

        #[cfg(any(
            windows,
            all(
                unix,
                not(any(target_os = "macos", target_os = "ios", target_os = "android"))
            )
        ))]
        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_row_goes_in_where_it_is_asked() -> AureaResult<()> {
            let mut window = Window::new("rows", (200, 100))?;
            let bar = window.create_menu_bar()?;
            let mut menu = bar.add_submenu("File")?;
            let first = menu.add_item("First", || {})?;
            let last = menu.add_item("Last", || {})?;
            let middle = menu.insert_item(1, "Middle", || {})?;
            assert_eq!(row_ids(&menu), [first.id(), middle.id(), last.id()]);
            let top = menu.insert_item(0, "Top", || {})?;
            let past = menu.insert_item(99, "Past", || {})?;
            assert_eq!(
                row_ids(&menu),
                [top.id(), first.id(), middle.id(), last.id(), past.id()]
            );
            Ok(())
        }

        #[cfg(any(
            windows,
            all(
                unix,
                not(any(target_os = "macos", target_os = "ios", target_os = "android"))
            )
        ))]
        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_row_the_platform_refuses_to_move_is_taken_back_out() -> AureaResult<()> {
            let mut window = Window::new("refused row", (200, 100))?;
            let bar = window.create_menu_bar()?;
            let mut menu = bar.add_submenu("File")?;
            let first = menu.add_item("First", || {})?;
            super::FAIL_MOVE.set(true);
            let refused = menu.insert_item(0, "Top", || {});
            super::FAIL_MOVE.set(false);
            assert!(refused.is_err());
            assert_eq!(row_ids(&menu), [first.id()], "no row left behind");
            let top = menu.insert_item(0, "Top", || {})?;
            assert_eq!(row_ids(&menu), [top.id(), first.id()]);
            Ok(())
        }
    }
}
