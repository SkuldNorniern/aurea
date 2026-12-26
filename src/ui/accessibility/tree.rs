//! The AccessKit tree behind the canvas widgets. Compiled only with the `accessibility` feature.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::iter;
use std::mem;
use std::ops::Range;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "android"))]
use accesskit::Affine;
use accesskit::{
    ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler, NodeId, TreeId, TreeInfo,
    TreeUpdate,
};

use super::{AccessibilityTree, AccessibleAction, AccessibleNode, Action, ActionData, Node, Role};
use super::{native, platform};
#[cfg(target_os = "android")]
use crate::Insets;
#[cfg(target_os = "android")]
use crate::android::{safe_area, scale};
use crate::ffi::ng_platform_window_is_focused;
use crate::platform::ui_thread;
use crate::render::{Canvas, CanvasId, Rect, request_canvas_redraw};
use crate::ui::frame::Ui;
use crate::ui::state::{Key, Sense, UiState, WidgetId};
use crate::ui::widget::popup::Popup;
use crate::{AureaError, AureaResult};

const ROOT: NodeId = NodeId(1);
static ATTACHED: LazyLock<Mutex<HashSet<CanvasId>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

struct Attachment(CanvasId);
impl Attachment {
    fn new(canvas: CanvasId) -> AureaResult<Self> {
        if !ATTACHED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(canvas)
        {
            return Err(AureaError::ElementOperationFailed);
        }
        Ok(Self(canvas))
    }
}
impl Drop for Attachment {
    fn drop(&mut self) {
        ATTACHED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

struct Shared {
    alive: AtomicBool,
    active: AtomicBool,
    requests: Mutex<Vec<ActionRequest>>,
    canvas: CanvasId,
}

#[derive(Clone)]
pub(super) struct Handler(Arc<Shared>);

impl ActivationHandler for Handler {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        if !self.0.alive.load(Ordering::Acquire) {
            return None;
        }
        self.0.active.store(true, Ordering::Release);
        request_canvas_redraw(self.0.canvas);
        None
    }
}

impl ActionHandler for Handler {
    fn do_action(&mut self, request: ActionRequest) {
        let mut requests = self
            .0
            .requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !self.0.alive.load(Ordering::Acquire) {
            return;
        }
        requests.push(request);
        drop(requests);
        request_canvas_redraw(self.0.canvas);
    }
}

impl DeactivationHandler for Handler {
    fn deactivate_accessibility(&mut self) {
        self.0.active.store(false, Ordering::Release);
        request_canvas_redraw(self.0.canvas);
    }
}

struct Entry {
    id: NodeId,
    node: Node,
    seen: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct MenuTarget<Id> {
    owner: Key<Id>,
    generation: u64,
    path: Vec<usize>,
}

/// What a bridge describes: a canvas, or a screen that draws as a host canvas (iOS).
enum Surface {
    Canvas(Canvas),
    #[cfg(any(target_os = "ios", target_os = "android"))]
    Host(CanvasId),
}

impl Surface {
    fn id(&self) -> CanvasId {
        match self {
            Self::Canvas(canvas) => canvas.id(),
            #[cfg(any(target_os = "ios", target_os = "android"))]
            Self::Host(id) => *id,
        }
    }

    fn is_live(&self) -> bool {
        match self {
            Self::Canvas(canvas) => canvas.ensure_live().is_ok(),
            #[cfg(any(target_os = "ios", target_os = "android"))]
            Self::Host(_) => true,
        }
    }
}

/// The platform side of a bridge: the adapter, its surface and the requests from it.
struct Live {
    platform: platform::Adapter,
    surface: Surface,
    shared: Arc<Shared>,
    _attachment: Attachment,
}

impl Live {
    fn canvas(canvas: &Canvas) -> AureaResult<Self> {
        if !ui_thread::is_ui_thread() {
            return Err(AureaError::NotMainThread);
        }
        canvas.ensure_live()?;
        let attachment = Attachment::new(canvas.id())?;
        let shared = Arc::new(Shared {
            alive: AtomicBool::new(true),
            active: AtomicBool::new(false),
            requests: Mutex::new(Vec::new()),
            canvas: canvas.id(),
        });
        let mut platform = platform::Adapter::new(canvas, Handler(shared.clone()))?;
        let window = canvas.window_handle();
        if !window.is_null() {
            platform.focused(unsafe { ng_platform_window_is_focused(window) } != 0);
        }
        Ok(Self {
            platform,
            surface: Surface::Canvas(canvas.clone()),
            shared,
            _attachment: attachment,
        })
    }

    /// The screen an iOS or Android app draws, which is no [`Canvas`].
    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn host(canvas: CanvasId) -> AureaResult<Self> {
        if !ui_thread::is_ui_thread() {
            return Err(AureaError::NotMainThread);
        }
        let attachment = Attachment::new(canvas)?;
        let shared = Arc::new(Shared {
            alive: AtomicBool::new(true),
            active: AtomicBool::new(false),
            requests: Mutex::new(Vec::new()),
            canvas,
        });
        let platform = platform::Adapter::host(Handler(shared.clone()))?;
        Ok(Self {
            platform,
            surface: Surface::Host(canvas),
            shared,
            _attachment: attachment,
        })
    }
}

pub(crate) struct Bridge<Id: WidgetId> {
    /// `None` until a screen or canvas is attached. The tree is kept without it, so an app can
    /// read it with `accessibility_snapshot`.
    live: Option<Live>,
    name: String,
    entries: HashMap<Key<Id>, Entry>,
    next_id: u64,
    pending: Vec<(Key<Id>, AccessibleAction)>,
    draw_order: Vec<Key<Id>>,
    menus: HashMap<MenuTarget<Id>, Entry>,
    menu_order: Vec<MenuTarget<Id>>,
    menu_requests: Vec<(MenuTarget<Id>, Action)>,
    /// Requests an app or a test harness made, taken with the platform's at the next frame.
    injected: Vec<(NodeId, Action, Option<ActionData>)>,
    menu_focus: Option<NodeId>,
    /// The node that held focus in the last frame.
    focus: NodeId,
    /// Whether this frame builds the tree: a screen reader is active or snapshots are on.
    build: bool,
    /// The keys a modal dialog took this frame, once it is up; the tree shows only these.
    modal: Option<Vec<Key<Id>>>,
    /// What of `draw_order` is an open popup card and in it.
    card: Range<usize>,
}

impl<Id: WidgetId> fmt::Debug for Bridge<Id> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccessibilityBridge")
            .field("canvas", &self.live.as_ref().map(|live| live.surface.id()))
            .field("nodes", &self.entries.len())
            .finish_non_exhaustive()
    }
}

impl<Id: WidgetId> Bridge<Id> {
    fn new() -> Self {
        Self {
            live: None,
            name: String::new(),
            entries: HashMap::new(),
            next_id: ROOT.0 + 1,
            pending: Vec::new(),
            draw_order: Vec::new(),
            menus: HashMap::new(),
            menu_order: Vec::new(),
            menu_requests: Vec::new(),
            injected: Vec::new(),
            menu_focus: None,
            focus: ROOT,
            build: false,
            modal: None,
            card: 0..0,
        }
    }

    pub(crate) fn begin(&mut self, snapshots: bool) -> Vec<(Key<Id>, AccessibleAction)> {
        self.pending.clear();
        self.draw_order.clear();
        self.menu_order.clear();
        self.menu_focus = None;
        self.modal = None;
        self.card = 0..0;
        let active = self
            .live
            .as_ref()
            .is_some_and(|live| live.shared.active.load(Ordering::Acquire));
        self.build = snapshots || active;
        if !self.build {
            self.entries.clear();
            self.menus.clear();
        }
        let requests = self
            .live
            .as_ref()
            .map(|live| {
                mem::take(
                    &mut *live
                        .shared
                        .requests
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner),
                )
            })
            .unwrap_or_default();
        let mut asked = mem::take(&mut self.injected);
        for request in requests {
            if let Some(action) = native::action(request.action)
                && request.target_tree == TreeId::ROOT
            {
                asked.push((
                    request.target_node,
                    action,
                    request.data.and_then(native::action_data),
                ));
            }
        }
        let mut actions = Vec::new();
        for (node, action, data) in asked {
            let found = self
                .entries
                .iter()
                .find(|(_, entry)| entry.id == node && !entry.node.is_disabled());
            if let Some((key, entry)) = found
                && entry.node.supports_action(action)
            {
                actions.push((*key, AccessibleAction { action, data }));
            } else if let Some((target, entry)) =
                self.menus.iter().find(|(_, entry)| entry.id == node)
                && !entry.node.is_disabled()
                && entry.node.supports_action(action)
            {
                self.menu_requests.push((target.clone(), action));
            }
        }
        for entry in self.entries.values_mut() {
            entry.seen = false;
        }
        for entry in self.menus.values_mut() {
            entry.seen = false;
        }
        actions
    }

    pub(crate) fn register(
        &mut self,
        key: Key<Id>,
        rect: Rect,
        sense: Sense,
        enabled: bool,
        focusable: bool,
    ) {
        if !self.build || rect.is_empty() {
            return;
        }
        let id = self.next_id;
        let entry = self.entries.entry(key).or_insert_with(|| {
            self.next_id = self
                .next_id
                .checked_add(1)
                .expect("accessibility node IDs exhausted");
            Entry {
                id: NodeId(id),
                node: Node::new(match sense {
                    Sense::Text | Sense::Typing => Role::TextInput,
                    Sense::Click => Role::Button,
                    Sense::Adjust => Role::Slider,
                    Sense::Hover => Role::GenericContainer,
                }),
                seen: false,
            }
        });
        if !entry.seen {
            self.draw_order.push(key);
        }
        if let Some(keys) = &mut self.modal {
            keys.push(key);
        }
        entry.seen = true;
        entry.node.set_bounds(rect);
        if enabled {
            entry.node.clear_disabled();
            if focusable {
                entry.node.add_action(Action::Focus);
            }
            if sense == Sense::Click {
                entry.node.add_action(Action::Click);
            }
        } else {
            entry.node.set_disabled();
        }
    }

    /// The keys of the popup card drawn this frame.
    fn card_keys(&self) -> &[Key<Id>] {
        let end = self.card.end.min(self.draw_order.len());
        self.draw_order.get(self.card.start..end).unwrap_or(&[])
    }

    pub(crate) fn describe(&mut self, key: Key<Id>, role: Role, label: &str, value: Option<&str>) {
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.node.set_role(role);
            if entry.node.label() != Some(label) {
                entry.node.set_label(label);
            }
            if let Some(value) = value
                && entry.node.value() != Some(value)
            {
                entry.node.set_value(value);
            }
        }
    }

    pub(crate) fn node(&mut self, key: Key<Id>) -> Option<&mut Node> {
        self.entries.get_mut(&key).map(|entry| &mut entry.node)
    }

    pub(crate) fn menu(
        &mut self,
        owner: Key<Id>,
        generation: u64,
        path: Vec<usize>,
        (label, detail, enabled, checked): (&str, &str, bool, bool),
        rect: Rect,
        focused: bool,
    ) {
        if !self.build || rect.is_empty() {
            return;
        }
        let target = MenuTarget {
            owner,
            generation,
            path,
        };
        let id = self.next_id;
        let entry = self.menus.entry(target.clone()).or_insert_with(|| {
            self.next_id = self
                .next_id
                .checked_add(1)
                .expect("accessibility node IDs exhausted");
            Entry {
                id: NodeId(id),
                node: Node::new(Role::MenuItem),
                seen: false,
            }
        });
        if !entry.seen {
            self.menu_order.push(target);
        }
        entry.seen = true;
        entry.node.set_bounds(rect);
        menu_text(&mut entry.node, label, detail);
        if checked {
            entry.node.set_role(Role::MenuItemCheckBox);
            entry.node.set_toggled(true.into());
        } else {
            entry.node.set_role(Role::MenuItem);
            entry.node.clear_toggled();
        }
        if enabled {
            entry.node.clear_disabled();
            entry.node.add_action(Action::Click);
            entry.node.add_action(Action::Focus);
        } else {
            entry.node.set_disabled();
        }
        if focused {
            self.menu_focus = Some(entry.id);
        }
    }

    pub(crate) fn finish(
        &mut self,
        focus: Option<Key<Id>>,
        modal: Option<&[Key<Id>]>,
        menu_open: bool,
    ) {
        self.entries
            .retain(|key, entry| entry.seen && modal.is_none_or(|keys| keys.contains(key)));
        self.menus.retain(|_, entry| entry.seen && menu_open);
        self.focus = self
            .menu_focus
            .filter(|id| self.menus.values().any(|entry| entry.id == *id))
            .or_else(|| {
                focus
                    .and_then(|key| self.entries.get(&key))
                    .map(|entry| entry.id)
            })
            .unwrap_or(ROOT);
        let active = self.live.as_ref().is_some_and(|live| {
            live.surface.is_live() && live.shared.active.load(Ordering::Acquire)
        });
        if !active {
            return;
        }
        let update = self.update();
        let Some(live) = &mut self.live else {
            return;
        };
        #[cfg(target_os = "linux")]
        {
            let Surface::Canvas(canvas) = &live.surface;
            live.platform.geometry(canvas);
        }
        live.platform.update(update);
    }

    pub(crate) fn focused(&mut self, focused: bool) {
        if let Some(live) = &mut self.live {
            live.platform.focused(focused);
        }
    }

    /// The widgets the last frame showed, in reading order: the entries, then the open menu's rows.
    fn shown(&self) -> impl Iterator<Item = &Entry> {
        self.draw_order
            .iter()
            .filter_map(|key| self.entries.get(key))
            .chain(
                self.menu_order
                    .iter()
                    .filter_map(|target| self.menus.get(target)),
            )
    }

    /// The window, named. Every shown node is its child.
    fn root(&self) -> Node {
        let mut root = Node::new(Role::Window);
        root.set_label(self.name.as_str());
        root
    }

    fn update(&self) -> TreeUpdate {
        // only some platforms move the root
        #[cfg_attr(
            not(any(target_os = "windows", target_os = "macos", target_os = "android")),
            allow(unused_mut)
        )]
        let mut root = native::node(&self.root());
        root.set_children(self.shown().map(|entry| entry.id).collect::<Vec<_>>());
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        if let Some(Live {
            surface: Surface::Canvas(canvas),
            ..
        }) = &self.live
        {
            root.set_transform(Affine::scale(f64::from(canvas.scale_factor())));
        }
        #[cfg(target_os = "android")]
        root.set_transform(screen_transform(scale(), safe_area()));
        TreeUpdate {
            nodes: iter::once((ROOT, root))
                .chain(
                    self.shown()
                        .map(|entry| (entry.id, native::node(&entry.node))),
                )
                .collect(),
            tree: Some(TreeInfo::new(ROOT)),
            tree_id: TreeId::ROOT,
            focus: self.focus,
        }
    }

    pub(crate) fn snapshot(&self) -> AccessibilityTree {
        let root = self.root();
        let children = self.shown().map(|entry| entry.id.0).collect();
        let nodes = iter::once(plain(ROOT, &root, self.focus, children))
            .chain(
                self.shown()
                    .map(|entry| plain(entry.id, &entry.node, self.focus, Vec::new())),
            )
            .collect();
        AccessibilityTree { nodes }
    }
}

/// A node as the snapshot holds it.
fn plain(id: NodeId, node: &Node, focus: NodeId, children: Vec<u64>) -> AccessibleNode {
    AccessibleNode {
        id: id.0,
        role: node.role(),
        name: node.label().unwrap_or_default().to_owned(),
        description: node.description().unwrap_or_default().to_owned(),
        value: node.value().map(str::to_owned),
        bounds: node.bounds(),
        toggled: node.toggled(),
        selected: node.is_selected() == Some(true),
        disabled: node.is_disabled(),
        focused: id == focus,
        children,
        actions: node.actions().to_vec(),
    }
}

impl<Id: WidgetId> UiState<Id> {
    /// Connect this state's canvas widgets to UI Automation, NSAccessibility, or AT-SPI.
    ///
    /// ```rust,no_run
    /// use aurea::render::{Canvas, RendererBackend};
    /// use aurea::ui::UiState;
    /// # fn setup() -> aurea::AureaResult<()> {
    /// let canvas = Canvas::new((320, 240), RendererBackend::Cpu)?;
    /// let mut state = UiState::<u8>::new();
    /// state.enable_accessibility(&canvas, "Brush settings")?;
    /// // Use this state for the canvas's draw callback and input events.
    /// # Ok(()) }
    /// ```
    pub fn enable_accessibility(&mut self, canvas: &Canvas, name: &str) -> AureaResult<()> {
        canvas.ensure_live()?;
        let bridge = self
            .accessibility
            .get_or_insert_with(|| Box::new(Bridge::new()));
        bridge.name.clear();
        bridge.name.push_str(name);
        if bridge
            .live
            .as_ref()
            .is_none_or(|live| live.surface.id() != canvas.id())
        {
            bridge.live = Some(Live::canvas(canvas)?);
        }
        request_canvas_redraw(canvas.id());
        Ok(())
    }

    /// Describes the screen an iOS app draws to VoiceOver, or an Android app to TalkBack, named
    /// `name`.
    #[cfg(any(target_os = "ios", target_os = "android"))]
    pub(crate) fn enable_host_accessibility(
        &mut self,
        canvas: CanvasId,
        name: &str,
    ) -> AureaResult<()> {
        let bridge = self
            .accessibility
            .get_or_insert_with(|| Box::new(Bridge::new()));
        if bridge.live.is_none() {
            bridge.name = name.into();
            bridge.live = Some(Live::host(canvas)?);
        }
        Ok(())
    }

    /// Stops the accessibility bridge. The tree is built again from the next frame.
    pub fn disable_accessibility(&mut self) {
        self.accessibility = None;
    }

    /// Keeps the tree for [`Self::accessibility_snapshot`] when no screen reader is active. Off
    /// by default, since the tree costs work on every frame.
    ///
    /// ```
    /// use aurea::ui::UiState;
    ///
    /// let mut state = UiState::<u8>::new();
    /// state.set_accessibility_snapshots(true);
    /// assert_eq!(state.accessibility_snapshot().nodes().count(), 0);
    /// ```
    pub fn set_accessibility_snapshots(&mut self, on: bool) {
        self.accessibility_snapshots = on;
    }

    /// The accessibility tree the last frame built, as plain data. Empty without the
    /// `accessibility` feature, and unless snapshots are on or a screen reader is active.
    ///
    /// ```
    /// use aurea::ui::UiState;
    ///
    /// let state = UiState::<u8>::new();
    /// assert!(state.accessibility_snapshot().nodes().next().is_none());
    /// ```
    pub fn accessibility_snapshot(&self) -> AccessibilityTree {
        self.accessibility
            .as_ref()
            .map(|bridge| bridge.snapshot())
            .unwrap_or_default()
    }

    /// Asks for `action` on the node with `node` from the last snapshot, as a screen reader
    /// would; it lands at the start of the next frame. False when no tree is kept.
    #[cfg(any(test, feature = "test-harness"))]
    pub(crate) fn accessibility_request(
        &mut self,
        node: u64,
        action: Action,
        data: Option<ActionData>,
    ) -> bool {
        let Some(bridge) = &mut self.accessibility else {
            return false;
        };
        bridge.injected.push((NodeId(node), action, data));
        true
    }

    pub(crate) fn accessibility_begin(&mut self) {
        if let Some(bridge) = &mut self.accessibility
            && bridge
                .live
                .as_ref()
                .is_some_and(|live| !live.surface.is_live())
        {
            bridge.live = None;
        }
        let attached = self
            .accessibility
            .as_ref()
            .is_some_and(|bridge| bridge.live.is_some());
        if !attached && !self.accessibility_snapshots {
            self.accessibility = None;
            return;
        }
        let bridge = self
            .accessibility
            .get_or_insert_with(|| Box::new(Bridge::new()));
        let (actions, menus) = (
            bridge.begin(self.accessibility_snapshots),
            mem::take(&mut bridge.menu_requests),
        );
        for (target, action) in menus {
            if let Some(focus) = self.popup.accessible_action(
                target.owner,
                target.generation,
                &target.path,
                action == Action::Click,
            ) {
                self.give_focus(focus);
            }
            self.changed = true;
        }
        for (key, action) in actions {
            let allowed =
                !self.popup.is_open() || (self.popup.is_card() && self.popup.owns_focus(Some(key)));
            if !allowed {
                continue;
            }
            match action.action {
                Action::Focus => self.give_focus(Some(key)),
                Action::Click => self.clicked.push(key),
                Action::SetValue => {
                    self.give_focus(Some(key));
                    if let Some(bridge) = &mut self.accessibility {
                        bridge.pending.push((key, action));
                    }
                }
                _ => {
                    if let Some(bridge) = &mut self.accessibility {
                        bridge.pending.push((key, action));
                    }
                }
            }
            self.changed = true;
        }
    }
}

impl<Id: WidgetId> UiState<Id> {
    pub(crate) fn accessibility_focused(&mut self, focused: bool) {
        if let Some(bridge) = &mut self.accessibility {
            bridge.focused(focused);
        }
    }

    pub(crate) fn accessibility_register(
        &mut self,
        key: Key<Id>,
        rect: Rect,
        sense: Sense,
        enabled: bool,
        focusable: bool,
    ) {
        if let Some(bridge) = &mut self.accessibility {
            bridge.register(key, rect, sense, enabled, focusable);
        }
    }

    pub(crate) fn accessibility_finish(&mut self) {
        if let Some(bridge) = &mut self.accessibility {
            let dialog = bridge.modal.clone();
            let card = bridge.card_keys().to_vec();
            let popup = self.popup.is_open().then(|| {
                if self.popup.is_card() {
                    &card[..]
                } else {
                    self.popup.focus_order()
                }
            });
            let beside = self.beside.listed_owner().filter(|id| {
                let mut keys = dialog.iter().flatten();
                self.popup.card_holds(*id) || keys.any(|key| key.id == *id)
            });
            let listed = beside.map_or_else(Vec::new, |id| self.beside.keys(id));
            let modal = modal_keys(dialog.as_deref(), popup, &listed);
            bridge.finish(
                self.focus,
                modal.as_deref(),
                self.popup.is_open() && !self.popup.is_card(),
            );
        }
    }
}

/// What the tree keeps while something is modal: a dialog's keys, an open popup's and those of the
/// list beside a field in it. `None` when neither is up, so the whole tree shows.
fn modal_keys<'k, Id: WidgetId>(
    dialog: Option<&'k [Key<Id>]>,
    popup: Option<&'k [Key<Id>]>,
    listed: &[Key<Id>],
) -> Option<Cow<'k, [Key<Id>]>> {
    let (first, second) = match (dialog, popup) {
        (None, None) => return None,
        (Some(keys), None) | (None, Some(keys)) if listed.is_empty() => {
            return Some(Cow::Borrowed(keys));
        }
        (dialog, popup) => (dialog.unwrap_or_default(), popup.unwrap_or_default()),
    };
    let all = first.iter().chain(second).chain(listed);
    Some(Cow::Owned(all.copied().collect()))
}

impl<Id: WidgetId> Popup<Id> {
    pub(crate) fn focus_order(&self) -> &[Key<Id>] {
        &self.focus_order
    }

    pub(crate) fn accessible_action(
        &mut self,
        owner: Key<Id>,
        generation: u64,
        path: &[usize],
        activate: bool,
    ) -> Option<Option<Key<Id>>> {
        if self.owner != Some(owner) || self.generation.value() != generation || self.card {
            return None;
        }
        let (&leaf, ancestors) = path.split_last()?;
        while !self.parents.is_empty() {
            self.back();
        }
        for &row in ancestors {
            if !self.descend(row) {
                return None;
            }
        }
        if leaf >= self.len || !self.rows[leaf].enabled {
            return None;
        }
        self.highlight = Some(leaf);
        self.reveal = true;
        if !activate {
            return None;
        }
        let focus = self.pick(leaf);
        (!self.is_list_open()).then_some(focus)
    }
}

/// A menu row's name, and its badge's text as the description so it is read out with the row.
fn menu_text(node: &mut Node, label: &str, detail: &str) {
    if node.label() != Some(label) {
        node.set_label(label);
    }
    if detail.is_empty() {
        node.clear_description();
    } else if node.description() != Some(detail) {
        node.set_description(detail);
    }
}

/// Counts menu openings, so actions aimed at an earlier opening are ignored.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Generation(u64);

impl Generation {
    pub(crate) fn advance(&mut self) {
        self.0 = self.0.checked_add(1).expect("menu generation exhausted");
    }

    fn value(self) -> u64 {
        self.0
    }
}

impl<Id: WidgetId> Drop for Bridge<Id> {
    fn drop(&mut self) {
        if let Some(live) = &self.live {
            live.shared.alive.store(false, Ordering::Release);
            live.shared
                .requests
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
        }
    }
}

impl<Id: WidgetId> Ui<'_, Id> {
    /// Hit-tests a part without a control, so assistive technology sees its bounds.
    /// The hit is passive, so a press goes to whatever is under it, as without the bridge.
    pub(crate) fn accessible_region(&mut self, id: Id, part: u16, rect: Rect) {
        let key = Key::new(id, part);
        self.state.hover_test(key, rect);
        let rect = self.state.clipped(rect);
        self.state
            .accessibility_register(key, rect, Sense::Hover, true, false);
    }

    /// Makes the tree this frame show only what is registered from here on, plus an open popup.
    /// A dialog calls it once it is up, after its backdrop, and what is drawn under it drops out.
    pub(crate) fn accessible_modal(&mut self) {
        if let Some(bridge) = &mut self.state.accessibility {
            bridge.modal = Some(Vec::new());
        }
    }

    /// Has the tree keep the popup card, which is registered next, and all in it up to
    /// [`Self::accessible_card_end`].
    pub(crate) fn accessible_card_begin(&mut self) {
        if let Some(bridge) = &mut self.state.accessibility {
            bridge.card = bridge.draw_order.len()..usize::MAX;
        }
    }

    pub(crate) fn accessible_card_end(&mut self) {
        if let Some(bridge) = &mut self.state.accessibility {
            bridge.card.end = bridge.draw_order.len();
        }
    }

    /// Names a dialog's card: `role`, its `title`, and its `message` as the description.
    pub(crate) fn accessible_dialog(
        &mut self,
        id: Id,
        part: u16,
        role: Role,
        title: &str,
        message: &str,
    ) {
        if let Some(bridge) = &mut self.state.accessibility {
            let key = Key::new(id, part);
            bridge.describe(key, role, title, None);
            if let Some(node) = bridge.node(key)
                && !message.is_empty()
            {
                node.set_description(message);
            }
        }
    }

    /// Reports a menu row of the open popup at `level`.
    pub(crate) fn accessible_menu_row(&mut self, cell: Rect, i: usize, level: usize) {
        let p = &self.state.popup;
        let row = &p.rows[i];
        let rect = cell
            .intersection(self.state.clip.unwrap_or(cell))
            .unwrap_or_default();
        if let Some(bridge) = &mut self.state.accessibility
            && let Some(owner) = p.owner
        {
            let mut path: Vec<_> = p.parents[..level]
                .iter()
                .map(|parent| parent.selected)
                .collect();
            path.push(i);
            bridge.menu(
                owner,
                p.generation.value(),
                path,
                (
                    row.label.as_str(),
                    row.badge.as_ref().map_or("", |badge| badge.text.as_str()),
                    row.enabled,
                    row.checked,
                ),
                rect,
                level == p.parents.len() && p.highlight == Some(i),
            );
        }
    }

    /// Supply a name for an icon-only control or a field with a separate label.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::{Sense, Ui};
    /// # fn f(ui: &mut Ui<'_, u8>) {
    /// let close = aurea::Rect::new(300.0, 4.0, 24.0, 24.0);
    /// let _ = ui.interact(1, 0, close, Sense::Click, true);
    /// ui.accessible_label(1, 0, "Close");
    /// # }
    /// ```
    pub fn accessible_label(&mut self, id: Id, part: u16, label: &str) {
        if let Some(bridge) = &mut self.state.accessibility
            && let Some(node) = bridge.node(Key::new(id, part))
            && node.label() != Some(label)
        {
            node.set_label(label);
        }
    }
    /// Lets screen readers read `text` drawn at `rect`, such as a heading or a status line. It
    /// takes no input, so it can sit over controls.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::Ui;
    /// # fn f(ui: &mut Ui<'_, u8>) {
    /// let heading = aurea::Rect::new(20.0, 20.0, 200.0, 28.0);
    /// ui.accessible_text(1, 0, heading, "Settings");
    /// # }
    /// ```
    pub fn accessible_text(&mut self, id: Id, part: u16, rect: Rect, text: &str) {
        let rect = match self.state.clip {
            Some(clip) => rect
                .intersection(clip)
                .unwrap_or_else(|| Rect::new(rect.x, rect.y, 0.0, 0.0)),
            None => rect,
        };
        let key = Key::new(id, part);
        self.state
            .accessibility_register(key, rect, Sense::Hover, true, false);
        if let Some(bridge) = &mut self.state.accessibility {
            // AccessKit names a label from its value; the iOS bridge reads the label.
            bridge.describe(key, Role::Label, text, Some(text));
        }
    }

    /// Replaces the node of a custom widget registered with `interact`. Keeps its bounds, its
    /// disabled state and its Focus and Click actions.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::accessibility::{Node, Role};
    /// # use aurea::ui::{Sense, Ui};
    /// # fn f(ui: &mut Ui<'_, u8>) {
    /// let dial = aurea::Rect::new(20.0, 20.0, 64.0, 64.0);
    /// let _ = ui.interact(1, 0, dial, Sense::Adjust, true);
    /// ui.accessible(1, 0, Node::new(Role::Slider));
    /// # }
    /// ```
    pub fn accessible(&mut self, id: Id, part: u16, mut node: Node) {
        if let Some(bridge) = &mut self.state.accessibility
            && let Some(entry) = bridge.entries.get_mut(&Key::new(id, part))
        {
            if let Some(bounds) = entry.node.bounds() {
                node.set_bounds(bounds);
            }
            if entry.node.is_disabled() {
                node.set_disabled();
            }
            for action in [Action::Focus, Action::Click] {
                if entry.node.supports_action(action) {
                    node.add_action(action);
                }
            }
            entry.node = node;
        }
    }

    /// Takes the actions queued for this part since the last call.
    ///
    /// ```rust,no_run
    /// # use aurea::ui::Ui;
    /// # use aurea::ui::accessibility::Action;
    /// # fn f(ui: &mut Ui<'_, u8>) {
    /// for request in ui.accessibility_actions(1, 0) {
    ///     if request.action == Action::Click {
    ///         println!("a screen reader pressed it");
    ///     }
    /// }
    /// # }
    /// ```
    pub fn accessibility_actions(&mut self, id: Id, part: u16) -> Vec<AccessibleAction> {
        let Some(bridge) = &mut self.state.accessibility else {
            return Vec::new();
        };
        let key = Key::new(id, part);
        let mut actions = Vec::new();
        bridge.pending.retain_mut(|(target, action)| {
            if *target != key {
                return true;
            }
            actions.push(action.clone());
            false
        });
        actions
    }

    /// Edits the node of this part, if it has one.
    pub(crate) fn with_accessible(&mut self, id: Id, part: u16, edit: impl FnOnce(&mut Node)) {
        if let Some(bridge) = &mut self.state.accessibility
            && let Some(node) = bridge.node(Key::new(id, part))
        {
            edit(node);
        }
    }

    /// Takes increment, decrement and set value for a numeric control.
    pub(crate) fn accessible_adjust(
        &mut self,
        id: Id,
        part: u16,
        value: &mut f32,
        (lo, hi): (f32, f32),
        step: f32,
    ) {
        for action in self.accessibility_actions(id, part) {
            apply_numeric(value, action.action, action.data, (lo, hi), step);
        }
    }

    /// Reports a numeric control's role, value and range.
    pub(crate) fn accessible_range(
        &mut self,
        id: Id,
        part: u16,
        role: Role,
        value: f32,
        (lo, hi): (f32, f32),
        step: f32,
    ) {
        self.with_accessible(id, part, |node| {
            node.set_role(role);
            super::set_numeric(node, f64::from(value), (f64::from(lo), f64::from(hi)));
            node.set_numeric_value_step(f64::from(step));
            node.add_action(Action::Increment);
            node.add_action(Action::Decrement);
            node.add_action(Action::SetValue);
        });
    }

    pub(crate) fn accessible_description(
        &mut self,
        id: Id,
        part: u16,
        role: Role,
        label: &str,
        value: Option<&str>,
    ) {
        if let Some(bridge) = &mut self.state.accessibility {
            bridge.describe(Key::new(id, part), role, label, value);
        }
    }
}

/// The UI's logical space, from the safe area's top left, as the view's device pixels; Android
/// places nodes by device pixels from the view.
#[cfg(target_os = "android")]
fn screen_transform(scale: f32, Insets { left, top, .. }: Insets) -> Affine {
    let scale = f64::from(scale);
    Affine::translate((f64::from(left) * scale, f64::from(top) * scale)) * Affine::scale(scale)
}

/// Applies one assistive action to a numeric control's `value`, kept within `lo..=hi`.
fn apply_numeric(
    value: &mut f32,
    action: Action,
    data: Option<ActionData>,
    (lo, hi): (f32, f32),
    step: f32,
) {
    match (action, data) {
        (Action::Increment, _) => *value = (*value + step).min(hi),
        (Action::Decrement, _) => *value = (*value - step).max(lo),
        (Action::SetValue, Some(ActionData::NumericValue(set))) if set.is_finite() && lo <= hi => {
            #[allow(clippy::cast_possible_truncation)]
            {
                *value = set.clamp(f64::from(lo), f64::from(hi)) as f32;
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    #[allow(unused_imports)]
    use super::*;

    use crate::ui::MenuItem;
    use crate::ui::widget::popup::MENU_PART;

    #[test]
    fn an_open_card_shows_its_text_and_name_and_hides_the_page() {
        use crate::ui::rig::Rig;
        let mut rig = Rig::<u8>::new((300, 200)).still();
        rig.state.set_accessibility_snapshots(true);
        rig.frame(|ui| {
            Button::new("Page")
                .show(ui, 1, Rect::new(0.0, 0.0, 80.0, 30.0))
                .expect("draw");
            ui.open_popup_card(2, Rect::new(50.0, 50.0, 200.0, 120.0));
            let mut card = ui.begin_popup_card(2).expect("draw").expect("open");
            card.accessible_name("Rename");
            let at = card.content();
            card.ui().accessible_text(3, 0, at, "Used everywhere");
            Button::new("Save")
                .show(card.ui(), 4, Rect::new(at.x, at.y + 40.0, 80.0, 30.0))
                .expect("draw");
            card.end().expect("draw");
            ui.accessible_text(5, 0, Rect::new(0.0, 0.0, 80.0, 30.0), "After");
        });
        let tree = rig.state.accessibility_snapshot();
        let shown: Vec<_> = tree.nodes().skip(1).map(|n| (n.role(), n.name())).collect();
        let expected = [
            (Role::Dialog, "Rename"),
            (Role::Label, "Used everywhere"),
            (Role::Button, "Save"),
        ];
        assert_eq!(shown, expected);
    }

    #[test]
    fn assistive_menu_actions_reject_old_openings_and_disabled_leaves() {
        let leaves = [
            MenuItem::new("Disabled").enabled(false),
            MenuItem::new("Leaf"),
        ];
        let items = [MenuItem::new("Branch").submenu(&leaves)];
        let owner = Key::new(9u8, MENU_PART);
        let mut popup = Popup::default();
        popup.open(owner, Rect::default(), 0.0, items, None);
        let old = popup.generation.value();
        popup.open(owner, Rect::default(), 0.0, items, None);
        assert_eq!(popup.accessible_action(owner, old, &[0, 1], true), None);
        assert_eq!(popup.take_path(owner), None);
        assert_eq!(
            popup.accessible_action(owner, popup.generation.value(), &[0, 0], true),
            None
        );
        assert!(popup.is_open());
        assert_eq!(
            popup.accessible_action(owner, popup.generation.value(), &[0, 1], true),
            Some(None)
        );
        assert_eq!(popup.take_path(owner), Some(vec![0, 1]));
    }

    #[test]
    fn a_dialog_and_an_open_popup_keep_their_keys_together() {
        let (dialog, popup) = ([Key::new(1u8, 0)], [Key::new(2u8, 0), Key::new(3u8, 0)]);
        assert_eq!(modal_keys::<u8>(None, None, &[]), None);
        assert_eq!(
            modal_keys(None, Some(&popup[..]), &[]).as_deref(),
            Some(&popup[..])
        );
        assert_eq!(
            modal_keys(Some(&dialog[..]), None, &[]).as_deref(),
            Some(&dialog[..])
        );
        let both = modal_keys(Some(&dialog[..]), Some(&popup[..]), &[]);
        assert_eq!(both.as_deref().map(<[_]>::len), Some(3));
    }

    use crate::render::{CpuRasterizer, Renderer};
    use crate::ui::{Button, TabBar, TextField, Theme};

    fn draw(state: &mut UiState<u8>, raster: &mut CpuRasterizer, save: bool) {
        let theme = Theme::dark();
        let mut text = "old".to_string();
        let mut ctx = raster.begin_frame().expect("begin");
        {
            let mut ui = state.frame(&mut *ctx, &theme);
            if save {
                Button::new("Save")
                    .show(&mut ui, 1, Rect::new(10.0, 10.0, 80.0, 30.0))
                    .expect("button");
            }
            TextField::new(&mut text)
                .placeholder("Name")
                .show(&mut ui, 2, Rect::new(10.0, 50.0, 150.0, 30.0))
                .expect("field");
            Button::new("Disabled")
                .enabled(false)
                .show(&mut ui, 5, Rect::new(180.0, 10.0, 100.0, 30.0))
                .expect("disabled");
            ui.accessible_text(6, 0, Rect::new(10.0, 170.0, 150.0, 20.0), "Heading");
        }
        drop(ctx);
        raster.end_frame().expect("end");
    }

    #[test]
    fn a_frame_names_its_controls_and_drops_those_it_no_longer_draws() {
        let mut state = UiState::new();
        state.set_accessibility_snapshots(true);
        let mut raster = CpuRasterizer::with_size((320, 240));
        draw(&mut state, &mut raster, true);
        let tree = state.accessibility_snapshot();
        assert!(tree.find(Role::Button, "Save").is_some());
        assert!(
            tree.find(Role::Label, "Heading").is_some(),
            "drawn text reads by name"
        );
        let name = tree.find(Role::TextInput, "Name").and_then(|n| n.value());
        assert_eq!(name, Some("old"));
        let disabled = tree.find(Role::Button, "Disabled");
        assert!(disabled.is_some_and(|n| n.is_disabled()));
        assert!(
            tree.nodes()
                .all(|n| n.role() != Role::Button || !n.name().is_empty())
        );
        draw(&mut state, &mut raster, false);
        let tree = state.accessibility_snapshot();
        assert!(tree.find(Role::Button, "Save").is_none());
    }

    #[test]
    fn an_icon_toolbar_is_named_by_tooltip_or_name_and_each_acts_alone() {
        use crate::render::Icon;
        let mut state = UiState::new();
        state.set_accessibility_snapshots(true);
        let mut raster = CpuRasterizer::with_size((320, 120));
        let theme = Theme::dark();
        let mut toolbar = |state: &mut UiState<u8>| {
            let mut ctx = raster.begin_frame().expect("begin");
            let clicked = {
                let mut ui = state.frame(&mut *ctx, &theme);
                let at = |i: f32| Rect::new(10.0 + i * 40.0, 10.0, 32.0, 32.0);
                [
                    Button::icon_only(Icon::Brush)
                        .tooltip("Brush")
                        .show(&mut ui, 1, at(0.0)),
                    Button::icon_only(Icon::Eraser)
                        .tooltip("Eraser (E)")
                        .accessible_name("Eraser")
                        .show(&mut ui, 2, at(1.0)),
                    Button::icon_only(Icon::Close)
                        .accessible_name("Close")
                        .show(&mut ui, 3, at(2.0)),
                ]
                .map(|r| r.expect("button").clicked)
            };
            drop(ctx);
            raster.end_frame().expect("end");
            clicked
        };
        toolbar(&mut state);
        let tree = state.accessibility_snapshot();
        let names: Vec<_> = tree
            .nodes()
            .filter(|n| n.role() == Role::Button)
            .map(|n| n.name())
            .collect();
        assert_eq!(names, ["Brush", "Eraser", "Close"]);
        for (i, id) in [1u8, 2, 3].into_iter().enumerate() {
            state.clicked.push(Key::new(id, 0));
            let mut expected = [false; 3];
            expected[i] = true;
            assert_eq!(toolbar(&mut state), expected, "button {id}");
        }
    }

    const TABS: [&str; 12] = ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L"];

    fn draw_tabs(state: &mut UiState<u8>, raster: &mut CpuRasterizer, picked: &mut usize) {
        let theme = Theme::dark();
        let mut ctx = raster.begin_frame().expect("begin");
        {
            let mut ui = state.frame(&mut *ctx, &theme);
            TabBar::new(&TABS, picked)
                .show(&mut ui, 1, Rect::new(10.0, 10.0, 160.0, 36.0))
                .expect("tabs");
        }
        drop(ctx);
        raster.end_frame().expect("end");
    }

    #[test]
    fn a_tab_bar_names_every_tab_and_its_edge_zone() {
        let mut state = UiState::new();
        state.set_accessibility_snapshots(true);
        let mut raster = CpuRasterizer::with_size((320, 120));
        let mut picked = 0;
        draw_tabs(&mut state, &mut raster, &mut picked);
        draw_tabs(&mut state, &mut raster, &mut picked);
        let tree = state.accessibility_snapshot();
        for label in TABS {
            assert!(tree.find(Role::Tab, label).is_some(), "{label}");
        }
        assert!(tree.find(Role::Button, "Scroll tabs right").is_some());
    }

    #[test]
    fn a_tab_not_shown_is_placed_in_the_bar_or_on_the_more_button() {
        use crate::ui::TabOverflow;
        let bar = Rect::new(10.0, 10.0, 160.0, 36.0);
        for overflow in [TabOverflow::Scroll, TabOverflow::Menu] {
            let mut state = UiState::new();
            state.set_accessibility_snapshots(true);
            let mut raster = CpuRasterizer::with_size((320, 120));
            let mut picked = 0;
            for _ in 0..2 {
                let theme = Theme::dark();
                let mut ctx = raster.begin_frame().expect("begin");
                {
                    let mut ui = state.frame(&mut *ctx, &theme);
                    TabBar::new(&TABS, &mut picked)
                        .overflow(overflow)
                        .show(&mut ui, 1, bar)
                        .expect("tabs");
                }
                drop(ctx);
                raster.end_frame().expect("end");
            }
            let tree = state.accessibility_snapshot();
            let more = tree
                .nodes()
                .find(|n| n.role() == Role::Button && n.name() == "More");
            for label in TABS {
                let at = tree.find(Role::Tab, label).and_then(|n| n.bounds());
                let at = at.unwrap_or_else(|| panic!("{overflow:?} {label}"));
                assert!(
                    at.x >= bar.x && at.right() <= bar.right(),
                    "{overflow:?} {label} at {at:?}"
                );
                if let Some(more) = more.and_then(|n| n.bounds()) {
                    let shown = at == more || at.right() <= more.x;
                    assert!(shown, "{overflow:?} {label} at {at:?}, More at {more:?}");
                }
            }
        }
    }

    #[cfg(all(test, target_os = "windows"))]
    mod win32 {
        use super::*;
        use crate::Window;
        use crate::render::{CpuRasterizer, Point, Renderer, RendererBackend};
        use crate::ui::{Button, MenuItem, Slider, TabBar, TextField, Theme, Toggle};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        };
        use windows::Win32::UI::Accessibility::{
            CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern,
            IUIAutomationSelectionItemPattern, IUIAutomationValuePattern, UIA_InvokePatternId,
            UIA_SelectionItemPatternId, UIA_ValuePatternId,
        };
        use windows::core::BSTR;

        struct ComGuard;
        impl Drop for ComGuard {
            fn drop(&mut self) {
                unsafe {
                    CoUninitialize();
                }
            }
        }

        fn draw(
            state: &mut UiState<u8>,
            raster: &mut CpuRasterizer,
            text: &mut String,
            save: bool,
        ) -> usize {
            let theme = Theme::dark();
            let mut ctx = raster.begin_frame().expect("begin");
            let clicks = {
                let mut ui = state.frame(&mut *ctx, &theme);
                let clicked = save
                    && Button::new("Save")
                        .show(&mut ui, 1, Rect::new(10.0, 10.0, 80.0, 30.0))
                        .expect("button")
                        .clicked;
                TextField::new(text)
                    .placeholder("Name")
                    .show(&mut ui, 2, Rect::new(10.0, 50.0, 150.0, 30.0))
                    .expect("field");
                Button::new("Disabled")
                    .enabled(false)
                    .show(&mut ui, 5, Rect::new(180.0, 10.0, 100.0, 30.0))
                    .expect("disabled");
                let mut on = false;
                Toggle::new(&mut on)
                    .label("Flag")
                    .show(&mut ui, 3, Rect::new(10.0, 90.0, 150.0, 30.0))
                    .expect("toggle");
                let mut value = 0.5;
                Slider::new(&mut value, 0.0..=1.0)
                    .show(&mut ui, 4, Rect::new(10.0, 130.0, 150.0, 30.0))
                    .expect("slider");
                ui.accessible_text(6, 0, Rect::new(10.0, 170.0, 150.0, 20.0), "Heading");
                usize::from(clicked)
            };
            drop(ctx);
            raster.end_frame().expect("end");
            clicks
        }

        fn named(
            automation: &IUIAutomation,
            root: &IUIAutomationElement,
            label: &str,
        ) -> Option<IUIAutomationElement> {
            let walker = unsafe { automation.RawViewWalker() }.expect("walker");
            let mut next = unsafe { walker.GetFirstChildElement(root) }.ok();
            while let Some(node) = next {
                if unsafe { node.CurrentName() }.is_ok_and(|name| name == label) {
                    return Some(node);
                }
                next = unsafe { walker.GetNextSiblingElement(&node) }.ok();
            }
            None
        }

        fn draw_menu(
            state: &mut UiState<u8>,
            raster: &mut CpuRasterizer,
            open: bool,
        ) -> Option<Vec<usize>> {
            let theme = Theme::dark();
            let mut ctx = raster.begin_frame().expect("begin");
            let picked = {
                let mut ui = state.frame(&mut *ctx, &theme);
                assert!(
                    !Button::new("Behind")
                        .show(&mut ui, 1, Rect::new(0.0, 0.0, 320.0, 240.0))
                        .expect("behind")
                        .clicked
                );
                if open {
                    let children = [MenuItem::new("Leaf")];
                    ui.open_menu(
                        9,
                        Point::new(20.0, 20.0),
                        [MenuItem::new("Branch").submenu(&children)],
                    );
                }
                ui.menu_picked_path(9)
            };
            drop(ctx);
            raster.end_frame().expect("end");
            picked
        }

        #[test]
        #[ignore = "native UI Automation; run serially on the UI thread"]
        fn native_menu_invocation_opens_submenus_and_selects_leaf_paths() {
            let mut window =
                Window::new("Aurea menu accessibility test", (320, 240)).expect("window");
            let canvas = Canvas::new((320, 240), RendererBackend::Cpu).expect("canvas");
            window.set_content(canvas.clone()).expect("content");
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() }.expect("COM");
            let _com = ComGuard;
            let automation: IUIAutomation =
                unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
                    .expect("UIA");
            let mut state = UiState::new();
            state.set_reduced_motion(true);
            state.enable_accessibility(&canvas, "Menu").expect("bridge");
            let mut raster = CpuRasterizer::with_size((320, 240));
            draw_menu(&mut state, &mut raster, true);
            let root = unsafe { automation.ElementFromHandle(HWND(canvas.native_handle())) }
                .expect("root");
            draw_menu(&mut state, &mut raster, false);
            assert!(named(&automation, &root, "Behind").is_none());
            let branch = named(&automation, &root, "Branch").expect("branch");
            let invoke: IUIAutomationInvokePattern =
                unsafe { branch.GetCurrentPatternAs(UIA_InvokePatternId) }.expect("invoke");
            unsafe { invoke.Invoke() }.expect("open child");
            draw_menu(&mut state, &mut raster, false);
            let leaf = named(&automation, &root, "Leaf").expect("leaf");
            let invoke: IUIAutomationInvokePattern =
                unsafe { leaf.GetCurrentPatternAs(UIA_InvokePatternId) }.expect("invoke");
            unsafe { invoke.Invoke() }.expect("select leaf");
            assert_eq!(draw_menu(&mut state, &mut raster, false), Some(vec![0, 0]));
            assert!(named(&automation, &root, "Leaf").is_none());
            assert!(named(&automation, &root, "Behind").is_some());
        }

        #[test]
        #[ignore = "native UI Automation; run serially on the UI thread"]
        fn native_canvas_exposes_names_values_and_routes_invoke_without_stale_targets() {
            let mut window = Window::new("Aurea accessibility test", (320, 240)).expect("window");
            let canvas = Canvas::new((320, 240), RendererBackend::Cpu).expect("canvas");
            window.set_content(canvas.clone()).expect("content");
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() }.expect("COM");
            let _com = ComGuard;
            let automation: IUIAutomation =
                unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
                    .expect("UIA");
            let mut state = UiState::new();
            state.set_reduced_motion(true);
            state
                .enable_accessibility(&canvas, "Settings")
                .expect("bridge");
            let mut raster = CpuRasterizer::with_size((320, 240));
            let mut text = "old".to_string();
            draw(&mut state, &mut raster, &mut text, true);
            let root = unsafe { automation.ElementFromHandle(HWND(canvas.native_handle())) }
                .expect("native root");
            draw(&mut state, &mut raster, &mut text, true);
            assert!(named(&automation, &root, "Save").is_some());
            assert!(
                named(&automation, &root, "Heading").is_some(),
                "drawn text reads by name"
            );
            let save = named(&automation, &root, "Save").expect("Save");
            let invoke: IUIAutomationInvokePattern =
                unsafe { save.GetCurrentPatternAs(UIA_InvokePatternId) }.expect("invoke pattern");
            unsafe { invoke.Invoke() }.expect("invoke");
            assert_eq!(draw(&mut state, &mut raster, &mut text, true), 1);
            let field = named(&automation, &root, "Name").expect("Name");
            let value: IUIAutomationValuePattern =
                unsafe { field.GetCurrentPatternAs(UIA_ValuePatternId) }.expect("value pattern");
            unsafe { value.SetValue(&BSTR::from("한글 updated")) }.expect("set value");
            draw(&mut state, &mut raster, &mut text, true);
            assert_eq!(text, "한글 updated");
            let disabled = named(&automation, &root, "Disabled").expect("disabled");
            assert!(
                !unsafe { disabled.CurrentIsEnabled() }
                    .expect("enabled")
                    .as_bool()
            );
            draw(&mut state, &mut raster, &mut text, false);
            assert!(named(&automation, &root, "Save").is_none());
            assert!(unsafe { invoke.Invoke() }.is_err());
            state.disable_accessibility();
            assert!(state.accessibility.is_none());
        }

        const TABS: [&str; 12] = [
            "Tab 1", "Tab 2", "Tab 3", "Tab 4", "Tab 5", "Tab 6", "Tab 7", "Tab 8", "Tab 9",
            "Tab 10", "Tab 11", "Tab 12",
        ];

        fn draw_tabs(state: &mut UiState<u8>, raster: &mut CpuRasterizer, picked: &mut usize) {
            let theme = Theme::dark();
            let mut ctx = raster.begin_frame().expect("begin");
            {
                let mut ui = state.frame(&mut *ctx, &theme);
                TabBar::new(&TABS, picked)
                    .show(&mut ui, 1, Rect::new(10.0, 10.0, 160.0, 36.0))
                    .expect("tabs");
            }
            drop(ctx);
            raster.end_frame().expect("end");
        }

        #[test]
        #[ignore = "native UI Automation; run serially on the UI thread"]
        fn native_tab_bar_lists_tabs_out_of_view_and_names_its_edge_zones() {
            let mut window =
                Window::new("Aurea tab accessibility test", (320, 120)).expect("window");
            let canvas = Canvas::new((320, 120), RendererBackend::Cpu).expect("canvas");
            window.set_content(canvas.clone()).expect("content");
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() }.expect("COM");
            let _com = ComGuard;
            let automation: IUIAutomation =
                unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
                    .expect("UIA");
            let mut state = UiState::new();
            state.set_reduced_motion(true);
            state.enable_accessibility(&canvas, "Tabs").expect("bridge");
            let mut raster = CpuRasterizer::with_size((320, 120));
            let mut picked = 0;
            draw_tabs(&mut state, &mut raster, &mut picked);
            let root = unsafe { automation.ElementFromHandle(HWND(canvas.native_handle())) }
                .expect("native root");
            draw_tabs(&mut state, &mut raster, &mut picked);
            for label in TABS {
                assert!(named(&automation, &root, label).is_some(), "{label}");
            }
            let zone = named(&automation, &root, "Scroll tabs right").expect("right zone");
            assert!(
                !unsafe { zone.CurrentIsKeyboardFocusable() }
                    .expect("focusable")
                    .as_bool()
            );
            let last = named(&automation, &root, "Tab 12").expect("Tab 12");
            let select: IUIAutomationSelectionItemPattern =
                unsafe { last.GetCurrentPatternAs(UIA_SelectionItemPatternId) }.expect("select");
            unsafe { select.Select() }.expect("select");
            draw_tabs(&mut state, &mut raster, &mut picked);
            assert_eq!(picked, 11, "a tab out of view picks by the tree");
        }
    }
}
