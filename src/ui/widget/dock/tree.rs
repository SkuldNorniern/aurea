//! The arrangement docked panels are in: groups of tabs, split side by side or one above the other,
//! any number deep.

use std::mem;
use std::ops::Range;

use super::plan::DockPlan;
use crate::render::{Point, Rect};
use crate::ui::layout::Axis;

/// Where a panel goes next to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DockSide {
    /// Left of the group.
    Left,
    /// Right of the group.
    Right,
    /// Above the group.
    Top,
    /// Below the group.
    Bottom,
    /// Into the same group, as another tab.
    Center,
}

impl DockSide {
    /// The side of `rect` a point falls in: the middle third is the centre, the rest goes to the
    /// nearest edge.
    pub fn at(rect: Rect, point: Point) -> Self {
        let u = ((point.x - rect.x) / rect.width.max(1.0)).clamp(0.0, 1.0);
        let v = ((point.y - rect.y) / rect.height.max(1.0)).clamp(0.0, 1.0);
        let middle = |t: f32| (1.0 / 3.0..=2.0 / 3.0).contains(&t);
        if middle(u) && middle(v) {
            return Self::Center;
        }
        let edges = [
            (u, Self::Left),
            (1.0 - u, Self::Right),
            (v, Self::Top),
            (1.0 - v, Self::Bottom),
        ];
        edges
            .into_iter()
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(Self::Center, |(_, side)| side)
    }

    /// The part of `rect` a panel docked on this side takes.
    pub fn preview(self, rect: Rect) -> Rect {
        match self {
            Self::Left => rect.split_left(rect.width / 2.0, 0.0).0,
            Self::Right => rect.split_right(rect.width / 2.0, 0.0).0,
            Self::Top => rect.split_top(rect.height / 2.0, 0.0).0,
            Self::Bottom => rect.split_bottom(rect.height / 2.0, 0.0).0,
            Self::Center => rect,
        }
    }
}

/// Which way a split lays out its two parts.
#[deprecated(since = "0.2.0", note = "use `ui::layout::Axis`")]
pub type DockAxis = Axis;

#[derive(Clone, Debug)]
enum Node<P> {
    Tabs {
        panels: Vec<P>,
        active: usize,
        collapsed: bool,
    },
    Split {
        axis: Axis,
        ratio: f32,
        parts: Box<[Node<P>; 2]>,
    },
}

impl<P> Node<P> {
    const fn empty() -> Self {
        Self::Tabs {
            panels: Vec::new(),
            active: 0,
            collapsed: false,
        }
    }
}

/// One group of tabs, as laid out.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct DockGroup {
    /// The whole group: its tab strip and its content.
    pub rect: Rect,
    /// Tab strip.
    pub strip: Rect,
    /// Panel content area.
    pub content: Rect,
    /// Its panels' place in [`DockLayout::panels`].
    pub tabs: Range<usize>,
    /// Which of them shows, counted within the group.
    pub active: usize,
    /// Folded to a column of icons: `strip` is that column and `content` is empty.
    pub collapsed: bool,
}

/// The space between the two parts of a split, which drags to resize it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct DockBar {
    /// Where the bar is drawn.
    pub rect: Rect,
    /// The room the split shares out.
    pub span: Rect,
    /// Direction of the split.
    pub axis: Axis,
    /// Which split, in [`DockTree::set_ratio`]'s numbering.
    pub index: usize,
}

/// Where the groups and bars of a [`DockTree`] land in a rect.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct DockLayout<P> {
    /// Tab groups, in layout order.
    pub groups: Vec<DockGroup>,
    /// All panels, in group order.
    pub panels: Vec<P>,
    /// Split bars, for dragging.
    pub bars: Vec<DockBar>,
}

impl<P> Default for DockLayout<P> {
    fn default() -> Self {
        Self {
            groups: Vec::new(),
            panels: Vec::new(),
            bars: Vec::new(),
        }
    }
}

impl<P: Copy> DockLayout<P> {
    /// The panel each group shows and the rect to draw it in.
    pub fn visible(&self) -> impl Iterator<Item = (P, Rect)> + '_ {
        self.groups.iter().filter_map(|group| {
            let at = group.tabs.start + group.active;
            (at < group.tabs.end && !group.collapsed)
                .then(|| self.panels.get(at).map(|p| (*p, group.content)))
                .flatten()
        })
    }

    /// The group whose rect holds `point`.
    pub fn group_at(&self, point: Point) -> Option<&DockGroup> {
        self.groups.iter().find(|group| group.rect.contains(point))
    }
}

/// Sizes a layout works with.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct DockMetrics {
    /// Height of a group's tab strip.
    pub strip: f32,
    /// The bar between split parts.
    pub gap: f32,
    /// The least a part is squeezed to while there is room.
    pub min_part: f32,
}

impl DockMetrics {
    /// Metrics with a `strip` high tab strip, `gap` wide bars and parts no smaller than `min_part`.
    pub const fn new(strip: f32, gap: f32, min_part: f32) -> Self {
        Self {
            strip,
            gap,
            min_part,
        }
    }
}

/// Panels arranged in tabbed groups split across a rect.
#[derive(Clone, Debug)]
pub struct DockTree<P> {
    root: Option<Node<P>>,
}

impl<P> Default for DockTree<P> {
    fn default() -> Self {
        Self { root: None }
    }
}

impl<P: Copy + PartialEq> DockTree<P> {
    pub(super) fn root_plan(&self) -> Option<DockPlan<P>> {
        self.root.as_ref().map(node_plan)
    }

    pub(super) fn from_root_plan(plan: &DockPlan<P>, seen: &mut Vec<P>) -> Self {
        Self {
            root: node_from_plan(plan, seen),
        }
    }

    /// One group holding `panel`.
    pub fn new(panel: P) -> Self {
        Self {
            root: Some(Node::Tabs {
                panels: vec![panel],
                active: 0,
                collapsed: false,
            }),
        }
    }

    /// Whether there are no panels.
    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    /// Whether `panel` is docked anywhere.
    pub fn contains(&self, panel: P) -> bool {
        self.root
            .as_ref()
            .is_some_and(|root| group_of(root, panel).is_some())
    }

    /// The tabs of the group holding `panel`, in order.
    pub fn group_of(&self, panel: &P) -> Option<&[P]> {
        let root = self.root.as_ref()?;
        group_of(root, *panel).map(|(panels, _)| panels)
    }

    /// Puts `panel` beside the first of `homes` that is docked, on that home's side and with its
    /// share, or as `fallback` says when none is. False when it could not go in.
    pub fn place(
        &mut self,
        panel: P,
        homes: impl IntoIterator<Item = (P, DockSide, f32)>,
        fallback: (P, DockSide, f32),
    ) -> bool {
        let (beside, side, share) = homes
            .into_iter()
            .find(|(beside, _, _)| self.contains(*beside))
            .unwrap_or(fallback);
        self.insert_sized(panel, beside, side, share)
    }

    /// Shows `panel`. Activates it when docked, else places it as [`Self::place`] does and
    /// activates it.
    pub fn reopen(
        &mut self,
        panel: P,
        homes: impl IntoIterator<Item = (P, DockSide, f32)>,
        fallback: (P, DockSide, f32),
    ) -> bool {
        if self.contains(panel) {
            return self.activate(panel);
        }
        self.place(panel, homes, fallback) && self.activate(panel)
    }

    /// Puts `panel` on `side` of the group holding `beside`, the new part taking half the room.
    pub fn insert(&mut self, panel: P, beside: P, side: DockSide) -> bool {
        self.insert_sized(panel, beside, side, 0.5)
    }

    /// Like [`DockTree::insert`], the new part taking `share` of the room. [`DockSide::Center`]
    /// adds a tab, so it ignores `share`.
    pub fn insert_sized(&mut self, panel: P, beside: P, side: DockSide, share: f32) -> bool {
        let Some(root) = self.root.as_mut() else {
            *self = Self::new(panel);
            return true;
        };
        if group_of(root, panel).is_some() {
            return false;
        }
        let Some(node) = group_of_mut(root, beside) else {
            return false;
        };
        place(node, panel, side, share);
        true
    }

    /// Takes `panel` out. Its room goes to the neighbour. False if it isn't docked.
    pub fn remove(&mut self, panel: P) -> bool {
        let Some(root) = self.root.as_mut() else {
            return false;
        };
        match remove_in(root, panel) {
            Removed::No => false,
            Removed::Yes => true,
            Removed::Emptied => {
                self.root = None;
                true
            }
        }
    }

    /// Moves `panel` to `side` of the group holding `beside`. With `beside` equal to `panel`, it
    /// moves beside another tab of its own group. False if there is no such tab.
    pub fn move_to(&mut self, panel: P, beside: P, side: DockSide) -> bool {
        let Some(root) = self.root.as_ref() else {
            return false;
        };
        let target = if panel == beside {
            if side == DockSide::Center {
                return false;
            }
            match group_of(root, panel) {
                Some((panels, _)) => match panels.iter().find(|p| **p != panel) {
                    Some(other) => *other,
                    None => return false,
                },
                None => return false,
            }
        } else {
            beside
        };
        if group_of(root, target).is_none() || !self.remove(panel) {
            return false;
        }
        self.insert(panel, target, side)
    }

    /// Puts `panel`'s tab at place `to` in its own group, the last when past the end. False when it
    /// was there already or isn't docked.
    ///
    /// ```
    /// use aurea::ui::{DockSide, DockTree};
    ///
    /// let mut tree = DockTree::new('a');
    /// tree.insert('b', 'a', DockSide::Center);
    /// assert!(tree.move_tab('b', 0));
    /// assert_eq!(tree.group_of(&'a'), Some(&['b', 'a'][..]));
    /// ```
    pub fn move_tab(&mut self, panel: P, to: usize) -> bool {
        let found = self
            .root
            .as_mut()
            .and_then(|root| group_of_mut(root, panel));
        let Some(Node::Tabs { panels, active, .. }) = found else {
            return false;
        };
        let Some(from) = panels.iter().position(|p| *p == panel) else {
            return false;
        };
        let to = to.min(panels.len() - 1);
        let shown = panels.get(*active).copied();
        let moved = panels.remove(from);
        panels.insert(to, moved);
        *active = panels
            .iter()
            .position(|p| Some(*p) == shown)
            .unwrap_or(*active);
        from != to
    }

    /// Shows `panel` in its group.
    pub fn activate(&mut self, panel: P) -> bool {
        let found = self
            .root
            .as_mut()
            .and_then(|root| group_of_mut(root, panel));
        let Some(Node::Tabs { panels, active, .. }) = found else {
            return false;
        };
        let Some(at) = panels.iter().position(|p| *p == panel) else {
            return false;
        };
        *active = at;
        true
    }

    /// Whether `panel` is the one its group shows.
    pub fn is_active(&self, panel: P) -> bool {
        let found = self.root.as_ref().and_then(|root| group_of(root, panel));
        found.is_some_and(|(panels, active)| panels.get(active) == Some(&panel))
    }

    /// Folds the group holding `panel` to a column of icons, or opens it again. `false` when the
    /// panel is not in the tree or the group was already so.
    pub fn collapse(&mut self, panel: P, collapsed: bool) -> bool {
        let found = self
            .root
            .as_mut()
            .and_then(|root| group_of_mut(root, panel));
        let Some(Node::Tabs { collapsed: now, .. }) = found else {
            return false;
        };
        mem::replace(now, collapsed) != collapsed
    }

    /// Whether the group holding `panel` is folded to icons.
    pub fn is_collapsed(&self, panel: P) -> bool {
        let found = self.root.as_ref().and_then(|root| group_node(root, panel));
        matches!(
            found,
            Some(Node::Tabs {
                collapsed: true,
                ..
            })
        )
    }

    /// Sets split `index`'s first part to `ratio` of its room, clamped to 0 to 1. The minimum
    /// size is applied when laying out.
    pub fn set_ratio(&mut self, index: usize, ratio: f32) -> bool {
        let Some(root) = self.root.as_mut() else {
            return false;
        };
        let mut seen = 0;
        split_at(root, index, &mut seen).is_some_and(|slot| {
            *slot = ratio_of(ratio);
            true
        })
    }

    /// Lays the tree out in `rect` into `out`, which is cleared first.
    pub fn layout(&self, rect: Rect, metrics: DockMetrics, out: &mut DockLayout<P>) {
        out.groups.clear();
        out.panels.clear();
        out.bars.clear();
        if let Some(root) = &self.root {
            let mut splits = 0;
            lay_out(root, rect, metrics, out, &mut splits);
        }
    }
}

fn group_of<P: Copy + PartialEq>(node: &Node<P>, panel: P) -> Option<(&[P], usize)> {
    match node {
        Node::Tabs { panels, active, .. } => panels
            .contains(&panel)
            .then_some((panels.as_slice(), *active)),
        Node::Split { parts, .. } => parts.iter().find_map(|part| group_of(part, panel)),
    }
}

fn group_node<P: Copy + PartialEq>(node: &Node<P>, panel: P) -> Option<&Node<P>> {
    match node {
        Node::Tabs { panels, .. } => panels.contains(&panel).then_some(node),
        Node::Split { parts, .. } => parts.iter().find_map(|part| group_node(part, panel)),
    }
}

fn group_of_mut<P: Copy + PartialEq>(node: &mut Node<P>, panel: P) -> Option<&mut Node<P>> {
    match node {
        Node::Tabs { panels, .. } => {
            if panels.contains(&panel) {
                Some(node)
            } else {
                None
            }
        }
        Node::Split { parts, .. } => parts.iter_mut().find_map(|part| group_of_mut(part, panel)),
    }
}

fn ratio_of(ratio: f32) -> f32 {
    if ratio.is_nan() {
        0.5
    } else {
        ratio.clamp(0.0, 1.0)
    }
}

fn place<P>(node: &mut Node<P>, panel: P, side: DockSide, share: f32) {
    if let (DockSide::Center, Node::Tabs { panels, active, .. }) = (side, &mut *node) {
        panels.push(panel);
        *active = panels.len() - 1;
        return;
    }
    let old = mem::replace(node, Node::empty());
    let new = Node::Tabs {
        panels: vec![panel],
        active: 0,
        collapsed: false,
    };
    let share = if share.is_nan() {
        0.5
    } else {
        share.clamp(0.05, 0.95)
    };
    let (axis, ratio, parts) = match side {
        DockSide::Left => (Axis::Row, share, [new, old]),
        DockSide::Top => (Axis::Column, share, [new, old]),
        DockSide::Right => (Axis::Row, 1.0 - share, [old, new]),
        DockSide::Bottom | DockSide::Center => (Axis::Column, 1.0 - share, [old, new]),
    };
    *node = Node::Split {
        axis,
        ratio,
        parts: Box::new(parts),
    };
}

enum Removed {
    No,
    Yes,
    /// The node held nothing else and has to go.
    Emptied,
}

fn remove_in<P: Copy + PartialEq>(node: &mut Node<P>, panel: P) -> Removed {
    match node {
        Node::Tabs { panels, active, .. } => {
            let Some(at) = panels.iter().position(|p| *p == panel) else {
                return Removed::No;
            };
            panels.remove(at);
            if panels.is_empty() {
                return Removed::Emptied;
            }
            if at < *active || *active >= panels.len() {
                *active = active.saturating_sub(1);
            }
            Removed::Yes
        }
        Node::Split { parts, .. } => {
            for i in 0..2 {
                match remove_in(&mut parts[i], panel) {
                    Removed::No => {}
                    Removed::Yes => return Removed::Yes,
                    Removed::Emptied => {
                        let kept = mem::replace(&mut parts[1 - i], Node::empty());
                        *node = kept;
                        return Removed::Yes;
                    }
                }
            }
            Removed::No
        }
    }
}

fn split_at<'n, P>(node: &'n mut Node<P>, index: usize, seen: &mut usize) -> Option<&'n mut f32> {
    let Node::Split { ratio, parts, .. } = node else {
        return None;
    };
    if *seen == index {
        return Some(ratio);
    }
    *seen += 1;
    let [first, second] = &mut **parts;
    if let Some(found) = split_at(first, index, seen) {
        return Some(found);
    }
    split_at(second, index, seen)
}

fn lay_out<P: Copy>(
    node: &Node<P>,
    rect: Rect,
    metrics: DockMetrics,
    out: &mut DockLayout<P>,
    splits: &mut usize,
) {
    match node {
        Node::Tabs {
            panels,
            active,
            collapsed,
        } => {
            let start = out.panels.len();
            out.panels.extend_from_slice(panels);
            let (strip, content) = if *collapsed {
                (
                    rect,
                    Rect::new(rect.x, rect.y + rect.height, rect.width, 0.0),
                )
            } else {
                rect.split_top(metrics.strip.min(rect.height), 0.0)
            };
            out.groups.push(DockGroup {
                rect,
                strip,
                content,
                tabs: start..out.panels.len(),
                active: (*active).min(panels.len().saturating_sub(1)),
                collapsed: *collapsed,
            });
        }
        Node::Split { axis, ratio, parts } => {
            let index = *splits;
            *splits += 1;
            let fixed = [
                folded_size(&parts[0], *axis, metrics),
                folded_size(&parts[1], *axis, metrics),
            ];
            let (first, bar, second) = divide(rect, *axis, *ratio, metrics, fixed);
            out.bars.push(DockBar {
                rect: bar,
                span: rect,
                axis: *axis,
                index,
            });
            lay_out(&parts[0], first, metrics, out, splits);
            lay_out(&parts[1], second, metrics, out, splits);
        }
    }
}

/// How much of a split a collapsed group takes: one icon wide, or one icon tall for each tab.
fn folded_size<P>(node: &Node<P>, axis: Axis, metrics: DockMetrics) -> Option<f32> {
    let Node::Tabs {
        panels,
        collapsed: true,
        ..
    } = node
    else {
        return None;
    };
    Some(match axis {
        Axis::Row => metrics.strip,
        Axis::Column => metrics.strip * f32::from(u16::try_from(panels.len()).unwrap_or(u16::MAX)),
    })
}

fn divide(
    rect: Rect,
    axis: Axis,
    ratio: f32,
    metrics: DockMetrics,
    fixed: [Option<f32>; 2],
) -> (Rect, Rect, Rect) {
    let length = match axis {
        Axis::Row => rect.width,
        Axis::Column => rect.height,
    };
    let room = (length - metrics.gap).max(0.0);
    let least = metrics.min_part.min(room / 2.0);
    let first = match fixed {
        [Some(size), _] => size.min(room),
        [None, Some(size)] => (room - size).max(0.0),
        [None, None] => (room * ratio).clamp(least, room - least),
    };
    match axis {
        Axis::Row => {
            let (a, rest) = rect.split_left(first, 0.0);
            let (bar, b) = rest.split_left(metrics.gap.min(rest.width), 0.0);
            (a, bar, b)
        }
        Axis::Column => {
            let (a, rest) = rect.split_top(first, 0.0);
            let (bar, b) = rest.split_top(metrics.gap.min(rest.height), 0.0);
            (a, bar, b)
        }
    }
}

fn node_plan<P: Copy>(node: &Node<P>) -> DockPlan<P> {
    match node {
        Node::Tabs {
            panels,
            active,
            collapsed: false,
        } => DockPlan::Tabs {
            panels: panels.clone(),
            active: *active,
        },
        Node::Tabs {
            panels,
            active,
            collapsed: true,
        } => DockPlan::Collapsed {
            panels: panels.clone(),
            active: *active,
        },
        Node::Split { axis, ratio, parts } => DockPlan::Split {
            axis: *axis,
            ratio: *ratio,
            first: Box::new(node_plan(&parts[0])),
            second: Box::new(node_plan(&parts[1])),
        },
    }
}

fn node_from_plan<P: Copy + PartialEq>(plan: &DockPlan<P>, seen: &mut Vec<P>) -> Option<Node<P>> {
    match plan {
        DockPlan::Tabs { panels, active } => tabs_from_plan(panels, *active, false, seen),
        DockPlan::Collapsed { panels, active } => tabs_from_plan(panels, *active, true, seen),
        DockPlan::Split {
            axis,
            ratio,
            first,
            second,
        } => match (node_from_plan(first, seen), node_from_plan(second, seen)) {
            (Some(a), Some(b)) => Some(Node::Split {
                axis: *axis,
                ratio: ratio_of(*ratio),
                parts: Box::new([a, b]),
            }),
            (part, None) | (None, part) => part,
        },
    }
}

fn tabs_from_plan<P: Copy + PartialEq>(
    panels: &[P],
    active: usize,
    collapsed: bool,
    seen: &mut Vec<P>,
) -> Option<Node<P>> {
    let start = seen.len();
    for &p in panels {
        if !seen.contains(&p) {
            seen.push(p);
        }
    }
    let own = seen[start..].to_vec();
    if own.is_empty() {
        return None;
    }
    let active = panels
        .get(active)
        .and_then(|named| own.iter().position(|p| p == named))
        .unwrap_or_else(|| active.min(own.len() - 1));
    Some(Node::Tabs {
        panels: own,
        active,
        collapsed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panel_goes_by_the_first_home_docked_and_comes_back_active() {
        let mut tree = DockTree::new(1_u8);
        assert!(tree.place(
            2,
            [(9, DockSide::Left, 0.3), (1, DockSide::Right, 0.3)],
            (1, DockSide::Left, 0.5)
        ));
        assert_eq!(tree.group_of(&2), Some(&[2_u8][..]));
        assert!(
            tree.place(3, [(9, DockSide::Left, 0.3)], (2, DockSide::Center, 0.5)),
            "the fallback"
        );
        assert_eq!(tree.group_of(&3), Some(&[2_u8, 3][..]));
        assert!(
            tree.reopen(2, [], (1, DockSide::Left, 0.5)),
            "docked: only made active"
        );
        assert!(tree.is_active(2));
        assert!(
            !tree.place(4, [], (9, DockSide::Left, 0.5)),
            "nowhere to go"
        );
    }

    const METRICS: DockMetrics = DockMetrics {
        strip: 20.0,
        gap: 4.0,
        min_part: 40.0,
    };

    const AREA: (f32, f32) = (404.0, 300.0);

    fn layout(tree: &DockTree<u8>) -> DockLayout<u8> {
        let mut out = DockLayout::default();
        tree.layout(Rect::new(0.0, 0.0, AREA.0, AREA.1), METRICS, &mut out);
        out
    }

    #[test]
    fn a_collapsed_group_folds_to_an_icon_column_and_opens_again() {
        let mut tree = DockTree::new(1);
        tree.insert(2, 1, DockSide::Right);
        tree.insert(3, 2, DockSide::Center);
        assert!(!tree.is_collapsed(2));
        assert!(tree.collapse(2, true));
        assert!(!tree.collapse(2, true), "already");
        assert!(tree.is_collapsed(3), "any panel of the group");
        assert!(!tree.is_collapsed(1));
        assert!(!tree.collapse(9, true), "not in the tree");
        assert!(tree.collapse(2, false));
        assert!(!tree.is_collapsed(3));
    }

    #[test]
    fn a_collapsed_group_takes_one_icon_column_of_the_room() {
        let mut tree = DockTree::new(1);
        tree.insert(2, 1, DockSide::Right);
        tree.insert(3, 2, DockSide::Center);
        tree.collapse(2, true);
        let out = layout(&tree);
        let folded = &out.groups[1];
        assert!(folded.collapsed);
        assert_eq!(folded.rect.width, METRICS.strip, "one icon wide");
        assert_eq!(folded.strip, folded.rect);
        assert_eq!(folded.content.height, 0.0);
        assert_eq!(
            out.groups[0].rect.width,
            AREA.0 - METRICS.strip - METRICS.gap
        );
        let visible: Vec<_> = out.visible().map(|(p, _)| p).collect();
        assert_eq!(visible, [1], "a folded group shows no panel");
        tree.collapse(2, false);
        assert_eq!(
            layout(&tree).groups[1].rect.width,
            (AREA.0 - METRICS.gap) / 2.0
        );
    }

    #[test]
    fn insert_splits_and_tabs() {
        let mut tree = DockTree::new(1);
        assert!(tree.insert(2, 1, DockSide::Right));
        assert!(tree.insert(3, 2, DockSide::Center));
        let out = layout(&tree);
        assert_eq!(out.groups.len(), 2);
        // two halves with the bar between
        let half = (AREA.0 - METRICS.gap) / 2.0;
        assert_eq!(out.groups[0].rect, Rect::new(0.0, 0.0, half, AREA.1));
        assert_eq!(out.groups[1].rect.x, half + METRICS.gap);
        assert_eq!(out.bars[0].rect, Rect::new(half, 0.0, METRICS.gap, AREA.1));
        let visible: Vec<_> = out.visible().map(|(p, _)| p).collect();
        assert_eq!(visible, [1, 3], "the newest tab shows");
        assert_eq!(out.groups[1].content.y, METRICS.strip);
    }

    #[test]
    fn insert_refuses_what_it_cannot_place() {
        let mut tree = DockTree::new(1);
        assert!(!tree.insert(1, 1, DockSide::Left), "already docked");
        assert!(!tree.insert(4, 9, DockSide::Left), "nothing to go beside");
        assert_eq!(layout(&tree).groups.len(), 1);
    }

    #[test]
    fn removing_the_last_tab_gives_the_room_back() {
        let mut tree = DockTree::new(1);
        tree.insert(2, 1, DockSide::Bottom);
        tree.insert(3, 2, DockSide::Left);
        assert!(tree.remove(2));
        assert!(!tree.remove(2));
        assert_eq!(layout(&tree).groups.len(), 2);
        tree.remove(1);
        let out = layout(&tree);
        assert_eq!(out.groups.len(), 1);
        assert_eq!(out.groups[0].rect, Rect::new(0.0, 0.0, AREA.0, AREA.1));
        tree.remove(3);
        assert!(tree.is_empty());
        assert!(tree.insert(5, 0, DockSide::Left), "an empty tree takes any");
    }

    #[test]
    fn moving_a_tab_out_of_its_group() {
        let mut tree = DockTree::new(1);
        tree.insert(2, 1, DockSide::Center);
        assert!(tree.is_active(2));
        assert!(tree.move_to(2, 2, DockSide::Top));
        let out = layout(&tree);
        assert_eq!(out.groups.len(), 2);
        assert_eq!(out.bars[0].axis, Axis::Column);
        assert!(!tree.move_to(1, 1, DockSide::Left), "alone in its group");
        assert!(tree.move_to(1, 2, DockSide::Center));
        assert_eq!(layout(&tree).groups.len(), 1);
        assert!(tree.activate(2));
        assert!(tree.is_active(2) && !tree.is_active(1));
    }

    #[test]
    fn ratios_follow_the_split_order_and_keep_a_minimum() {
        let mut tree = DockTree::new(1);
        tree.insert(2, 1, DockSide::Right);
        tree.insert(3, 2, DockSide::Bottom);
        assert!(tree.set_ratio(1, 0.25));
        assert!(!tree.set_ratio(2, 0.5));
        let out = layout(&tree);
        assert_eq!(out.bars[1].index, 1);
        assert_eq!(out.groups[1].rect.height, (AREA.1 - METRICS.gap) * 0.25);
        tree.set_ratio(0, 0.0);
        assert_eq!(layout(&tree).groups[0].rect.width, METRICS.min_part);
    }

    #[test]
    fn drop_sides_come_from_where_the_pointer_is() {
        let r = Rect::new(0.0, 0.0, 300.0, 300.0);
        assert_eq!(DockSide::at(r, Point::new(150.0, 150.0)), DockSide::Center);
        assert_eq!(DockSide::at(r, Point::new(10.0, 150.0)), DockSide::Left);
        assert_eq!(DockSide::at(r, Point::new(150.0, 290.0)), DockSide::Bottom);
        assert_eq!(
            DockSide::Right.preview(r),
            Rect::new(150.0, 0.0, 150.0, 300.0)
        );
    }
}
