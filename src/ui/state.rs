//! What canvas widgets keep between frames, and the input that reaches them.

use crate::ui::drag::Drag;
use crate::ui::fling::{Fling, Throw};
use std::collections::HashMap;
use std::fmt::Debug;
use std::hash::{Hash, Hasher};
use std::mem;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a field out of the frame keeps its undo and editing state.
const KEEP_EDITS_FOR: Duration = Duration::from_secs(600);
/// How many fields keep edit state at once.
const KEEP_EDITS: usize = 64;

use aurea_animation::Tweens;
use aurea_foundation::{FastBuild, FastHasher};

use super::component::editable::{EditMenuLabels, EditingSession};
use super::paint::TextSize;
use super::scroll_input::{AxisLock, ScrollInput, StepCarry};
use super::text_edit::TextEdit;
use super::theme::Theme;
use super::tokens::Tokens;
use super::widget::beside::Beside;
use super::widget::popup::Popup;
use super::widget::scroll::wheel_line_pixels;
use super::widget::tooltip::{Said, TooltipOptions};
use crate::clock;
use crate::input::keyboard::PasswordInput;
use crate::input::keymap::Scope;
use crate::input::{ime, keyboard};
use crate::platform::{double_click, is_motion_reduced, is_touch, is_touch_active, is_ui_thread};
use crate::render::fonts;
use crate::render::{Font, LinearGradient, Path, Point, Rect, TextMetrics};
use crate::window::placement::under_pointer;
use crate::window::{
    CursorIcon, KeyCode, KeyboardState, Modifiers, MouseButton, PointerKind, Window, WindowEvent,
};
use ime_text::ImeText;
use tab_places::TabPlaces;
use window_bar::BarState;

mod duplicates;
mod hit_grid;
mod ime_text;
mod tab_places;
pub(crate) mod window_bar;

#[cfg(any(test, feature = "test-harness"))]
pub use duplicates::DuplicateId;
use duplicates::Duplicates;
use hit_grid::HitGrid;

/// What identifies a widget from one frame to the next: usually an app enum, like `Hit::Save` or
/// `Hit::Volume`.
///
/// ```
/// use aurea::ui::WidgetId;
///
/// #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// enum Hit {
///     Save,
/// }
///
/// fn key<Id: WidgetId>(id: Id) -> Id {
///     id
/// }
/// assert_eq!(key(Hit::Save), Hit::Save);
/// ```
pub trait WidgetId: Copy + Eq + Hash + Debug {}

/// A widget id a shared part of a UI can build for itself, so a panel used by many apps needn't
/// have each app add a variant per widget: the app adds one variant holding this, and the panel
/// names its parts under its own scope.
///
/// ```
/// use aurea::ui::ScopedId;
/// const PANEL: ScopedId = ScopedId::new("layers");
/// let row = PANEL.child(3).child(1);
/// assert_ne!(row, PANEL.child(1).child(3));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScopedId(u64);

impl ScopedId {
    const PRIME: u64 = 0x0000_0100_0000_01B3;

    /// A scope named `name`, the same in every run.
    pub const fn new(name: &str) -> Self {
        let bytes = name.as_bytes();
        let mut hash = 0xCBF2_9CE4_8422_2325_u64;
        let mut i = 0;
        while i < bytes.len() {
            hash = (hash ^ bytes[i] as u64).wrapping_mul(Self::PRIME);
            i += 1;
        }
        Self(hash)
    }

    /// The part numbered `index` of this scope.
    #[must_use]
    pub const fn child(self, index: u64) -> Self {
        let mixed = (self.0 ^ index.wrapping_add(0x9E37_79B9_7F4A_7C15)).wrapping_mul(Self::PRIME);
        Self(mixed ^ (mixed >> 29))
    }

    /// The scope named `name` under this one.
    #[must_use]
    pub const fn scope(self, name: &str) -> Self {
        self.child(Self::new(name).0)
    }
}

/// Event routing and repaint decisions are independent: a UI-owned event need not change any
/// pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct InputResponse {
    /// The widgets or popup own this event; do not forward it to app tools.
    pub consumed: bool,
    /// Whether the caller should request a repaint.
    pub redraw: bool,
}

impl<T: Copy + Eq + Hash + Debug> WidgetId for T {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Key<Id> {
    pub id: Id,
    pub part: u16,
}

impl<Id> Key<Id> {
    pub const fn new(id: Id, part: u16) -> Self {
        Self { id, part }
    }
}

/// Which eased value of a widget.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Channel {
    /// Pointer hover.
    Hover,
    /// Press progress.
    Press,
    /// Keyboard focus.
    Focus,
    /// What the widget shows: a switch's position, a knob, a highlight.
    Value,
    /// Widget-specific value, by number.
    Custom(u16),
}

/// What a widget does with input, which decides how the keyboard works it once it has focus, and
/// the pointer shape over it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Sense {
    /// Clicked: Enter and Space press it.
    Click,
    /// Dragged or stepped: the arrow keys reach it.
    Adjust,
    /// Typed into: it takes text and the editing keys.
    Text,
    /// Typed into by the app's own editor: it takes text and an input method's composing text like
    /// [`Sense::Text`], but [`UiState::text_focused`] stays false, so the app's shortcuts still
    /// work. Read what came with [`crate::ui::Ui::typed`].
    Typing,
    /// Hovered only, for a tooltip or a hint.
    Hover,
}

#[derive(Clone, Copy, Debug)]
struct Hit<Id> {
    rect: Rect,
    key: Key<Id>,
    sense: Sense,
    enabled: bool,
    /// Takes focus: a Tab stop, and focused by a press.
    focusable: bool,
    /// A press leaves keyboard focus where it is, as for a splitter the pointer alone moves.
    keeps_focus: bool,
    /// Gets Tab and Shift+Tab itself when focused, instead of moving focus.
    keeps_tab: bool,
    /// Asks for a frame on every pointer move over it.
    tracks_pointer: bool,
    /// With `tracks_pointer`, the part of it the pointer moves in without a frame.
    rests_in: Option<Rect>,
    /// From [`Ui::hover_test`]: never the press target, and hides nothing under it.
    passive: bool,
}

/// The keyboard focus after a press on `hit`, the topmost enabled hit under the pointer.
fn press_focus<Id: WidgetId>(focus: Option<Key<Id>>, hit: Option<&Hit<Id>>) -> Option<Key<Id>> {
    match hit {
        Some(hit) if hit.focusable => Some(hit.key),
        Some(hit) if hit.keeps_focus => focus,
        _ => None,
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ScrollDrag<Id> {
    pub owner: Key<Id>,
    pub start: Point,
    pub last: Point,
    pub dragging: bool,
    pub seen: bool,
    pub throw: Throw,
}

/// A scroll area still moving after the finger left it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScrollFling<Id> {
    pub owner: Key<Id>,
    pub fling: Fling,
    /// Its area moved it this frame. One not drawn stops, so it doesn't jump when drawn again.
    pub seen: bool,
}

/// How far a press may wander before it is a drag.
pub(crate) const DRAG_SLOP: f32 = 4.0;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Press<Id> {
    pub key: Key<Id>,
    pub at: Point,
    pub clicks: u8,
    pub modifiers: Modifiers,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Typed {
    Key(KeyCode, Modifiers),
    Text(String),
    Preedit(String, Option<usize>),
    Select(i32, i32),
}

#[derive(Clone, Copy, Debug)]
enum Pointer {
    /// Went down at the point, when it arrived.
    Press(Point, u8, Modifiers, Instant),
    /// Let go at the point, when it arrived; whether the press moved past the click slop before.
    Release(Point, bool, Instant),
    /// The secondary button went down, for a context menu.
    Secondary(Point),
    /// The middle button went down.
    Middle(Point),
    /// The platform took the press back: it neither clicks nor drags.
    Cancel,
    /// A long press at the point: the press is gone and a context menu is asked for.
    LongPress(Point),
}

/// The fonts widgets draw with, made once per theme rather than per call: a [`Font`] owns its
/// family name, so making one allocates.
///
/// ```rust,no_run
/// # use aurea::ui::{TextSize, Ui};
/// # fn f(ui: &mut Ui<'_, u8>) {
/// let fonts = ui.fonts();
/// let heading = fonts.of(TextSize::Strong);
/// # let _ = heading;
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct Fonts {
    key: (String, u32, u32),
    /// Body text.
    pub text: Font,
    /// Body text, bold: button labels.
    pub strong: Font,
    /// Values, hints and tooltips.
    pub small: Font,
}

impl Fonts {
    pub(crate) fn new(theme: &Theme) -> Self {
        Self {
            key: Self::key_of(theme),
            text: theme.font(theme.text_size),
            strong: theme.bold(theme.text_size),
            small: theme.font(theme.small_size),
        }
    }

    /// The font for `size`.
    pub fn of(&self, size: TextSize) -> &Font {
        match size {
            TextSize::Body => &self.text,
            TextSize::Strong => &self.strong,
            TextSize::Small => &self.small,
        }
    }

    fn key_of(theme: &Theme) -> (String, u32, u32) {
        (
            theme.font_family.clone(),
            theme.text_size.to_bits(),
            theme.small_size.to_bits(),
        )
    }

    fn matches(&self, theme: &Theme) -> bool {
        self.key.0 == theme.font_family
            && self.key.1 == theme.text_size.to_bits()
            && self.key.2 == theme.small_size.to_bits()
    }
}

/// Whether a press asks for a context menu. On macOS Ctrl and a click does too.
fn is_secondary(button: MouseButton, modifiers: Modifiers) -> bool {
    let Modifiers {
        ctrl,
        shift,
        alt,
        meta,
    } = modifiers;
    let with_ctrl = cfg!(target_os = "macos") && ctrl && !shift && !alt && !meta;
    button == MouseButton::Right || with_ctrl && button == MouseButton::Left
}

/// Keys kept for the next frame.
#[derive(Clone, Copy, Debug, Default)]
struct Late {
    escape: bool,
    enter: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Tip {
    pub anchor: Option<Rect>,
    pub says: Said,
    /// What has been hovered since when, for the delay before showing.
    pub since: Option<(Rect, Instant)>,
    /// A long press asked for it: it shows at once and stays a while after the finger lifts.
    pub long_pressed: bool,
    /// Where it stays, and until when.
    pub linger: Option<(Rect, Instant)>,
    /// Escape put this one away; it stays away until nothing asks for it any more.
    pub dismissed: Option<Rect>,
    /// Something asked for the dismissed tip this frame.
    pub held_off: bool,
    pub options: TooltipOptions,
}

pub(crate) const BLINK_FOR: Duration = Duration::from_secs(8);
/// How long of each second the caret shows while it blinks.
pub(crate) const BLINK_ON: f32 = 0.6;

/// Whether a blinking caret shows `since` it last moved: always when blinking is off or over.
pub(crate) fn caret_on(blink: bool, since: Duration) -> bool {
    !blink || since >= BLINK_FOR || since.as_secs_f32().fract() < BLINK_ON
}

/// How long until a caret blinking `since` it last moved shows or hides next; `None` once it
/// stays on.
pub(crate) fn caret_flip_in(blink: bool, since: Duration) -> Option<Duration> {
    if !blink || since >= BLINK_FOR {
        return None;
    }
    let into = since.as_secs_f32().fract();
    let wait = if into < BLINK_ON {
        BLINK_ON - into
    } else {
        1.0 - into
    };
    Some(Duration::from_secs_f32(wait))
}

/// Whether a widget with `sense` takes typed text.
fn takes_text(sense: Option<Sense>) -> bool {
    matches!(sense, Some(Sense::Text | Sense::Typing))
}

/// The state canvas widgets keep between frames.
#[derive(Debug)]
pub struct UiState<Id: WidgetId = u32> {
    #[allow(dead_code)] // never read without the accessibility feature
    pub(crate) accessibility: Option<Box<super::accessibility::Bridge<Id>>>,
    #[allow(dead_code)] // never read without the accessibility feature
    pub(crate) accessibility_snapshots: bool,
    pub(crate) tweens: Tweens<(Key<Id>, Channel)>,
    pointer: Option<Point>,
    /// Kind of the last pointer event: a mouse, a finger or a pen.
    pointer_kind: PointerKind,
    window_focused: bool,
    pub(crate) modifiers: Modifiers,
    /// Latched from an on-screen strip; see [`UiState::set_sticky_modifiers`].
    sticky_modifiers: Modifiers,
    pointer_events: Vec<(usize, Pointer)>,
    pub(crate) pointer_down: bool,
    pub(crate) touch_scrolling: bool,
    pub(crate) scroll_drag: Option<ScrollDrag<Id>>,
    pub(crate) scroll_fling: Option<ScrollFling<Id>>,
    /// What the last press landed on, where, and whether it has become a drag.
    pub(crate) drag_from: Option<(Key<Id>, Point, bool)>,
    /// A typed drag between widgets, if one is going.
    pub(crate) drag: Drag<Id>,
    scroll_hits: HashMap<Key<Id>, Range<usize>>,
    last_scroll_hits: HashMap<Key<Id>, Range<usize>>,
    /// This frame's and the last frame's shield rects.
    pub(crate) shields: Vec<Rect>,
    last_shields: Vec<Rect>,
    /// Reused by formatted text.
    pub(crate) formatted: String,
    touch_mode: bool,
    /// A window is in touch mode, which makes the mouse's drags scroll as a finger's do.
    window_touch: bool,
    /// The field and the keyboard height the last lift was asked for, so it is asked once.
    lifted: Option<(Key<Id>, u32)>,
    pub(crate) typed: Vec<Typed>,
    pub(crate) typed_targets: Vec<Option<Key<Id>>>,
    /// Escape left the focused widget this frame.
    pub(crate) escaped: bool,
    /// A text widget took Enter this frame.
    pub(crate) text_submitted: bool,
    /// A text widget took Escape this frame.
    pub(crate) text_cancelled: bool,
    /// A sheet is up: at frame end only what it drew keeps the Tab order and the keyboard.
    pub(crate) trap_focus: bool,
    /// What had the keyboard before the modal now up, for when it closes.
    modal_back: Option<Option<Key<Id>>>,
    /// A modal trapped the keyboard this frame.
    modal_live: bool,
    /// The modal drawn last this frame trapped the keyboard, with where it goes when the modal
    /// has it nowhere.
    trap_to: Option<Option<Key<Id>>>,
    /// Modals drawn so far this frame, and in the last one.
    modals: usize,
    last_modals: usize,
    /// Escape or Enter for a modal that went away, kept a frame for the one under it.
    late: Late,
    /// What had the keyboard when Enter came.
    entered: Option<Key<Id>>,
    /// Extra space after each glyph of the text being measured and drawn, set by a spaced label.
    pub(crate) tracking: f32,
    hits: Vec<Hit<Id>>,
    /// Keys asked to track the pointer before their hit was registered this frame.
    track_early: Vec<Key<Id>>,
    duplicates: Duplicates<Id>,
    last_hits: Vec<Hit<Id>>,
    /// `last_hits` by where they are, for the pointer's hit test.
    hit_grid: HitGrid,
    pub(crate) order: Vec<Key<Id>>,
    last_order: Vec<Key<Id>>,
    pub(crate) tab_places: TabPlaces<Id>,
    hot: Option<Key<Id>>,
    /// Frames in a row asked for because other widgets came under a still pointer.
    moved_under: u8,
    pub(crate) active: Option<Key<Id>>,
    pub(crate) focus: Option<Key<Id>>,
    pub(crate) focus_visible: bool,
    /// The shortcut scopes each widget declared, for the focused one's [`Self::focus_scopes`].
    scopes: HashMap<Key<Id>, Vec<Scope>>,
    /// The last thing the user did was on the keyboard, so focus given by the app shows its ring.
    keyboard_last: bool,
    focus_seen: bool,
    /// The field `focus_at_end` asked to put its caret at the end.
    pub(crate) caret_end: Option<Key<Id>>,
    /// A scroll area pulled this frame, so content inside it may skip its own pull.
    pub(crate) pulling: bool,
    /// Where the press now held began, and whether it has since gone past the click slop.
    pub(crate) press_from: Option<Point>,
    pub(crate) press_moved: bool,
    /// The last click on a widget, where and when it was let go, for a double click.
    last_click: Option<(Key<Id>, Point, Instant)>,
    /// How long after a click, and how far from it, a second one still makes a double click.
    double_click_time: Duration,
    double_click_slop: f32,
    double_click_follows_system: bool,
    /// The press that is a double click, if its release makes one.
    double_pending: Option<Key<Id>>,
    pub(crate) double_clicked: Vec<Key<Id>>,
    pub(crate) clicked: Vec<Key<Id>>,
    /// The clicks above that a pointer let go made, not a key or an assistive action.
    pub(crate) pointer_clicked: Vec<Key<Id>>,
    /// Accepted release position, even when a touch has since left the surface.
    pub(crate) click_at: Option<Point>,
    /// Where a press ended this frame, on anything, even when a touch has since left.
    pub(crate) released_at: Option<Point>,
    /// The widget a press began on and where it ended this frame, even when let go elsewhere.
    pub(crate) let_go: Option<(Key<Id>, Point)>,
    pub(crate) press: Option<Press<Id>>,
    pub(crate) secondary: Option<(Key<Id>, Point)>,
    /// What the middle button went down on this frame.
    pub(crate) middle: Option<Key<Id>>,
    pub(crate) popup: Popup<Id>,
    pub(crate) beside: Beside<Id>,
    pub(crate) edit_labels: EditMenuLabels,
    pub(crate) clip: Option<Rect>,
    pub(crate) edit: TextEdit,
    pub(crate) edit_for: Option<Key<Id>>,
    pub(crate) edits: HashMap<Key<Id>, TextEdit>,
    pub(crate) editing: HashMap<Key<Id>, EditingSession>,
    /// When each field with kept edit state was last drawn, so one scrolled out of a list keeps
    /// its undo and draft for a while.
    edit_seen: HashMap<Key<Id>, Instant>,
    pub(crate) blink_from: Instant,
    /// Scroll this frame that no widget used yet.
    pub(crate) scroll: ScrollInput,
    /// The axis a trackpad or finger gesture keeps to.
    scroll_lock: AxisLock,
    /// The fraction of a step a stepping control has not used yet.
    pub(crate) step_carry: StepCarry,
    pub(crate) path: Path,
    pub(crate) scratch: String,
    /// Filled again for each gradient drawn, so none allocates.
    pub(crate) ramp: Arc<LinearGradient>,
    pub(crate) probe: String,
    measures: HashMap<u64, (TextMetrics, bool), FastBuild>,
    pub(crate) fonts: Option<Rc<Fonts>>,
    pub(crate) tip: Tip,
    pub(crate) bar: BarState,
    pub(crate) tokens: Tokens,
    pub(crate) cursor: CursorIcon,
    pub(crate) ime_area: Option<Rect>,
    /// The focused field hides what is typed: the input method stays out of it.
    pub(crate) ime_secure: bool,
    /// That field takes only Latin input sources.
    pub(crate) ime_latin: bool,
    /// The focused field is read-only: no composing, no on-screen keyboard.
    pub(crate) ime_read_only: bool,
    pub(crate) ime_text: ImeText,
    /// A field took its composition as focus left: the window's input method drops its copy.
    pub(crate) ime_finish: bool,
    /// What a field took that way, where ending the input method's composition commits its copy
    /// rather than dropping it (GTK): that copy, coming as the next text, is not typed again.
    ime_echo: Option<String>,
    pub(crate) changed: bool,
    pub(crate) wants_frame: bool,
    pub(crate) wake_at: Option<Instant>,
    sent: (CursorIcon, Option<Rect>, Option<bool>),
    sent_password: PasswordInput,
    keyboard: Option<KeyboardState>,
    /// Whether easing follows the system's reduced motion setting, until the app sets its own.
    motion_follows_system: bool,
}

impl<Id: WidgetId> Default for UiState<Id> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Id: WidgetId> UiState<Id> {
    /// Creates an empty state with nothing focused or hovered. Easing follows the system's
    /// reduced motion setting; see [`Self::set_reduced_motion`].
    ///
    /// ```
    /// use aurea::ui::UiState;
    ///
    /// let state = UiState::<u8>::new();
    /// assert!(!state.has_focus());
    /// ```
    pub fn new() -> Self {
        // tests ease the same on every machine, and headless drawing may be on any thread
        let follow = !cfg!(test) && is_ui_thread();
        let mut tweens = Tweens::new();
        tweens.set_instant(follow && is_motion_reduced());
        let (double_click_time, double_click_slop) = if follow {
            double_click()
        } else {
            (Duration::from_millis(500), 4.0)
        };
        Self {
            tweens,
            accessibility: None,
            accessibility_snapshots: false,
            pointer: None,
            pointer_kind: PointerKind::Mouse,
            window_focused: true,
            modifiers: Modifiers::default(),
            sticky_modifiers: Modifiers::default(),
            pointer_events: Vec::new(),
            pointer_down: false,
            touch_scrolling: cfg!(any(target_os = "ios", target_os = "android")),
            scroll_drag: None,
            scroll_fling: None,
            drag_from: None,
            drag: Drag::default(),
            scroll_hits: HashMap::new(),
            last_scroll_hits: HashMap::new(),
            shields: Vec::new(),
            last_shields: Vec::new(),
            formatted: String::new(),
            touch_mode: false,
            window_touch: false,
            lifted: None,
            typed: Vec::new(),
            typed_targets: Vec::new(),
            escaped: false,
            text_submitted: false,
            text_cancelled: false,
            hits: Vec::new(),
            track_early: Vec::new(),
            duplicates: Duplicates::default(),
            last_hits: Vec::new(),
            hit_grid: HitGrid::default(),
            order: Vec::new(),
            last_order: Vec::new(),
            tab_places: TabPlaces::default(),
            hot: None,
            moved_under: 0,
            active: None,
            focus: None,
            focus_visible: false,
            scopes: HashMap::new(),
            keyboard_last: !is_touch(),
            focus_seen: false,
            caret_end: None,
            pulling: false,
            press_from: None,
            press_moved: false,
            last_click: None,
            double_click_time,
            double_click_slop,
            double_click_follows_system: follow,
            double_pending: None,
            double_clicked: Vec::new(),
            clicked: Vec::new(),
            pointer_clicked: Vec::new(),
            click_at: None,
            released_at: None,
            let_go: None,
            press: None,
            secondary: None,
            middle: None,
            popup: Popup::default(),
            beside: Beside::default(),
            edit_labels: EditMenuLabels::default(),
            clip: None,
            edit: TextEdit::new(),
            edit_for: None,
            edits: HashMap::new(),
            editing: HashMap::new(),
            edit_seen: HashMap::new(),
            blink_from: clock::now(),
            scroll: ScrollInput::default(),
            scroll_lock: AxisLock::default(),
            step_carry: StepCarry::default(),
            path: Path::new(),
            scratch: String::new(),
            ramp: Arc::new(LinearGradient::new(Point::default(), Point::default())),
            probe: String::new(),
            measures: HashMap::default(),
            fonts: None,
            tip: Tip::default(),
            bar: BarState::default(),
            tokens: Tokens::new(),
            cursor: CursorIcon::Default,
            ime_area: None,
            ime_secure: false,
            ime_latin: false,
            ime_read_only: false,
            ime_text: ImeText::default(),
            trap_focus: false,
            modal_back: None,
            modal_live: false,
            trap_to: None,
            modals: 0,
            last_modals: 0,
            late: Late::default(),
            entered: None,
            tracking: 0.0,
            ime_finish: false,
            ime_echo: None,
            changed: false,
            wants_frame: false,
            wake_at: None,
            sent: (CursorIcon::Default, None, None),
            sent_password: PasswordInput::None,
            keyboard: None,
            motion_follows_system: follow,
        }
    }

    /// Values jump to their targets instead of easing. By default this follows
    /// [`crate::platform::is_motion_reduced`], read again when the window gains focus or the system theme
    /// changes; setting it here stops that.
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.motion_follows_system = false;
        self.tweens.set_instant(reduced);
    }

    /// How long after a click, and how far from it in logical pixels, a second one still makes a
    /// double click. By default this follows [`crate::platform::double_click`], read again with the motion
    /// setting; setting it here stops that.
    pub fn set_double_click(&mut self, time: Duration, distance: f32) {
        self.double_click_follows_system = false;
        self.double_click_time = time;
        self.double_click_slop = distance;
    }

    /// The design tokens every widget and app drawing follows from now on.
    pub fn set_tokens(&mut self, tokens: Tokens) {
        self.tokens = tokens;
    }

    /// Modifiers latched from an on-screen strip, for touch where no key is held. They are merged
    /// into every modifiers read until set back to none.
    pub fn set_sticky_modifiers(&mut self, mods: Modifiers) {
        self.sticky_modifiers = mods;
    }

    /// The modifiers set by [`Self::set_sticky_modifiers`].
    pub fn sticky_modifiers(&self) -> Modifiers {
        self.sticky_modifiers
    }

    /// Held modifiers OR'd with the sticky ones.
    pub(crate) fn with_sticky(&self, held: Modifiers) -> Modifiers {
        Modifiers {
            shift: held.shift || self.sticky_modifiers.shift,
            ctrl: held.ctrl || self.sticky_modifiers.ctrl,
            alt: held.alt || self.sticky_modifiers.alt,
            meta: held.meta || self.sticky_modifiers.meta,
        }
    }

    /// Modifiers held now, with the sticky ones.
    pub(crate) fn merged_modifiers(&self) -> Modifiers {
        self.with_sticky(self.modifiers)
    }

    fn follow_system_motion(&mut self) {
        if !is_ui_thread() {
            return;
        }
        if self.motion_follows_system {
            self.tweens.set_instant(is_motion_reduced());
        }
        if self.double_click_follows_system {
            (self.double_click_time, self.double_click_slop) = double_click();
        }
    }

    /// Takes one window event, in the canvas's coordinates.
    pub fn handle(&mut self, event: &WindowEvent) -> bool {
        self.follow_window_touch();
        if self.touch_mode {
            return self.handle_as_touch(event);
        }
        self.handle_plain(event)
    }

    /// Makes the mouse act as one finger, for trying a touch layout at a desk: no hover, a lift
    /// leaves the pointer nowhere, and dragging scrolls. Pair it with [`Theme::touch`] and
    /// `aurea::platform::simulate_screen` for the insets. Gestures of more fingers aren't simulated.
    pub fn set_touch_mode(&mut self, on: bool) {
        self.touch_mode = on;
        self.touch_scrolling =
            on || self.window_touch || cfg!(any(target_os = "ios", target_os = "android"));
    }

    /// A window's touch mode (see `Window::set_touch_mode`) turns on touch scrolling as well,
    /// for the touches it sends.
    fn follow_window_touch(&mut self) {
        let any = is_touch_active() && !is_touch();
        if any != self.window_touch {
            self.window_touch = any;
            self.set_touch_mode(self.touch_mode);
        }
    }

    fn handle_as_touch(&mut self, event: &WindowEvent) -> bool {
        let held = self.pointer_down;
        if matches!(event, WindowEvent::MouseMove { .. }) && !held {
            return false;
        }
        let redraw = self.handle_plain(event);
        self.pointer_kind = PointerKind::Touch;
        if matches!(event, WindowEvent::MouseButton { pressed: false, .. }) {
            return self.handle_plain(&WindowEvent::MouseExited) || redraw;
        }
        redraw
    }

    fn handle_plain(&mut self, event: &WindowEvent) -> bool {
        match event {
            WindowEvent::KeyInput { pressed: true, .. } => self.keyboard_last = true,
            WindowEvent::MouseButton { pressed: true, .. } => {
                self.keyboard_last = false;
                self.tip.long_pressed = false;
            }
            WindowEvent::LongPress { .. } => {
                self.keyboard_last = false;
                self.tip.long_pressed = true;
            }
            _ => {}
        }
        self.handle_event(event)
    }

    /// The kind of the last pointer input handled: a mouse, a finger or a pen.
    pub fn pointer_kind(&self) -> PointerKind {
        self.pointer_kind
    }

    /// Whether any canvas popup is open, including dropdowns and context menus.
    pub fn is_popup_open(&self) -> bool {
        self.popup.is_open()
    }

    /// Old name of [`is_popup_open`](Self::is_popup_open).
    #[deprecated(since = "0.2.0", note = "use `is_popup_open`")]
    pub fn popup_open(&self) -> bool {
        self.is_popup_open()
    }

    /// Routes input to the UI and separately reports whether it needs repainting.
    ///
    /// ```
    /// use aurea::ui::UiState;
    /// use aurea::WindowEvent;
    /// let mut state = UiState::<u32>::new();
    /// let event = WindowEvent::Focused;
    /// let input = state.handle_input(&event);
    /// if input.redraw {
    ///     // Request a redraw of this canvas.
    /// }
    /// if !input.consumed {
    ///     // Route the event to application tools or window handling.
    /// }
    /// ```
    pub fn handle_input(&mut self, event: &WindowEvent) -> InputResponse {
        let focused =
            matches!(event, WindowEvent::KeyInput { .. }) && self.pending_focus().is_some();
        let text_focused = matches!(
            event,
            WindowEvent::TextInput { .. }
                | WindowEvent::ImePreedit { .. }
                | WindowEvent::ImeSelect { .. }
        ) && takes_text(self.pending_sense());
        let captured = self.active.is_some()
            || self.pointer_events.last().is_some_and(
                |(_, event)| matches!(event, Pointer::Press(at, ..) if self.hit_at(*at).is_some()),
            );
        let popup = self.is_popup_open();
        let redraw = self.handle(event);
        let consumed = match event {
            WindowEvent::MouseMove { .. } => popup || captured || self.hot.is_some(),
            WindowEvent::MouseButton { x, y, .. } => {
                popup || captured || self.hit_at(point(*x, *y)).is_some()
            }
            WindowEvent::Scroll(_) | WindowEvent::RawMouseMotion { .. } => {
                popup || captured || self.pointer.is_some_and(|at| self.hit_at(at).is_some())
            }
            WindowEvent::KeyInput { key, modifiers, .. } => {
                let mods = self.with_sticky(*modifiers);
                self.window_focused
                    && (popup
                        || focused
                        || (*key == KeyCode::Tab
                            && !mods.ctrl
                            && !mods.alt
                            && !self.last_order.is_empty()))
            }
            WindowEvent::TextInput { .. }
            | WindowEvent::ImePreedit { .. }
            | WindowEvent::ImeSelect { .. } => popup || text_focused,
            WindowEvent::Pen(sample) => {
                popup || captured || self.hit_at(point(sample.x, sample.y)).is_some()
            }
            _ => false,
        };
        InputResponse { consumed, redraw }
    }

    fn update_input_source(&mut self, event: &WindowEvent) {
        if matches!(event, WindowEvent::Focused | WindowEvent::Unfocused) {
            self.accessibility_focused(matches!(event, WindowEvent::Focused));
        }
        match event {
            WindowEvent::MouseMove { pointer, .. } | WindowEvent::MouseButton { pointer, .. } => {
                self.pointer_kind = *pointer;
            }
            WindowEvent::Pen(_) => self.pointer_kind = PointerKind::Pen,
            _ => {}
        }
    }

    fn handle_event(&mut self, event: &WindowEvent) -> bool {
        if !self.window_focused
            && matches!(
                event,
                WindowEvent::KeyInput { .. }
                    | WindowEvent::TextInput { .. }
                    | WindowEvent::ImePreedit { .. }
                    | WindowEvent::ImeSelect { .. }
            )
        {
            return false;
        }
        self.update_input_source(event);
        // keys carry the modifiers too: Shift pressed with no pointer moving since is still held
        let mut drag_alters = false;
        if let WindowEvent::KeyInput { modifiers, .. } = event {
            // Shift and the like change what a held drag does
            drag_alters = self.active.is_some() && self.modifiers != *modifiers;
            self.modifiers = *modifiers;
        }
        match event {
            WindowEvent::MouseMove {
                x, y, modifiers, ..
            } => {
                self.modifiers = *modifiers;
                self.pointer_moved(point(*x, *y))
            }
            WindowEvent::MouseExited => {
                self.pointer_down = false;
                let crossed = self.crosses_passive(self.pointer, None);
                self.pointer = None;
                mem::take(&mut self.hot).is_some() || crossed || self.active.is_some()
            }
            WindowEvent::MouseButton {
                button,
                pressed: true,
                x,
                y,
                modifiers,
                ..
            } if is_secondary(*button, *modifiers) => {
                let at = point(*x, *y);
                self.pointer = Some(at);
                self.queue_pointer(Pointer::Secondary(at));
                true
            }
            WindowEvent::MouseButton {
                button: MouseButton::Left,
                pressed,
                x,
                y,
                click_count,
                modifiers,
                ..
            } => {
                let at = point(*x, *y);
                self.pointer_down = *pressed;
                self.pointer = Some(at);
                self.modifiers = *modifiers;
                let event = if *pressed {
                    self.press_from = Some(at);
                    self.press_moved = false;
                    Pointer::Press(at, *click_count, self.merged_modifiers(), clock::now())
                } else {
                    Pointer::Release(at, self.press_moved, clock::now())
                };
                self.queue_pointer(event);
                true
            }
            WindowEvent::MouseButton {
                button: MouseButton::Middle,
                pressed: true,
                x,
                y,
                ..
            } => {
                let at = point(*x, *y);
                self.pointer = Some(at);
                self.queue_pointer(Pointer::Middle(at));
                self.hit_at(at).is_some()
            }
            WindowEvent::PressCancelled => {
                self.pointer_down = false;
                self.queue_pointer(Pointer::Cancel);
                true
            }
            WindowEvent::LongPress { x, y } => {
                let at = point(*x, *y);
                self.pointer = Some(at);
                self.hot = self.hit_at(at).map(|hit| hit.key);
                self.pointer_down = false;
                self.queue_pointer(Pointer::LongPress(at));
                true
            }
            WindowEvent::Scroll(scroll) => {
                // the next frame reads it, over a widget or not
                self.scroll.add(scroll, &mut self.scroll_lock);
                true
            }
            WindowEvent::KeyInput {
                key,
                pressed: true,
                modifiers,
            } => self.key(*key, self.with_sticky(*modifiers)) || drag_alters,
            WindowEvent::KeyInput { .. } => drag_alters,
            WindowEvent::TextInput { text } => self.text_input(Typed::Text(text.clone())),
            WindowEvent::ImePreedit { text, cursor } => {
                self.text_input(Typed::Preedit(text.clone(), *cursor))
            }
            WindowEvent::ImeSelect { from, to } => self.text_input(Typed::Select(*from, *to)),
            WindowEvent::Unfocused => {
                self.pointer_down = false;
                self.scroll_drag = None;
                self.window_focused = false;
                self.modifiers = Modifiers::default();
                self.active = None;
                self.drag.cancel();
                if self.popup.is_open() && !self.popup.is_held_card() {
                    self.focus = self.popup.close();
                }
                self.beside.close();
                // compositions stay: the next frame types them in, as when focus moves between
                // fields; the input method's own last commit is dropped with the input
                self.clear_input();
                true
            }
            WindowEvent::Focused => {
                self.window_focused = true;
                self.follow_system_motion();
                true
            }
            WindowEvent::ThemeChanged { .. } => {
                self.follow_system_motion();
                false
            }
            WindowEvent::KeyboardChanged(keys) => self.keyboard.replace(*keys) != Some(*keys),
            WindowEvent::DragPassing => true,
            _ => false,
        }
    }

    /// Queues a pointer event after the keys typed so far, so it is resolved in order with them.
    fn queue_pointer(&mut self, event: Pointer) {
        self.pointer_events.push((self.typed.len(), event));
    }

    /// The press under the pointer is gone: nothing it began is still held, dragged, clicked or
    /// paired into a double click.
    pub(crate) fn cancel_press(&mut self) {
        self.active = None;
        self.press = None;
        self.drag_from = None;
        self.double_pending = None;
        self.last_click = None;
    }

    fn pointer_moved(&mut self, at: Point) -> bool {
        let crossed = self.crosses_passive(self.pointer, Some(at));
        self.pointer = Some(at);
        if self.pointer_down
            && self
                .press_from
                .is_some_and(|from| at.distance_to(from) > DRAG_SLOP)
        {
            self.press_moved = true;
        }
        let under = self.hit_at(at).map(|hit| {
            let rests = hit.rests_in.is_some_and(|rect| rect.contains(at));
            (hit.key, hit.tracks_pointer && !rests)
        });
        let hot = under.map(|(key, _)| key);
        let tracks = under.is_some_and(|(_, tracks)| tracks);
        let changed = hot != self.hot;
        self.hot = hot;
        changed || tracks || crossed || self.active.is_some()
    }

    /// Whether the pointer going from `from` to `to` enters or leaves a passive hit of the last
    /// frame.
    fn crosses_passive(&self, from: Option<Point>, to: Option<Point>) -> bool {
        self.last_hits.iter().any(|hit| {
            hit.passive
                && from.is_some_and(|at| hit.rect.contains(at))
                    != to.is_some_and(|at| hit.rect.contains(at))
        })
    }

    fn key(&mut self, key: KeyCode, modifiers: Modifiers) -> bool {
        // Escape is queued even with nothing focused, for `escaped`; `handle_input` still reports
        // it unconsumed then.
        if self.pending_focus().is_none()
            && key != KeyCode::Tab
            && key != KeyCode::Escape
            && !self.popup.is_open()
        {
            return false;
        }
        self.typed.push(Typed::Key(key, modifiers));
        true
    }

    fn text_input(&mut self, typed: Typed) -> bool {
        if let Some(echo) = self.ime_echo.take() {
            match &typed {
                Typed::Text(text) if *text == echo => return true,
                // an empty composition comes before the copy
                Typed::Preedit(text, _) if text.is_empty() => self.ime_echo = Some(echo),
                _ => {}
            }
        }
        if (self.popup.is_open() && (!self.popup.is_card() || !self.popup.owns_focus(self.focus)))
            || !takes_text(self.pending_sense())
        {
            return false;
        }
        self.ime_text.renew();
        self.typed.push(typed);
        true
    }

    fn pending_focus(&self) -> Option<Key<Id>> {
        if !self.window_focused {
            return None;
        }
        if self.popup.is_open() {
            return self.focus;
        }
        let mut focus = self.focus;
        let mut start = 0;
        for (index, pointer) in &self.pointer_events {
            focus = self.focus_after_keys(focus, &self.typed[start..*index]);
            start = *index;
            if let Pointer::Press(at, ..) = pointer {
                focus = press_focus(focus, self.hit_at(*at).filter(|hit| hit.enabled));
            }
        }
        self.focus_after_keys(focus, &self.typed[start..])
    }

    fn focus_after_keys(&self, focus: Option<Key<Id>>, keys: &[Typed]) -> Option<Key<Id>> {
        keys.iter().fold(focus, |focus, typed| match typed {
            Typed::Key(KeyCode::Tab, modifiers)
                if !modifiers.ctrl && !modifiers.alt && !self.focus_keeps_tab(focus) =>
            {
                self.tab_focus(focus, modifiers.shift)
            }
            Typed::Key(KeyCode::Escape, _) if self.escape_leaves(focus) => None,
            _ => focus,
        })
    }

    /// Whether Escape takes the keyboard from `focus`. A text field keeps it, as
    /// [`Self::resolve_widget_key`] does, so text typed after Escape still reaches it.
    fn escape_leaves(&self, focus: Option<Key<Id>>) -> bool {
        let sense = focus.and_then(|key| self.hit_of(key)).map(|hit| hit.sense);
        !takes_text(sense)
    }

    fn pending_sense(&self) -> Option<Sense> {
        let focus = self.pending_focus()?;
        self.hit_of(focus).map(|hit| hit.sense)
    }

    /// The hit `key` had last frame.
    fn hit_of(&self, key: Key<Id>) -> Option<&Hit<Id>> {
        self.last_hits.iter().find(|hit| hit.key == key)
    }

    /// Whether `focus` asked last frame to keep Tab and Shift+Tab.
    fn focus_keeps_tab(&self, focus: Option<Key<Id>>) -> bool {
        focus
            .and_then(|key| self.hit_of(key))
            .is_some_and(|hit| hit.keeps_tab)
    }

    /// Marks the widget `key` drawn this frame as keeping Tab, or not, for its keyboard focus.
    pub(crate) fn keep_tab(&mut self, key: Key<Id>, keeps: bool) {
        if let Some(hit) = self.hits.iter_mut().rev().find(|hit| hit.key == key) {
            hit.keeps_tab = keeps;
        }
    }

    /// Marks the widget `key` as asking for a frame on every pointer move over it, whether it is
    /// already drawn this frame or drawn later in it.
    pub(crate) fn track_pointer(&mut self, key: Key<Id>) {
        match self.hits.iter_mut().rev().find(|hit| hit.key == key) {
            Some(hit) => hit.tracks_pointer = true,
            None => self.track_early.push(key),
        }
    }

    /// Notes that a widget with no hit keeps state under `key` at `rect`, for duplicate ids.
    pub(crate) fn claim(&mut self, key: Key<Id>, rect: Rect) {
        self.duplicates.claim(key, rect);
    }

    #[cfg(any(test, feature = "test-harness"))]
    pub(crate) fn duplicate_ids(&self) -> &[DuplicateId<Id>] {
        &self.duplicates.found
    }

    /// Marks the widget `key` drawn this frame as made of rows without hits of their own: a move
    /// over it asks for a frame unless it stays in `row`, the one the pointer is on.
    pub(crate) fn track_rows(&mut self, key: Key<Id>, row: Option<Rect>) {
        if let Some(hit) = self.hits.iter_mut().rev().find(|hit| hit.key == key) {
            hit.tracks_pointer = true;
            hit.rests_in = row;
        }
    }

    /// Adds a passive hit `key` at `rect`, and says whether the pointer rests on it last frame,
    /// with no hit drawn over it since.
    pub(crate) fn hover_test(&mut self, key: Key<Id>, rect: Rect) -> bool {
        let rect = self.clipped(rect);
        self.hits.push(Hit {
            rect,
            key,
            sense: Sense::Hover,
            enabled: true,
            focusable: false,
            keeps_focus: false,
            keeps_tab: false,
            tracks_pointer: false,
            rests_in: None,
            passive: true,
        });
        self.rests_on(key)
    }

    /// Whether the pointer is on the passive hit `key` of the last frame, with no hit drawn over it
    /// there and no other widget holding a press.
    fn rests_on(&self, key: Key<Id>) -> bool {
        if self.active.is_some_and(|held| held.id != key.id) {
            return false;
        }
        let Some(at) = self.pointer else {
            return false;
        };
        let Some(i) = self
            .last_hits
            .iter()
            .rposition(|hit| hit.passive && hit.key == key)
        else {
            return false;
        };
        self.last_hits[i].rect.contains(at) && self.hit_index_at(at).is_none_or(|top| top < i)
    }

    /// `rect` cut to the clip in force, empty where it lies outside.
    pub(crate) fn clipped(&self, rect: Rect) -> Rect {
        match self.clip {
            Some(clip) => rect
                .intersection(clip)
                .unwrap_or_else(|| Rect::new(rect.x, rect.y, 0.0, 0.0)),
            None => rect,
        }
    }

    /// Whether a text field has the keyboard, so the app should leave typing and editing shortcuts
    /// to it.
    pub fn is_text_focused(&self) -> bool {
        self.window_focused && self.focused_sense() == Some(Sense::Text)
    }

    /// Old name of [`is_text_focused`](Self::is_text_focused).
    #[deprecated(since = "0.2.0", note = "use `is_text_focused`")]
    pub fn text_focused(&self) -> bool {
        self.is_text_focused()
    }

    /// Declares the shortcut scopes part `part` of widget `id` is in, most specific first; none
    /// takes the declaration back. It stays until changed, so a widget needs it once.
    pub fn set_scopes(&mut self, id: Id, part: u16, scopes: &[Scope]) {
        let key = Key::new(id, part);
        if scopes.is_empty() {
            self.scopes.remove(&key);
        } else {
            self.scopes.insert(key, scopes.to_vec());
        }
    }

    /// The scopes the focused widget declared, for [`crate::input::keymap::Keymap::dispatch`];
    /// empty with no focus, and when the window lost the keyboard.
    pub fn focus_scopes(&self) -> &[Scope] {
        match self.focus {
            Some(key) if self.window_focused => self.scopes.get(&key).map_or(&[], Vec::as_slice),
            _ => &[],
        }
    }

    /// Whether anything has the keyboard.
    pub fn has_focus(&self) -> bool {
        self.window_focused && self.focus.is_some()
    }

    /// Takes the keyboard away from whatever has it.
    pub fn clear_focus(&mut self) {
        self.focus = None;
        self.wants_frame = true;
    }

    pub(crate) fn give_focus(&mut self, key: Option<Key<Id>>) {
        // what was drawn before this shows the old one
        self.changed |= self.focus != key;
        self.focus = key;
        self.focus_seen = key.is_some();
    }

    /// Keeps the keyboard on `key` this frame though nothing draws it, as for a tab scrolled out of
    /// view. Whether the window has the keyboard there.
    pub(crate) fn hold_focus(&mut self, key: Key<Id>) -> bool {
        let held = self.focus == Some(key);
        self.focus_seen |= held;
        held && self.window_focused
    }

    /// Gives the keyboard to part `part` of widget `id`, as if Tab had got there: a
    /// [`TextField`](crate::ui::TextField) selects all of its text, and a text area keeps its
    /// caret. Its ring shows only when the keyboard was the last thing used, so
    /// a finger or a click opening a card leaves none.
    pub fn focus(&mut self, id: Id, part: u16) {
        let key = Key::new(id, part);
        self.focus = Some(key);
        // Drawn earlier this frame: keep it at the frame's end. Drawn later, `interact` sees it.
        self.focus_seen = self.hits.iter().any(|hit| hit.key == key && hit.enabled);
        self.focus_visible = self.keyboard_last;
        self.wants_frame = true;
    }

    /// The editing state of text field `id` (part 0 of a `TextField` or `TextArea`), once it was
    /// focused: its caret, selection and undo, for an Edit menu. Changes go to the text the app
    /// passes in, and the field shows them next frame.
    pub fn text_edit(&mut self, id: Id, part: u16) -> Option<&mut TextEdit> {
        let key = Key::new(id, part);
        if self.edit_for == Some(key) {
            Some(&mut self.edit)
        } else {
            self.edits.get_mut(&key)
        }
    }

    /// Like [`Self::focus`], but a text field puts its caret at the end of its text instead of
    /// selecting all of it.
    pub fn focus_at_end(&mut self, id: Id, part: u16) {
        self.focus(id, part);
        self.caret_end = self.focus;
    }

    /// Whether another frame is needed now: something is easing, or a click changed what a
    /// widget shows. A blinking caret needs one only at [`Self::next_frame_at`].
    pub fn wants_frame(&self) -> bool {
        self.wants_frame
    }

    /// When the next frame is due even with nothing else going on: the caret's next blink, while a
    /// text field has the keyboard, or what [`crate::ui::Ui::wake_at`] asked for. Schedule it with
    /// `request_canvas_redraw_at`; the iOS and Android hosts do it themselves.
    pub fn next_frame_at(&self) -> Option<Instant> {
        match (self.next_blink_at(), self.wake_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn next_blink_at(&self) -> Option<Instant> {
        if !self.window_focused || !takes_text(self.focused_sense()) {
            return None;
        }
        caret_flip_in(true, clock::since(self.blink_from)).map(|wait| clock::now() + wait)
    }

    /// The pointer shape for what the pointer is over.
    pub fn cursor(&self) -> CursorIcon {
        self.cursor
    }

    /// Where a focused text field's caret is, for [`crate::Window::set_ime_cursor_area`], so an
    /// input method's window opens next to it.
    pub fn ime_area(&self) -> Option<Rect> {
        self.ime_area
    }

    /// Whether an input method may compose now: only where a field shows its caret, never in a
    /// password or a read-only field. Selecting and copying there still work.
    pub fn is_ime_allowed(&self) -> bool {
        self.ime_area.is_some() && !self.ime_secure && !self.ime_read_only
    }

    /// Old name of [`is_ime_allowed`](Self::is_ime_allowed).
    #[deprecated(since = "0.2.0", note = "use `is_ime_allowed`")]
    pub fn ime_allowed(&self) -> bool {
        self.is_ime_allowed()
    }

    /// What the keyboard types now, as the window last told; all off before it did.
    pub fn keyboard_state(&self) -> KeyboardState {
        self.keyboard.unwrap_or_default()
    }

    /// What the focused field lets type, for the window.
    pub(crate) fn password_input(&self) -> PasswordInput {
        match (self.ime_secure, self.ime_latin) {
            (false, _) => PasswordInput::None,
            (true, false) => PasswordInput::AnySource,
            (true, true) => PasswordInput::Latin,
        }
    }

    /// Tells `window` the pointer shape, the caret area for an input method and whether one may
    /// compose, the text around the caret, when any changed since the last call, and does what a
    /// [`WindowBar`](crate::ui::WindowBar) asked.
    pub fn sync_window(&mut self, window: &Window) {
        if self.cursor != self.sent.0 {
            match window.set_cursor(self.cursor) {
                Ok(()) => self.sent.0 = self.cursor,
                Err(e) => log::debug!("cursor: {e}"),
            }
        }
        if self.ime_area != self.sent.1 {
            if let Some(area) = self.ime_area
                && let Err(e) = window.set_ime_cursor_area(area)
            {
                log::debug!("input method area: {e}");
            }
            self.sent.1 = self.ime_area;
        }
        self.ime_text.sync(window);
        self.sync_ime(window);
        self.sync_keyboard(window);
        self.sync_bar(window);
        self.sync_drag(window);
    }

    /// Lets a drag go on over the app's other windows.
    fn sync_drag(&mut self, window: &Window) {
        self.drag.join(window.handle());
        if self.drag.is_carried() {
            self.wants_frame |= self.drag.carry(under_pointer());
        }
    }

    /// Whether an input method may compose in `window`, and whether it must drop its composition
    /// because a field has taken the text.
    fn sync_ime(&mut self, window: &Window) {
        let allowed = self.is_ime_allowed();
        if self.sent.2 != Some(allowed) {
            match window.set_ime_allowed(allowed) {
                Ok(()) => self.sent.2 = Some(allowed),
                Err(e) => log::debug!("input method on or off: {e}"),
            }
        }
        if mem::take(&mut self.ime_finish)
            && let Err(e) = ime::end_composition(window.handle())
        {
            log::debug!("input method finish: {e}");
        }
    }

    /// What the password field with focus takes, and the keyboard's state when no event told it yet.
    fn sync_keyboard(&mut self, window: &Window) {
        let input = self.password_input();
        if self.sent_password != input {
            match keyboard::set_password_input(window.handle(), input) {
                Ok(()) => self.sent_password = input,
                Err(e) => log::debug!("password input: {e}"),
            }
        }
        if self.keyboard.is_none() {
            // told to all windows when it is news, so that the next change is too
            keyboard::changed();
            let now = window.keyboard_state();
            self.keyboard = Some(now);
            self.wants_frame |= now != KeyboardState::default();
        }
    }

    /// A widget typed its composition `composed` in as keyboard focus left it: the window's input
    /// method is told to end its own copy at the next [`Self::sync_window`].
    pub(crate) fn finish_composition(&mut self, composed: &str) {
        self.ime_finish = true;
        // GTK's reset commits the copy on some input methods (fcitx5); the others drop it
        if cfg!(target_os = "linux") {
            self.ime_echo = Some(composed.to_owned());
        }
    }

    /// Scroll since the last frame that no widget used, in logical pixels, x right and y up
    /// positive. A wheel click counts as one line of the user's setting.
    pub fn scroll_delta(&self) -> Point {
        let line = wheel_line_pixels();
        let (x, y) = self.scroll.pixels((line, line));
        Point::new(x, y)
    }

    /// Old form of [`scroll_delta`](Self::scroll_delta).
    #[deprecated(since = "0.2.0", note = "use `scroll_delta`")]
    pub fn wheel(&self) -> (f32, f32) {
        let delta = self.scroll_delta();
        (delta.x, delta.y)
    }

    fn hit_at(&self, at: Point) -> Option<&Hit<Id>> {
        self.hit_index_at(at).map(|i| &self.last_hits[i])
    }

    /// Where in the last frame's hits the topmost one under `at` is, passive ones aside.
    fn hit_index_at(&self, at: Point) -> Option<usize> {
        let hits = &self.last_hits;
        let found = |i: &u32| {
            let hit = &hits[*i as usize];
            (!hit.passive && !hit.rect.is_empty() && hit.rect.contains(at)).then_some(*i)
        };
        match self.hit_grid.candidates(at) {
            None => hits
                .iter()
                .rposition(|hit| !hit.passive && !hit.rect.is_empty() && hit.rect.contains(at)),
            Some((cell, big)) => {
                let last = |list: &[u32]| list.iter().rev().find_map(found);
                last(cell).max(last(big)).map(|i| i as usize)
            }
        }
    }

    /// Whether the scroll area `key` may take the wheel at `at`: the topmost hit there last frame
    /// was drawn inside it, so a card drawn over it keeps the wheel. An area the last frame did
    /// not scroll goes by `at` alone.
    pub(crate) fn wheel_reaches(&self, key: Key<Id>, at: Point) -> bool {
        let Some(range) = self.last_scroll_hits.get(&key) else {
            return true;
        };
        self.hit_index_at(at).is_some_and(|i| range.contains(&i))
    }

    /// Whether `key` is hovered at `at`: the topmost hit there is `key` or part of what `key`
    /// scrolls, and no other widget holds a press.
    pub(crate) fn hovers(&self, key: Key<Id>, at: Point) -> bool {
        if self.active.is_some_and(|held| held.id != key.id) {
            return false;
        }
        let Some(i) = self.hit_index_at(at) else {
            return false;
        };
        self.last_hits[i].key == key
            || self
                .last_scroll_hits
                .get(&key)
                .is_some_and(|range| range.contains(&i))
    }

    pub(crate) fn begin(&mut self, theme: &Theme) {
        self.wake_at = None;
        self.wants_frame = false;
        if !self.fonts.as_ref().is_some_and(|f| f.matches(theme)) {
            self.fonts = Some(Rc::new(Fonts::new(theme)));
        }
        self.changed = false;
        self.drag.begin_frame();
        self.accessibility_begin();
        self.popup.begin_frame();
        self.beside.begin_frame();
        self.bar.begin();
        self.resolve_keys();
        if let Some(at) = self.pointer {
            self.hot = self.hit_at(at).map(|hit| hit.key);
        }
        self.order.clear();
        self.tab_places.begin();
        self.hits.clear();
        self.track_early.clear();
        self.duplicates.begin();
        self.scroll_hits.clear();
        if let Some(drag) = &mut self.scroll_drag {
            drag.seen = false;
        }
        self.tweens.frame_at(clock::now());
        self.cursor = CursorIcon::Default;
        self.ime_area = None;
        self.ime_secure = false;
        self.ime_latin = false;
        self.ime_read_only = false;
        self.ime_text.begin();
        self.tip.anchor = None;
        self.tip.held_off = false;
        self.clip = None;
        self.focus_seen = false;
        self.pulling = false;
    }

    /// A press at `at` closes what is open beside its owner, unless it lands on it.
    fn beside_press(&mut self, at: Point) {
        let hit = self.hit_at(at).map(|hit| hit.key.id);
        if self.beside.press(at, hit) {
            self.changed = true;
        }
    }

    fn resolve_pointer(&mut self, event: Pointer) {
        match event {
            Pointer::Secondary(at) => {
                self.beside_press(at);
                if self.popup.is_held_card() {
                    if self.popup.is_backdrop(self.hit_at(at).map(|hit| hit.key)) {
                        self.popup.close_asked = true;
                        self.changed = true;
                    }
                } else if self.popup.is_open() {
                    self.popup.close();
                }
                self.secondary = self
                    .hit_at(at)
                    .filter(|hit| hit.enabled)
                    .map(|hit| (hit.key, at));
            }
            Pointer::Middle(at) => {
                self.middle = self.hit_at(at).filter(|hit| hit.enabled).map(|hit| hit.key);
            }
            Pointer::Cancel => {
                self.drag.cancel();
                self.cancel_press();
            }
            Pointer::LongPress(at) => {
                self.cancel_press();
                self.resolve_pointer(Pointer::Secondary(at));
            }
            Pointer::Press(at, clicks, modifiers, when) => {
                self.beside_press(at);
                let hit = self.hit_at(at).copied().filter(|hit| hit.enabled);
                let previous = self.last_click.take();
                self.double_pending = hit.and_then(|hit| {
                    previous
                        .filter(|(key, from, last)| {
                            *key == hit.key
                                && from.distance_to(at) <= self.double_click_slop
                                && when.saturating_duration_since(*last) <= self.double_click_time
                        })
                        .map(|_| hit.key)
                });
                self.active = hit.map(|hit| hit.key);
                self.focus = press_focus(self.focus, hit.as_ref());
                self.focus_visible = false;
                self.drag_from = hit.map(|hit| (hit.key, at, false));
                if let Some(hit) = hit {
                    self.press = Some(Press {
                        key: hit.key,
                        at,
                        clicks,
                        modifiers,
                    });
                }
            }
            Pointer::Release(at, moved, when) => {
                self.released_at = Some(at);
                self.drag.release(at);
                let under = self.hit_at(at).map(|hit| hit.key);
                let pending = self.double_pending.take();
                let owner = self.active.take();
                self.let_go = owner.map(|active| (active, at));
                if let Some(active) = owner
                    && under == Some(active)
                {
                    self.clicked.push(active);
                    self.pointer_clicked.push(active);
                    self.click_at = Some(at);
                    if !moved {
                        if pending == Some(active) {
                            self.double_clicked.push(active);
                        } else {
                            self.last_click = Some((active, at, when));
                        }
                    }
                }
            }
        }
    }

    fn resolve_keys(&mut self) {
        let mut typed = mem::take(&mut self.typed);
        let mut pointer_events = mem::take(&mut self.pointer_events);
        let mut pointers = pointer_events.drain(..).peekable();
        self.typed_targets.clear();
        let mut index = 0;
        typed.retain(|typed| {
            while pointers.peek().is_some_and(|(at, _)| *at <= index) {
                if let Some((_, event)) = pointers.next() {
                    self.resolve_pointer(event);
                }
            }
            index += 1;
            if let Typed::Key(key, modifiers) = typed
                && self.resolve_key(*key, *modifiers)
            {
                return false;
            }
            self.typed_targets.push(self.focus);
            true
        });
        for (_, event) in pointers {
            self.resolve_pointer(event);
        }
        self.pointer_events = pointer_events;
        self.typed = typed;
    }

    fn resolve_key(&mut self, key: KeyCode, modifiers: Modifiers) -> bool {
        // Escape drops a drag in flight; nothing else takes it that frame
        if key == KeyCode::Escape && self.drag.live() {
            self.drag.cancel();
            self.cancel_press();
            return true;
        }
        if self.popup.is_card() {
            if key == KeyCode::Escape && self.popup.held {
                self.popup.close_asked = true;
                self.changed = true;
                // a text field in the card still cancels its edit
                return !takes_text(self.focused_sense());
            }
            if key == KeyCode::Escape {
                self.focus = self.popup.close();
                self.focus_visible = true;
                self.changed = true;
                return true;
            }
            if key == KeyCode::Tab && !modifiers.ctrl && !modifiers.alt {
                self.focus = self.popup.next_focus(self.focus, modifiers.shift);
                self.focus_visible = true;
                return true;
            }
            if !self.popup.owns_focus(self.focus) {
                return true;
            }
        } else if self.popup.is_open() {
            if key == KeyCode::Tab {
                self.last_order
                    .retain(|key| !self.popup.owns_menu_part(*key));
            }
            let (used, closed) = self.popup.key(key);
            if let Some(focus) = closed {
                self.focus = focus;
                self.focus_visible = true;
                self.changed = true;
            }
            if used || closed.is_none() {
                return true;
            }
        }
        self.resolve_widget_key(key, modifiers)
    }

    fn resolve_widget_key(&mut self, key: KeyCode, modifiers: Modifiers) -> bool {
        let sense = self.focused_sense();
        match key {
            KeyCode::Tab
                if !modifiers.ctrl && !modifiers.alt && !self.focus_keeps_tab(self.focus) =>
            {
                self.move_focus(modifiers.shift);
                true
            }
            KeyCode::Enter | KeyCode::Space if sense == Some(Sense::Click) => {
                self.clicked.extend(self.focus);
                if key == KeyCode::Enter {
                    self.entered = self.focus;
                }
                true
            }
            KeyCode::Escape if !takes_text(sense) => {
                self.tip.dismissed = self.tip.since.map(|(rect, _)| rect);
                self.escaped = true;
                self.focus = None;
                true
            }
            _ => false,
        }
    }

    /// Whether what has focus takes typing, own editor or not: what a touch host raises the
    /// on-screen keyboard for. A read-only field takes none.
    #[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
    pub(crate) fn wants_keyboard(&self) -> bool {
        !self.ime_read_only && matches!(self.focused_sense(), Some(Sense::Text | Sense::Typing))
    }

    /// How far a scroll area showing `view` should move for the focused field to clear a
    /// keyboard `height` tall on a canvas `canvas` tall. Asks once per field and keyboard, so the
    /// user can still scroll away after.
    pub(crate) fn keyboard_lift(&mut self, view: Rect, canvas: f32, height: f32) -> Option<f32> {
        if height <= 0.0 {
            self.lifted = None;
            return None;
        }
        let focus = self.focus?;
        let field = self.hit_of(focus)?.rect;
        if !view.contains(field.center()) || self.lifted == Some((focus, height.to_bits())) {
            return None;
        }
        self.lifted = Some((focus, height.to_bits()));
        const ROOM: f32 = 8.0;
        let over = field.bottom() + ROOM - (canvas - height);
        (over > 0.0).then_some(over)
    }

    fn focused_sense(&self) -> Option<Sense> {
        let focus = self.focus?;
        self.hit_of(focus).map(|hit| hit.sense)
    }

    fn move_focus(&mut self, back: bool) {
        self.focus = self.tab_focus(self.focus, back);
        self.focus_visible = true;
    }

    fn tab_focus(&self, focus: Option<Key<Id>>, back: bool) -> Option<Key<Id>> {
        let order = &self.last_order;
        if order.is_empty() {
            return focus;
        }
        let at = focus.and_then(|f| order.iter().position(|k| *k == f));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => order.len() - 1,
            (Some(i), false) => (i + 1) % order.len(),
            (Some(i), true) => (i + order.len() - 1) % order.len(),
        };
        order.get(next).copied()
    }

    /// Drops edit state for fields not drawn for [`KEEP_EDITS_FOR`], and the stalest past
    /// [`KEEP_EDITS`].
    fn forget_old_edits(&mut self) {
        let now = clock::now();
        for hit in &self.hits {
            let kept = self.edits.contains_key(&hit.key)
                || self.editing.contains_key(&hit.key)
                || self.edit_for == Some(hit.key);
            if kept {
                self.edit_seen.insert(hit.key, now);
            }
        }
        let seen = &mut self.edit_seen;
        for key in self.edits.keys().chain(self.editing.keys()) {
            seen.entry(*key).or_insert(now);
        }
        seen.retain(|_, at| now.duration_since(*at) < KEEP_EDITS_FOR);
        // Fields drawn this frame always keep theirs; of the rest, the stalest go first.
        let mut unseen: Vec<(Instant, Key<Id>)> = seen
            .iter()
            .filter(|(_, at)| **at < now)
            .map(|(key, at)| (*at, *key))
            .collect();
        if unseen.len() > KEEP_EDITS {
            let extra = unseen.len() - KEEP_EDITS;
            unseen.select_nth_unstable_by_key(extra - 1, |(at, _)| *at);
            for (_, key) in &unseen[..extra] {
                seen.remove(key);
            }
        }
        self.edits.retain(|key, _| seen.contains_key(key));
        self.editing.retain(|key, _| seen.contains_key(key));
    }

    /// Whether `point` is on something the last frame marked with [`crate::ui::Ui::shield`].
    /// For an app deciding what a press means before it draws.
    pub fn is_shielded(&self, point: Point) -> bool {
        self.last_shields.iter().any(|rect| rect.contains(point))
    }

    /// Old name of [`is_shielded`](Self::is_shielded).
    #[deprecated(since = "0.2.0", note = "use `is_shielded`")]
    pub fn shielded(&self, point: Point) -> bool {
        self.is_shielded(point)
    }

    /// Keeps the keyboard with a modal that drew its widgets after `first` in the order: what
    /// was drawn before leaves the Tab order, and the keyboard goes to `fallback` unless a widget
    /// of the modal or an open popup has it.
    pub(crate) fn trap(&mut self, first: usize, fallback: Option<Key<Id>>) {
        self.order.drain(..first);
        self.trap_focus = false;
        self.modal_live = true;
        if self.modal_back.is_none() {
            self.modal_back = Some(self.focus.filter(|f| !self.order.contains(f)));
        }
        // settled at frame end: a modal drawn over this one takes it instead
        self.trap_to = Some(fallback);
    }

    /// Counts a modal drawn now, and says whether Escape and Enter are for it: the topmost of the
    /// last frame, which is what was seen when they were pressed.
    pub(crate) fn modal_on_top(&mut self) -> bool {
        self.modals += 1;
        let on_top = self.modals == self.last_modals;
        if on_top {
            let late = mem::take(&mut self.late);
            self.escaped |= late.escape;
            self.text_submitted |= late.enter;
        }
        on_top
    }

    /// Keeps the Escape or Enter pressed for a modal that is gone for the one it was over.
    fn keep_late(&mut self, before: usize) {
        let gone = (1..before).contains(&self.last_modals);
        let lost = self.entered.is_some_and(|key| !self.order.contains(&key));
        self.late = Late {
            escape: gone && self.escaped,
            enter: gone && lost,
        };
        self.changed |= self.late.escape || self.late.enter;
    }

    /// Puts the keyboard in the topmost modal, if one is up. In a sheet its first widget has it,
    /// or none.
    fn settle_trap(&mut self) {
        let before = mem::replace(&mut self.last_modals, mem::take(&mut self.modals));
        self.keep_late(before);
        let sheet = mem::take(&mut self.trap_focus);
        if sheet {
            let first = self.order.first().copied();
            self.trap(0, first);
        }
        let Some(fallback) = self.trap_to.take() else {
            return;
        };
        let ours = self.focus.is_some_and(|f| self.order.contains(&f));
        if !ours && !self.is_popup_open() && (sheet || fallback.is_some()) {
            self.give_focus(fallback);
        }
    }

    /// A modal that trapped the keyboard is gone this frame: if it left the keyboard on a widget
    /// no longer drawn, it goes back to what had it before, when that is drawn, else to nothing.
    fn leave_modal(&mut self) {
        if mem::take(&mut self.modal_live) {
            return;
        }
        if let Some(back) = self.modal_back.take()
            && !self.focus_seen
        {
            self.give_focus(back.filter(|key| self.order.contains(key)));
        }
    }

    pub(crate) fn end(&mut self) {
        self.tab_places.arrange(&mut self.order);
        self.settle_trap();
        mem::swap(&mut self.shields, &mut self.last_shields);
        self.shields.clear();
        self.leave_modal();
        if !self.focus_seen {
            self.focus = None;
        }
        if self.caret_end != self.focus {
            self.caret_end = None;
        }
        if self.edit_for != self.focus {
            if let Some(key) = self.edit_for.take() {
                self.edits.insert(key, mem::take(&mut self.edit));
            }
            if let Some(key) = self.focus
                && let Some(edit) = self.edits.remove(&key)
            {
                self.edit = edit;
                self.edit_for = Some(key);
            }
        }
        if self.scroll_fling.is_some_and(|f| !f.seen) {
            self.scroll_fling = None;
        }
        if let Some(f) = &mut self.scroll_fling {
            f.seen = false;
        }
        if let Some(drag) = self.scroll_drag
            && (!drag.seen || !self.pointer_down)
        {
            // a flick goes on after the finger leaves
            self.scroll_fling = (drag.dragging && drag.seen)
                .then(|| drag.throw.release(clock::now(), self.tweens.is_instant()))
                .flatten()
                .map(|fling| ScrollFling {
                    owner: drag.owner,
                    fling,
                    seen: false,
                });
            self.scroll_drag = None;
        }
        mem::swap(&mut self.scroll_hits, &mut self.last_scroll_hits);
        self.forget_old_edits();
        mem::swap(&mut self.hits, &mut self.last_hits);
        self.hit_grid
            .build(self.last_hits.iter().map(|hit| hit.rect));
        self.look_under_pointer();
        mem::swap(&mut self.order, &mut self.last_order);
        self.accessibility_finish();
        if let Some(accepted) = self.drag.accepted() {
            self.cursor = super::drag::cursor(accepted);
        }
        self.changed |= self.drag.finish_frame();
        self.wants_frame |= self.tweens.is_busy() || self.changed || !self.clicked.is_empty();
        self.clear_input();
        self.measures.retain(|_, (_, used)| mem::take(used));
    }

    /// Asks for another frame when what this one drew put something else under the pointer, so it
    /// shows as hovered with no move. Not for ever: a widget that leaves the pointer when hovered
    /// would keep the app drawing.
    fn look_under_pointer(&mut self) {
        const MOST: u8 = 4;
        let hot = self
            .pointer
            .and_then(|at| self.hit_at(at))
            .map(|hit| hit.key);
        // the swap left the frame before in `hits`
        let resting = |now: &[Hit<Id>], before: &[Hit<Id>]| {
            let at = self.pointer?;
            let under = |hit: &&Hit<Id>| hit.passive && hit.rect.contains(at);
            let now = now.iter().filter(under).map(|hit| hit.key);
            Some(now.eq(before.iter().filter(under).map(|hit| hit.key)))
        };
        let same = resting(&self.last_hits, &self.hits).unwrap_or(true);
        if hot == self.hot && same {
            self.moved_under = 0;
            return;
        }
        self.hot = hot;
        if self.moved_under < MOST {
            self.moved_under += 1;
            self.changed = true;
        }
    }

    /// Drops what this frame's input left behind: queued keys and pointer events, clicks, presses
    /// and the wheel. Runs at frame end and when the window loses focus.
    fn clear_input(&mut self) {
        self.typed.clear();
        self.typed_targets.clear();
        self.pointer_events.clear();
        self.clicked.clear();
        self.pointer_clicked.clear();
        self.double_clicked.clear();
        self.click_at = None;
        self.released_at = None;
        self.let_go = None;
        self.escaped = false;
        self.entered = None;
        self.text_submitted = false;
        self.text_cancelled = false;
        self.press = None;
        self.secondary = None;
        self.middle = None;
        self.scroll = ScrollInput::default();
    }

    pub(crate) fn scroll_begin(&self) -> usize {
        self.hits.len()
    }

    pub(crate) fn scroll_end(&mut self, key: Key<Id>, start: usize) {
        self.scroll_hits.insert(key, start..self.hits.len());
    }

    pub(crate) fn scroll_origin(&self, key: Key<Id>, rect: Rect) -> Option<Point> {
        let press = self.press?;
        if !self.pointer_down || !rect.contains(press.at) || self.popup.is_open() {
            return None;
        }
        let (index, hit) = self
            .last_hits
            .iter()
            .enumerate()
            .rev()
            .find(|(_, hit)| !hit.passive && hit.enabled && hit.rect.contains(press.at))?;
        if matches!(hit.sense, Sense::Adjust | Sense::Text) {
            return None;
        }
        let owner = self
            .last_scroll_hits
            .iter()
            .filter(|(_, range)| range.contains(&index))
            .min_by_key(|(_, range)| range.len())
            .map(|(owner, _)| *owner);
        (owner == Some(key)).then_some(press.at)
    }

    pub(crate) fn interact(
        &mut self,
        key: Key<Id>,
        rect: Rect,
        sense: Sense,
        enabled: bool,
    ) -> Interaction {
        self.interact_with_focus(key, rect, sense, enabled, sense != Sense::Hover, false)
    }

    /// Like [`Self::interact`], taking focus only if `focusable`, and a press on it leaves focus
    /// where it is if `keeps_focus`.
    pub(crate) fn interact_with_focus(
        &mut self,
        key: Key<Id>,
        rect: Rect,
        sense: Sense,
        enabled: bool,
        focusable: bool,
        keeps_focus: bool,
    ) -> Interaction {
        // before the clip, so one widget asked twice under two clips is still one
        self.duplicates.claim(key, rect);
        let rect = self.clipped(rect);
        let enabled = enabled && rect.width > 0.0 && rect.height > 0.0;
        self.accessibility_register(key, rect, sense, enabled, focusable);
        let tracks_pointer = !self.track_early.is_empty() && self.track_early.contains(&key);
        self.hits.push(Hit {
            rect,
            key,
            sense,
            enabled,
            focusable,
            keeps_focus,
            keeps_tab: false,
            tracks_pointer,
            rests_in: None,
            passive: false,
        });
        if enabled && focusable {
            self.order.push(key);
            self.tab_places.add(key);
        }
        if self.focus == Some(key) {
            self.focus_seen = enabled;
        }
        let hovered = enabled && self.pointer.is_some_and(|at| self.hovers(key, at));
        let held = enabled && self.active == Some(key);
        if hovered || held {
            self.cursor = match sense {
                Sense::Text | Sense::Typing => CursorIcon::Text,
                Sense::Hover => self.cursor,
                Sense::Click | Sense::Adjust => CursorIcon::Pointer,
            };
        }
        let focused = self.window_focused && enabled && self.focus == Some(key);
        Interaction {
            hovered,
            held,
            clicked: enabled && self.clicked.contains(&key),
            double_clicked: enabled && self.double_clicked.contains(&key),
            secondary_clicked: enabled && self.secondary.is_some_and(|(k, _)| k == key),
            focused,
            focus_visible: focused && self.focus_visible,
            enabled,
        }
    }

    pub(crate) fn pointer(&self) -> Option<Point> {
        self.pointer
    }

    pub(crate) fn measure(
        &mut self,
        text: &str,
        font: &Font,
        measure: impl FnOnce() -> TextMetrics,
    ) -> TextMetrics {
        let mut hasher = FastHasher::default();
        text.hash(&mut hasher);
        fonts::generation().hash(&mut hasher);
        font.family.hash(&mut hasher);
        font.size.to_bits().hash(&mut hasher);
        font.weight.hash(&mut hasher);
        font.style.hash(&mut hasher);
        font.features.hash(&mut hasher);
        font.variations.len().hash(&mut hasher);
        for variation in &font.variations {
            variation.tag.hash(&mut hasher);
            variation.value.to_bits().hash(&mut hasher);
        }
        font.vertical.hash(&mut hasher);
        self.tracking.to_bits().hash(&mut hasher);
        let entry = self
            .measures
            .entry(hasher.finish())
            .or_insert_with(|| (measure(), true));
        entry.1 = true;
        entry.0
    }
}

/// How the input meets a widget this frame, from [`Ui::interact`].
///
/// [`Ui::interact`]: super::Ui::interact
///
/// ```rust,no_run
/// # use aurea::ui::{Sense, Ui};
/// # fn f(ui: &mut Ui<'_, u8>) -> aurea::AureaResult<()> {
/// let rect = aurea::Rect::new(20.0, 20.0, 80.0, 40.0);
/// let input = ui.interact(1, 0, rect, Sense::Click, true);
/// if input.hovered && input.clicked {
///     println!("clicked under the pointer");
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Interaction {
    /// The pointer is over it.
    pub hovered: bool,
    /// A press on it has not been let go yet.
    pub held: bool,
    /// It was clicked, or pressed from the keyboard, this frame.
    pub clicked: bool,
    /// It was clicked twice in quick succession, with no drag between, this frame.
    pub double_clicked: bool,
    /// The secondary button went down on it this frame, which asks for a context menu.
    pub secondary_clicked: bool,
    /// It has the keyboard.
    pub focused: bool,
    /// It has the keyboard and got it from the keyboard, so it should show a focus ring.
    pub focus_visible: bool,
    /// It takes input at all.
    pub enabled: bool,
}

fn point(x: f64, y: f64) -> Point {
    Point::new(to_f32(x), to_f32(y))
}

#[allow(clippy::cast_possible_truncation)]
fn to_f32(v: f64) -> f32 {
    v as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::PointerKind;

    use crate::ui::rig::{Rig, left_button, mouse_move};

    use std::thread::sleep;

    fn move_to(x: f64, y: f64) -> WindowEvent {
        WindowEvent::MouseMove {
            x,
            y,
            buttons: Default::default(),
            modifiers: Modifiers::default(),
            time: Default::default(),
            pointer: PointerKind::Mouse,
        }
    }

    #[test]
    fn a_tracked_hit_asks_for_a_frame_on_every_move_over_it() {
        let mut rig = Rig::<u8>::new((100, 100)).still();
        let tracked = Rect::new(0.0, 0.0, 50.0, 50.0);
        let plain = Rect::new(50.0, 0.0, 50.0, 50.0);
        rig.frame(|ui| {
            ui.interact(0, 0, tracked, Sense::Hover, true);
            ui.track_pointer(0, 0);
            ui.interact(1, 0, plain, Sense::Hover, true);
        });
        assert!(
            rig.send(mouse_move(10.0, 10.0, 0)),
            "entering the tracked hit"
        );
        assert!(
            rig.send(mouse_move(20.0, 20.0, 0)),
            "a move inside the tracked hit"
        );
        assert!(
            rig.send(mouse_move(60.0, 60.0, 0)),
            "entering the plain hit"
        );
        assert!(
            !rig.send(mouse_move(70.0, 70.0, 0)),
            "a move inside the plain hit"
        );
    }

    #[test]
    fn a_hover_test_is_false_under_a_hit_drawn_over_it() {
        let mut rig = Rig::<u8>::new((200, 120)).still();
        let row = Rect::new(10.0, 10.0, 80.0, 30.0);
        let canvas = Rect::new(0.0, 0.0, 200.0, 120.0);
        let draw = |rig: &mut Rig<u8>, card: bool| {
            rig.frame(|ui| {
                let rests = ui.hover_test(2, 0, row);
                if card {
                    ui.interact(3, 0, canvas, Sense::Hover, true);
                }
                rests
            })
        };
        rig.at(20.0, 20.0);
        draw(&mut rig, false);
        assert!(draw(&mut rig, false), "the pointer rests on it");
        draw(&mut rig, true);
        assert!(!draw(&mut rig, true), "a hit drawn over it since");
    }

    #[test]
    fn a_hover_test_leaves_the_press_to_the_widget_below() {
        let mut rig = Rig::<u8>::new((200, 120)).still();
        let row = Rect::new(10.0, 10.0, 80.0, 30.0);
        let draw = |rig: &mut Rig<u8>| {
            rig.frame(|ui| {
                let button = ui.interact(1, 0, row, Sense::Click, true);
                let rests = ui.hover_test(2, 0, row);
                (button.hovered, button.clicked, rests)
            })
        };
        rig.at(20.0, 20.0);
        draw(&mut rig);
        draw(&mut rig);
        rig.click(20.0, 20.0);
        let (hovered, clicked, rests) = draw(&mut rig);
        assert!(hovered, "the widget below stays hovered");
        assert!(clicked, "and gets the click");
        assert!(rests, "the test still holds");
    }

    #[test]
    fn a_hover_test_asks_for_a_frame_on_enter_and_leave() {
        let mut rig = Rig::<u8>::new((200, 120)).still();
        let probe = Rect::new(10.0, 10.0, 80.0, 30.0);
        rig.frame(|ui| ui.hover_test(2, 0, probe));
        assert!(rig.send(mouse_move(20.0, 20.0, 0)), "entering it");
        rig.frame(|ui| ui.hover_test(2, 0, probe));
        assert!(!rig.send(mouse_move(30.0, 25.0, 0)), "a move inside it");
        assert!(rig.send(mouse_move(150.0, 100.0, 0)), "leaving it");
        rig.frame(|ui| ui.hover_test(2, 0, probe));
        assert!(rig.send(mouse_move(20.0, 20.0, 0)), "entering it again");
        assert!(rig.send(WindowEvent::MouseExited), "the window left");
    }

    #[test]
    fn touch_mode_drops_hover_and_lifts_leave_nothing_hot() {
        use crate::window::{Modifiers, MouseButtons};
        let mut state = UiState::<u8>::new();
        state.set_touch_mode(true);
        let moved = WindowEvent::MouseMove {
            x: 5.0,
            y: 5.0,
            buttons: MouseButtons::default(),
            modifiers: Modifiers::default(),
            time: Duration::default(),
            pointer: PointerKind::Mouse,
        };
        assert!(!state.handle(&moved), "a mouse in the air is no finger");
        assert!(state.touch_scrolling);
        state.set_touch_mode(false);
        assert!(!state.touch_scrolling || cfg!(any(target_os = "ios", target_os = "android")));
    }

    #[test]
    fn a_field_under_the_keyboard_is_lifted_once() {
        let mut state = UiState::<u8>::new();
        let field = Key::new(1, 0);
        state.interact(
            field,
            Rect::new(10.0, 500.0, 100.0, 30.0),
            Sense::Text,
            true,
        );
        state.end();
        state.give_focus(Some(field));
        let view = Rect::new(0.0, 0.0, 400.0, 600.0);
        assert_eq!(state.keyboard_lift(view, 600.0, 0.0), None, "no keyboard");
        assert_eq!(state.keyboard_lift(view, 600.0, 300.0), Some(238.0));
        assert_eq!(
            state.keyboard_lift(view, 600.0, 300.0),
            None,
            "the user may scroll now"
        );
        assert_eq!(
            state.keyboard_lift(view, 600.0, 320.0),
            Some(258.0),
            "a taller keyboard asks again"
        );
        assert_eq!(state.keyboard_lift(view, 600.0, 0.0), None);
        let elsewhere = Rect::new(0.0, 0.0, 400.0, 100.0);
        assert_eq!(
            state.keyboard_lift(elsewhere, 600.0, 300.0),
            None,
            "not in this view"
        );
    }

    #[test]
    fn a_long_press_hovers_what_is_under_the_finger_and_holds_nothing() {
        let mut rig = Rig::<u8>::new((200, 120)).still();
        let button = Rect::new(10.0, 10.0, 80.0, 30.0);
        let draw =
            |rig: &mut Rig<u8>| rig.frame(|ui| ui.interact(1, 0, button, Sense::Click, true));
        rig.send(mouse_move(20.0, 20.0, 0));
        draw(&mut rig);
        rig.send(left_button(20.0, 20.0, true));
        assert!(draw(&mut rig).held, "pressed before the long press");
        rig.send(WindowEvent::PressCancelled);
        rig.send(WindowEvent::LongPress { x: 20.0, y: 20.0 });
        let response = draw(&mut rig);
        assert!(response.hovered, "the finger's widget is hovered");
        assert!(!response.held, "and holds nothing");
    }

    #[test]
    fn a_cancelled_press_never_clicks_with_or_without_frames_between() {
        let button = Rect::new(10.0, 10.0, 80.0, 30.0);
        for frames in [false, true] {
            let mut rig = Rig::<u8>::new((200, 120)).still();
            let draw =
                |rig: &mut Rig<u8>| rig.frame(|ui| ui.interact(1, 0, button, Sense::Click, true));
            draw(&mut rig);
            rig.click(20.0, 20.0);
            draw(&mut rig);
            rig.button(20.0, 20.0, true);
            if frames {
                assert!(draw(&mut rig).held);
            }
            rig.send(WindowEvent::PressCancelled);
            rig.button(20.0, 20.0, false);
            let response = draw(&mut rig);
            assert!(!response.clicked, "frames between: {frames}");
            assert!(!response.held, "frames between: {frames}");
            rig.click(20.0, 20.0);
            let after = draw(&mut rig);
            assert!(
                after.clicked && !after.double_clicked,
                "a cancel breaks the pair"
            );
        }
    }

    #[test]
    fn a_press_cancelled_in_the_same_batch_is_not_a_drag() {
        let mut rig = Rig::<u8>::new((200, 120)).still();
        let button = Rect::new(10.0, 10.0, 80.0, 30.0);
        let draw =
            |rig: &mut Rig<u8>| rig.frame(|ui| ui.interact(1, 0, button, Sense::Click, true));
        draw(&mut rig);
        rig.button(20.0, 20.0, true);
        rig.send(WindowEvent::PressCancelled);
        draw(&mut rig);
        assert!(rig.state.drag_from.is_none());
        assert!(rig.state.active.is_none());
    }

    #[test]
    fn ctrl_and_a_click_is_the_secondary_click_of_macos() {
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let command = Modifiers { meta: true, ..ctrl };
        assert!(is_secondary(MouseButton::Right, ctrl));
        assert_eq!(
            is_secondary(MouseButton::Left, ctrl),
            cfg!(target_os = "macos")
        );
        assert!(!is_secondary(MouseButton::Left, command));
        assert!(!is_secondary(MouseButton::Left, Modifiers::default()));
    }

    #[test]
    fn a_long_press_keeps_the_secondary_and_drops_the_click() {
        let button = Rect::new(10.0, 10.0, 80.0, 30.0);
        for frames in [false, true] {
            let mut rig = Rig::<u8>::new((200, 120)).still();
            let draw =
                |rig: &mut Rig<u8>| rig.frame(|ui| ui.interact(1, 0, button, Sense::Click, true));
            draw(&mut rig);
            rig.button(20.0, 20.0, true);
            if frames {
                draw(&mut rig);
            }
            rig.send(WindowEvent::PressCancelled);
            rig.send(WindowEvent::LongPress { x: 20.0, y: 20.0 });
            rig.button(20.0, 20.0, false);
            let response = draw(&mut rig);
            assert!(response.secondary_clicked, "frames between: {frames}");
            assert!(!response.clicked, "frames between: {frames}");
        }
    }

    #[test]
    fn a_slow_redraw_does_not_turn_two_singles_into_a_double() {
        let button = Rect::new(10.0, 10.0, 80.0, 30.0);
        for frames in [false, true] {
            let mut rig = Rig::<u8>::new((200, 120)).still();
            rig.state.set_double_click(Duration::from_millis(50), 4.0);
            let draw =
                |rig: &mut Rig<u8>| rig.frame(|ui| ui.interact(1, 0, button, Sense::Click, true));
            draw(&mut rig);
            rig.click(20.0, 20.0);
            let first = if frames { Some(draw(&mut rig)) } else { None };
            rig.advance(Duration::from_millis(120));
            rig.click(20.0, 20.0);
            let second = draw(&mut rig);
            assert!(first.is_none_or(|first| first.clicked && !first.double_clicked));
            assert!(second.clicked, "frames between: {frames}");
            assert!(!second.double_clicked, "frames between: {frames}");
            rig.advance(Duration::from_millis(20));
            rig.click(20.0, 20.0);
            assert!(draw(&mut rig).double_clicked, "within the limit");
        }
    }

    #[test]
    fn sticky_shift_makes_a_click_a_shift_click() {
        let mut rig = Rig::<u8>::new((200, 120)).still();
        let button = Rect::new(10.0, 10.0, 80.0, 30.0);
        let click = |rig: &mut Rig<u8>, latched: bool| {
            rig.frame(|ui| {
                ui.set_sticky_modifiers(Modifiers {
                    shift: latched,
                    ..Modifiers::default()
                });
                ui.interact(1, 0, button, Sense::Click, true);
            });
            rig.send(mouse_move(20.0, 20.0, 0));
            rig.send(left_button(20.0, 20.0, true));
            rig.send(left_button(20.0, 20.0, false));
            rig.frame(|ui| {
                ui.interact(1, 0, button, Sense::Click, true);
                ui.press(1, 0)
            })
        };
        let latched = click(&mut rig, true).expect("press lands on the button");
        assert!(latched.shift, "a click with shift latched extends");
        let plain = click(&mut rig, false).expect("press lands on the button");
        assert!(!plain.shift, "a plain click does not");
    }

    #[test]
    fn event_ownership_is_independent_of_redrawing_and_tracks_queued_drags() {
        let mut state = UiState::<u8>::new();
        let theme = Theme::dark();
        state.begin(&theme);
        state.interact(
            Key::new(1, 0),
            Rect::new(0.0, 0.0, 40.0, 30.0),
            Sense::Click,
            true,
        );
        state.end();
        assert_eq!(
            state.handle_input(&move_to(10.0, 10.0)),
            InputResponse {
                consumed: true,
                redraw: true
            }
        );
        assert_eq!(
            state.handle_input(&move_to(11.0, 10.0)),
            InputResponse {
                consumed: true,
                redraw: false
            }
        );
        let press = WindowEvent::MouseButton {
            button: MouseButton::Left,
            pressed: true,
            modifiers: Modifiers::default(),
            x: 10.0,
            y: 10.0,
            click_count: 1,
            time: Default::default(),
            pointer: PointerKind::Mouse,
        };
        assert!(state.handle_input(&press).consumed);
        assert!(
            state.handle_input(&move_to(90.0, 90.0)).consumed,
            "pending drag owns motion outside"
        );
        let release = WindowEvent::MouseButton {
            button: MouseButton::Left,
            pressed: false,
            modifiers: Modifiers::default(),
            x: 90.0,
            y: 90.0,
            click_count: 1,
            time: Default::default(),
            pointer: PointerKind::Mouse,
        };
        assert!(state.handle_input(&release).consumed);
        assert!(!state.handle_input(&move_to(91.0, 90.0)).consumed);
        assert!(
            !state
                .handle_input(&WindowEvent::Resized {
                    width: 200,
                    height: 200,
                    scale: 1.0,
                    canvas_width: 200,
                    canvas_height: 200,
                })
                .consumed
        );
    }

    #[test]
    fn pointer_kind_follows_the_last_pointer_input() {
        use crate::ui::rig::{left_button, mouse_move};
        use crate::window::PenSample;
        let mut state = UiState::<u8>::new();
        assert_eq!(state.pointer_kind(), PointerKind::Mouse);
        let mut press = left_button(10.0, 10.0, true);
        if let WindowEvent::MouseButton { pointer, .. } = &mut press {
            *pointer = PointerKind::Touch;
        }
        state.handle_input(&press);
        assert_eq!(state.pointer_kind(), PointerKind::Touch);
        state.handle_input(&mouse_move(12.0, 10.0, 0));
        assert_eq!(state.pointer_kind(), PointerKind::Mouse);
        state.handle_input(&WindowEvent::Pen(PenSample::default()));
        assert_eq!(state.pointer_kind(), PointerKind::Pen);
    }

    #[test]
    fn popups_own_input_and_prevent_editing_the_field_behind_them() {
        use crate::ui::MenuItem;
        let mut state = UiState::<u8>::new();
        let theme = Theme::dark();
        let field = Key::new(1, 0);
        state.begin(&theme);
        state.interact(field, Rect::new(0.0, 0.0, 40.0, 30.0), Sense::Text, true);
        state.give_focus(Some(field));
        state.end();
        state.popup.open(
            Key::new(2, 0),
            Rect::default(),
            0.0,
            [MenuItem::new("Brush")],
            Some(field),
        );
        assert!(state.is_popup_open());
        let input = state.handle_input(&WindowEvent::TextInput {
            text: "must not type".into(),
        });
        assert!(input.consumed);
        assert!(state.typed.is_empty());
        assert!(
            state
                .handle_input(&WindowEvent::KeyInput {
                    key: KeyCode::Left,
                    pressed: true,
                    modifiers: Modifiers::default()
                })
                .consumed
        );
        state.begin(&theme);
        assert!(
            state.typed.is_empty(),
            "menu-unhandled keys do not edit background text"
        );
        assert!(
            state
                .handle_input(&WindowEvent::KeyInput {
                    key: KeyCode::Escape,
                    pressed: true,
                    modifiers: Modifiers::default()
                })
                .consumed
        );
        state.begin(&theme);
        assert!(!state.is_popup_open());
        assert_eq!(state.focus, Some(field));
    }

    #[test]
    fn escape_in_a_text_field_keeps_the_text_typed_after_it() {
        for sense in [Sense::Text, Sense::Typing] {
            let mut state = UiState::<u8>::new();
            let theme = Theme::dark();
            let field = Key::new(1, 0);
            state.begin(&theme);
            state.interact(field, Rect::new(0.0, 0.0, 40.0, 30.0), sense, true);
            state.give_focus(Some(field));
            state.end();
            let escape = WindowEvent::KeyInput {
                key: KeyCode::Escape,
                pressed: true,
                modifiers: Modifiers::default(),
            };
            assert!(state.handle_input(&escape).consumed, "{sense:?}");
            let text = WindowEvent::TextInput { text: "a".into() };
            assert!(
                state.handle_input(&text).consumed,
                "{sense:?}: same batch, still typing"
            );
            state.begin(&theme);
            assert_eq!(
                state.focus,
                Some(field),
                "{sense:?}: Escape left the field focused"
            );
            assert_eq!(
                state.typed,
                [
                    Typed::Key(KeyCode::Escape, Modifiers::default()),
                    Typed::Text("a".into())
                ],
                "{sense:?}"
            );
        }
    }

    #[test]
    fn a_focus_request_made_mid_frame_asks_for_another_frame() {
        let mut state = UiState::<u8>::new();
        let theme = Theme::dark();
        state.begin(&theme);
        state.focus(1, 0);
        state.end();
        assert!(state.wants_frame(), "the request survives the frame's end");
        state.begin(&theme);
        state.end();
        assert!(!state.wants_frame());
    }

    #[test]
    fn a_drag_between_two_clicks_is_no_double_click() {
        let mut rig = Rig::<u8>::new((200, 120)).still();
        let button = Rect::new(10.0, 10.0, 80.0, 30.0);
        let draw =
            |rig: &mut Rig<u8>| rig.frame(|ui| ui.interact(1, 0, button, Sense::Click, true));
        draw(&mut rig);
        rig.click(20.0, 20.0);
        draw(&mut rig);
        rig.button(20.0, 20.0, true);
        draw(&mut rig);
        rig.drag_to(70.0, 20.0);
        draw(&mut rig);
        rig.drag_to(20.0, 20.0);
        draw(&mut rig);
        rig.button(20.0, 20.0, false);
        let back = draw(&mut rig);
        assert!(back.clicked, "let go on it");
        assert!(!back.double_clicked, "the press moved");
        rig.click(20.0, 20.0);
        assert!(!draw(&mut rig).double_clicked, "nor the click after it");
    }

    #[test]
    fn a_focus_request_after_the_widget_is_drawn_sticks() {
        let mut rig = Rig::<u8>::new((200, 100)).still();
        let field = Rect::new(0.0, 0.0, 100.0, 30.0);
        rig.frame(|ui| ui.interact(1, 0, field, Sense::Text, true));
        rig.frame(|ui| {
            ui.interact(1, 0, field, Sense::Text, true);
            ui.state.focus(1, 0);
        });
        assert_eq!(
            rig.state.focus,
            Some(Key::new(1, 0)),
            "kept at the frame's end"
        );
    }

    #[test]
    fn the_hit_grid_finds_what_a_scan_finds() {
        // Overlapping hits of mixed sizes: cells, panels spanning many cells, empty ones.
        let mut seed = 7u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 8) % n
        };
        #[allow(clippy::cast_precision_loss)]
        let rects: Vec<Rect> = (0..400)
            .map(|i| {
                let big = i % 37 == 0;
                let (w, h) = if big {
                    (300, 200)
                } else {
                    (next(60), next(40))
                };
                Rect::new(next(900) as f32, next(700) as f32, w as f32, h as f32)
            })
            .collect();
        let mut rects = rects;
        // a hit everywhere, and one that is not finite.
        rects.insert(5, Rect::new(f32::NEG_INFINITY, 0.0, f32::INFINITY, 1e9));
        rects.push(Rect::new(0.0, 0.0, f32::NAN, 10.0));
        // a small hit that sets the grid's far corner.
        rects.push(Rect::new(1990.0, 1490.0, 10.0, 10.0));
        let mut grid = HitGrid::default();
        grid.build(rects.iter().copied());
        assert!(grid.cols > 0, "built");
        let scan = |at: Point| rects.iter().rposition(|r| !r.is_empty() && r.contains(at));
        // every hit's corners, where float edges go wrong.
        let corners: Vec<Point> = rects
            .iter()
            .filter(|r| r.width.is_finite() && r.x.is_finite())
            .flat_map(|r| [Point::new(r.x, r.y), Point::new(r.right(), r.bottom())])
            .collect();
        #[allow(clippy::cast_precision_loss)]
        let random =
            (0..5000).map(|_| Point::new(next(1300) as f32 - 100.0, next(1000) as f32 - 100.0));
        for at in corners.into_iter().chain(random.collect::<Vec<_>>()) {
            let found = |list: &[u32]| {
                list.iter()
                    .rev()
                    .find(|i| {
                        let r = rects[**i as usize];
                        !r.is_empty() && r.contains(at)
                    })
                    .map(|i| *i as usize)
            };
            let from_grid = grid
                .candidates(at)
                .and_then(|(cell, big)| found(cell).max(found(big)));
            assert_eq!(from_grid, scan(at), "at {at:?}");
        }
    }

    #[test]
    fn fields_on_screen_keep_their_edits_and_the_rest_are_capped() {
        let mut state = UiState::<u16>::new();
        let theme = Theme::dark();
        let draw = |state: &mut UiState<u16>, count: u16| {
            state.begin(&theme);
            for k in 0..count {
                let at = Rect::new(0.0, f32::from(k) * 10.0, 40.0, 8.0);
                state.interact(Key::new(k, 0), at, Sense::Text, true);
            }
            state.end();
        };
        draw(&mut state, 70);
        for k in 0..70 {
            state.edits.insert(Key::new(k, 0), TextEdit::new());
        }
        draw(&mut state, 70);
        assert_eq!(state.edits.len(), 70, "all drawn, all kept");
        sleep(Duration::from_millis(2));
        draw(&mut state, 0);
        assert_eq!(state.edits.len(), KEEP_EDITS, "out of sight, capped");
    }

    #[test]
    fn window_focus_loss_dismisses_popups() {
        use crate::ui::MenuItem;
        let mut state = UiState::<u8>::new();
        let field = Key::new(1, 0);
        state.popup.open(
            Key::new(2, 0),
            Rect::default(),
            0.0,
            [MenuItem::new("Brush")],
            Some(field),
        );
        assert!(!state.handle_input(&WindowEvent::Unfocused).consumed);
        assert!(!state.is_popup_open(), "window focus loss dismisses popups");
    }

    #[test]
    fn focus_from_the_app_rings_only_after_the_keyboard() {
        let mut rig = Rig::<u8>::new((200, 100));
        let ring = |rig: &mut Rig<u8>| {
            rig.frame(|ui| {
                ui.interact(1, 0, Rect::new(0.0, 50.0, 20.0, 20.0), Sense::Click, true)
                    .focus_visible
            })
        };
        ring(&mut rig);
        rig.click(150.0, 10.0);
        rig.state.focus(1, 0);
        assert!(!ring(&mut rig), "after a click, no ring");
        rig.key(KeyCode::F1);
        rig.state.focus(1, 0);
        assert!(ring(&mut rig), "after a key, a ring");
    }

    #[test]
    fn the_focused_widget_gives_its_scopes() {
        let mut rig = Rig::<u8>::new((200, 100));
        let tree = Scope("tree");
        rig.state.set_scopes(1, 0, &[tree]);
        assert!(rig.state.focus_scopes().is_empty());
        rig.state.focus(1, 0);
        assert_eq!(rig.state.focus_scopes(), [tree]);
        rig.state.focus(2, 0);
        assert!(rig.state.focus_scopes().is_empty());
        rig.state.set_scopes(1, 0, &[]);
        rig.state.focus(1, 0);
        assert!(rig.state.focus_scopes().is_empty());
    }

    #[test]
    fn controls_outside_the_clip_are_not_keyboard_focus_targets() {
        let mut state = UiState::<u8>::new();
        let theme = Theme::dark();
        let key = Key::new(1, 0);
        state.begin(&theme);
        state.give_focus(Some(key));
        state.clip = Some(Rect::new(0.0, 0.0, 20.0, 20.0));
        let input = state.interact(key, Rect::new(100.0, 100.0, 40.0, 30.0), Sense::Text, true);
        assert!(!input.enabled);
        state.end();
        assert!(!state.has_focus());
        assert!(state.last_order.is_empty());
        assert!(!state.handle_input(&move_to(100.0, 100.0)).consumed);
    }
}
