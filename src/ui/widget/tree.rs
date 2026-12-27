//! A tree: a [`ListView`] of rows that open and close, for file browsers and outlines. The app owns
//! the nodes; only rows in sight are drawn, so it can load children when a key turns up in
//! `expanded`.

use std::collections::HashSet;
use std::fmt;
use std::thread;

use super::look::Look;
use crate::AureaResult;
use crate::render::{Color, Point, Rect};
use crate::ui::component::FocusRing;
use crate::ui::frame::{Eased, Response, Ui};
use crate::ui::paint::{Component, Label, Mark, MarkShape};
use crate::ui::state::WidgetId;
use crate::ui::theme::Theme;
use crate::ui::widget::scroll::{ListRows, ListView};
use crate::window::KeyCode;

/// How a tree looks.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct TreeStyle {
    /// Fill of the pick.
    pub picked: Color,
    /// Fill under the pointer.
    pub hover: Color,
    /// Colour of the labels.
    pub text: Color,
    /// Colour of the chevrons.
    pub chevron: Color,
    /// How far each depth is set in.
    pub indent: f32,
    /// Row height.
    pub row: f32,
}

crate::ui::builders::builders!(TreeStyle {
    picked: Color,
    hover: Color,
    text: Color,
    chevron: Color,
    indent: f32,
    row: f32,
});

impl TreeStyle {
    /// Creates the default style from `theme`.
    pub fn new(theme: &Theme) -> Self {
        let p = theme.palette;
        Self {
            picked: p.selection,
            hover: p.hover,
            text: p.text,
            chevron: p.dim,
            indent: 16.0,
            row: theme.control_height,
        }
    }
}

/// One row in sight of a [`TreeView`]: the node, how deep, and whether it can open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TreeRow<'t> {
    /// The node's key, the same every frame.
    pub key: u64,
    /// How deep it is; a root is 0.
    pub depth: u16,
    /// Its label.
    pub label: &'t str,
    /// It can open: the node has children.
    pub branch: bool,
}

impl<'t> TreeRow<'t> {
    /// A row for node `key` at `depth`, saying `label`.
    pub const fn new(key: u64, depth: u16, label: &'t str, branch: bool) -> Self {
        Self {
            key,
            depth,
            label,
            branch,
        }
    }
}

/// What a [`TreeView`] row draws, from [`TreeRows::next_row`]. The row's
/// [`Look::rect`] is the whole row; [`Look::chevron`] and [`Look::body`] split it.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct TreeRowParts<'t> {
    /// The node in this row.
    pub row: TreeRow<'t>,
    /// It is the tree's pick.
    pub picked: bool,
    /// The keys are at this row, and the tree has the keyboard.
    pub cursor: bool,
    /// The pointer is over the row.
    pub hovered: bool,
    /// It is open, when it can open.
    pub expanded: bool,
    /// The style it draws with.
    pub style: TreeStyle,
}

/// The rows of a tree with `expanded` open, from closures: `row` gives a node's key and label,
/// `children` its children. Or push [`TreeRow::new`]s yourself, as [`TreeView`] shows.
///
/// ```
/// use std::collections::HashSet;
/// use aurea::ui::tree_rows;
/// struct Node {
///     id: u64,
///     name: &'static str,
///     kids: Vec<Node>,
/// }
/// let roots = vec![
///     Node { id: 1, name: "src", kids: vec![Node { id: 2, name: "main.rs", kids: vec![] }] },
///     Node { id: 3, name: "docs", kids: vec![] },
/// ];
/// let open = HashSet::from([1]);
/// let rows = tree_rows(&roots, &open, |n| (n.id, n.name), |n| n.kids.as_slice());
/// assert_eq!(rows.len(), 3);
/// assert_eq!(rows[1].label, "main.rs");
/// assert_eq!(rows[1].depth, 1);
/// assert!(rows[0].branch && !rows[1].branch);
/// ```
pub fn tree_rows<'t, N>(
    roots: &'t [N],
    expanded: &HashSet<u64>,
    row: impl Fn(&'t N) -> (u64, &'t str),
    children: impl Fn(&'t N) -> &'t [N],
) -> Vec<TreeRow<'t>> {
    let mut out = Vec::new();
    let mut stack: Vec<(&'t N, u16)> = roots.iter().rev().map(|n| (n, 0)).collect();
    while let Some((node, depth)) = stack.pop() {
        let (key, label) = row(node);
        let kids = children(node);
        out.push(TreeRow::new(key, depth, label, !kids.is_empty()));
        if expanded.contains(&key) {
            stack.extend(kids.iter().rev().map(|n| (n, depth + 1)));
        }
    }
    out
}

/// Closes every branch, for a "collapse all" button or key. A cursor or pick at `at` inside one goes
/// to the root it is under. `rows` are those shown so far.
///
/// ```
/// use std::collections::HashSet;
/// use aurea::ui::{TreeRow, collapse_all};
/// let rows = [
///     TreeRow::new(1, 0, "src", true),
///     TreeRow::new(2, 1, "main.rs", false),
///     TreeRow::new(3, 0, "docs", false),
/// ];
/// let mut open = HashSet::from([1]);
/// let mut at = Some(2);
/// collapse_all(&rows, &mut open, &mut at);
/// assert!(open.is_empty());
/// assert_eq!(at, Some(1));
/// ```
pub fn collapse_all(rows: &[TreeRow<'_>], expanded: &mut HashSet<u64>, at: &mut Option<u64>) {
    expanded.clear();
    if let Some(i) = rows.iter().position(|row| Some(row.key) == *at)
        && let Some(root) = rows[..=i].iter().rfind(|row| row.depth == 0)
    {
        *at = Some(root.key);
    }
}

/// A list of [`TreeRow`]s: a click on a chevron, a double click, or the left and right arrows open
/// and close them. [`Response::activated`] is a leaf being opened.
///
/// The rows are the open part of the tree, in order:
///
/// ```rust,no_run
/// # use std::collections::HashSet;
/// # use aurea::ui::{TreeRow, TreeView, Ui};
/// struct Node { id: u64, name: &'static str, kids: Vec<Node> }
///
/// fn push<'t>(rows: &mut Vec<TreeRow<'t>>, nodes: &'t [Node], depth: u16, open: &HashSet<u64>) {
///     for node in nodes {
///         rows.push(TreeRow::new(node.id, depth, node.name, !node.kids.is_empty()));
///         if open.contains(&node.id) {
///             push(rows, &node.kids, depth + 1, open);
///         }
///     }
/// }
///
/// # fn f(ui: &mut Ui<'_>, roots: &[Node], offset: &mut f32, open: &mut HashSet<u64>, pick: &mut Option<u64>) -> aurea::AureaResult<()> {
/// let mut rows = Vec::new();
/// push(&mut rows, roots, 0, open);
/// let at = aurea::Rect::new(0.0, 0.0, 240.0, 400.0);
/// TreeView::new(offset, &rows, open).selected(pick).show(ui, 1, at)?;
/// # Ok(())
/// # }
/// ```
///
/// [`Self::begin`] hands out the rows, to draw them yourself.
#[derive(Debug)]
#[must_use = "a widget does nothing until it is shown"]
pub struct TreeView<'v, 't> {
    offset: &'v mut f32,
    rows: &'v [TreeRow<'t>],
    expanded: &'v mut HashSet<u64>,
    selected: Option<&'v mut Option<u64>>,
    cursor: Option<&'v mut Option<u64>>,
    style: Option<TreeStyle>,
}

impl<'v, 't> TreeView<'v, 't> {
    /// Creates a tree scrolled to `offset` showing `rows`, with `expanded` open.
    pub fn new(
        offset: &'v mut f32,
        rows: &'v [TreeRow<'t>],
        expanded: &'v mut HashSet<u64>,
    ) -> Self {
        Self {
            offset,
            rows,
            expanded,
            selected: None,
            cursor: None,
            style: None,
        }
    }

    /// Sets the variable that holds the pick, by key.
    pub fn selected(mut self, selected: &'v mut Option<u64>) -> Self {
        self.selected = Some(selected);
        self
    }

    /// Keeps the node the keys are at in `cursor`, apart from the pick: the arrows move the cursor
    /// and the pick stays, also while its row is folded away. Enter picks a leaf and opens or
    /// closes a branch, Space picks either, and a click on a chevron leaves the pick.
    pub fn cursor(mut self, cursor: &'v mut Option<u64>) -> Self {
        self.cursor = Some(cursor);
        self
    }

    /// Sets the style.
    pub fn style(mut self, style: TreeStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// Begins the tree; [`TreeRows::next_row`] hands out the rows in sight to draw, and
    /// [`TreeRows::end`] opens, closes and picks.
    pub fn begin<'u, 'a, Id: WidgetId>(
        self,
        ui: &'u mut Ui<'a, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<TreeRows<'u, 'a, 'v, 't, Id>> {
        let Self {
            offset,
            rows,
            expanded,
            selected,
            cursor,
            style,
        } = self;
        let style = style.unwrap_or_else(|| TreeStyle::new(ui.theme));
        let row_of = |key: Option<u64>| rows.iter().position(|r| Some(r.key) == key);
        let picked = selected.as_deref().and_then(|key| row_of(*key));
        let at = cursor.as_deref().map(|key| row_of(*key));
        // The press's place decides chevron or row. Read it before the list takes it.
        let press = ui.press(id, 0).map(|p| p.at).or(ui.state.click_at);
        let list = ListView::new(offset, rows.len(), style.row)
            .own_pick(picked, at)
            .begin(ui, id, rect)?;
        Ok(TreeRows {
            list,
            rows,
            expanded,
            selected,
            cursor,
            style,
            press,
            chevron_hit: false,
            done: false,
        })
    }

    /// [`Self::begin`] with plain labels.
    pub fn show<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<Response> {
        let text = self.style.map_or(ui.theme.palette.text, |style| style.text);
        self.show_with(ui, id, rect, |ui, row, at| {
            Label::new(row.label, text).paint(ui, at)
        })
    }

    /// [`Self::begin`] with `content` drawing each row's icon and text in the rect past its chevron.
    pub fn show_with<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
        mut content: impl FnMut(&mut Ui<'_, Id>, &TreeRow<'t>, Rect) -> AureaResult<()>,
    ) -> AureaResult<Response> {
        self.show_painted(ui, id, rect, |ui, look| {
            look.paint_default(ui)?;
            content(ui, &look.parts.row, look.body())
        })
    }

    /// [`Self::begin`] with `paint` drawing each whole row.
    pub fn show_painted<Id: WidgetId>(
        self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
        mut paint: impl FnMut(&mut Ui<'_, Id>, &Look<TreeRowParts<'t>>) -> AureaResult<()>,
    ) -> AureaResult<Response> {
        let mut tree = self.begin(ui, id, rect)?;
        while let Some((ui, look)) = tree.next_row() {
            paint(ui, &look)?;
        }
        tree.end()
    }
}

/// A begun [`TreeView`]. Dropping it does what [`Self::end`] does.
///
/// ```rust,no_run
/// # use std::collections::HashSet;
/// # use aurea::ui::{Label, TreeRow, TreeView, Ui};
/// # fn f(ui: &mut Ui<'_>, rows: &[TreeRow<'_>], offset: &mut f32, open: &mut HashSet<u64>) -> aurea::AureaResult<()> {
/// let at = aurea::Rect::new(0.0, 0.0, 240.0, 400.0);
/// let mut tree = TreeView::new(offset, rows, open).begin(ui, 1, at)?;
/// while let Some((ui, look)) = tree.next_row() {
///     look.paint_default(ui)?;
///     Label::new(look.parts.row.label, ui.theme.palette.text).paint(ui, look.body())?;
/// }
/// tree.end()?;
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping it ends the tree before a row is drawn"]
pub struct TreeRows<'u, 'a, 'v, 't, Id: WidgetId = u32> {
    list: ListRows<'u, 'a, 'v, Id>,
    rows: &'v [TreeRow<'t>],
    expanded: &'v mut HashSet<u64>,
    selected: Option<&'v mut Option<u64>>,
    cursor: Option<&'v mut Option<u64>>,
    style: TreeStyle,
    press: Option<Point>,
    chevron_hit: bool,
    done: bool,
}

impl<'a, 't, Id: WidgetId> TreeRows<'_, 'a, '_, 't, Id> {
    /// The next row in sight, or `None` after the last. [`Look::paint_default`] draws its fill and
    /// chevron; [`Look::body`] is where its content goes.
    pub fn next_row(&mut self) -> Option<(&mut Ui<'a, Id>, Look<TreeRowParts<'t>>)> {
        let (ui, state) = self.list.next_row()?;
        let row = self.rows[state.index];
        if row.branch {
            let (chevron, _) = parts(state.rect, row.depth, self.style);
            self.chevron_hit |= self.press.is_some_and(|at| chevron.contains(at));
        }
        let look = Look {
            rect: state.rect,
            state: Eased {
                hover: f32::from(u8::from(state.hovered)),
                enabled: 1.0,
                ..Eased::default()
            },
            held_at: None,
            response: Response {
                rect: state.rect,
                ..Response::default()
            },
            parts: TreeRowParts {
                row,
                picked: state.picked,
                cursor: state.cursor,
                hovered: state.hovered,
                expanded: self.expanded.contains(&row.key),
                style: self.style,
            },
        };
        Some((ui, look))
    }

    /// Ends the tree. A click is taken for the rows handed out so far.
    pub fn end(mut self) -> AureaResult<Response> {
        self.finish()
    }

    fn finish(&mut self) -> AureaResult<Response> {
        self.done = true;
        if self.chevron_hit {
            self.list.only_move_cursor();
        }
        let mut response = self.list.finish()?;
        let before = self.list.cursor_index();
        let mut at = before;
        let rows = self.rows;
        let mut toggled = false;
        if let Some(i) = response.row_clicked
            && let Some(row) = rows.get(i)
            && row.branch
            && (self.chevron_hit || response.activated)
        {
            toggled |= flip(self.expanded, row.key);
        }
        if response.focused {
            toggled |= tree_keys(self.list.ui(), rows, self.expanded, &mut at);
        }
        if at != before
            && let Some(at) = at
        {
            self.list.reveal(at);
            self.list.ui().mark_changed();
        }
        let node = |i: Option<usize>| i.and_then(|i| rows.get(i));
        response.activated &= node(at).is_some_and(|row| !row.branch);
        // the cursor picks what it comes to, or is apart and picks what Enter opens
        let is_apart = self.cursor.is_some();
        let picked = if !is_apart || response.activated {
            response.changed |= at != self.list.picked_index();
            at
        } else {
            self.list.picked_index()
        };
        response.changed |= toggled;
        if response.changed {
            self.list.ui().mark_changed();
        }
        if let Some(cursor) = self.cursor.as_deref_mut() {
            *cursor = node(at).map(|row| row.key);
        }
        // a pick apart from the cursor stays while a closed branch hides it
        if let Some(selected) = self.selected.as_deref_mut()
            && (picked.is_some() || !is_apart)
        {
            *selected = node(picked).map(|row| row.key);
        }
        Ok(response)
    }
}

impl<Id: WidgetId> fmt::Debug for TreeRows<'_, '_, '_, '_, Id> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TreeRows").finish_non_exhaustive()
    }
}

impl<Id: WidgetId> Drop for TreeRows<'_, '_, '_, '_, Id> {
    fn drop(&mut self) {
        // the list closes itself in a panic
        if !self.done
            && !thread::panicking()
            && let Err(e) = self.finish()
        {
            log::warn!("tree: {e}");
        }
    }
}

impl Look<TreeRowParts<'_>> {
    /// The row's own look: its fill, a ring at the cursor when it is not the pick, its chevron.
    pub fn paint_default<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        self.paint_fill(ui)?;
        if self.parts.cursor && !self.parts.picked {
            let ring = FocusRing::new(ui.theme, 0.0, 1.0);
            ring.paint(ui, self.rect.inset(ring.gap + ring.width))?;
        }
        self.paint_chevron(ui)
    }

    /// The fill under the pick, or else under the pointer.
    pub fn paint_fill<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        let style = self.parts.style;
        if self.parts.picked {
            ui.fill(self.rect, style.picked)
        } else if self.parts.hovered {
            ui.fill(self.rect, style.hover)
        } else {
            Ok(())
        }
    }

    /// The chevron, right when the row can open: down when open, else right.
    pub fn paint_chevron<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>) -> AureaResult<()> {
        if !self.parts.row.branch {
            return Ok(());
        }
        let style = self.parts.style;
        let shape = if self.parts.expanded {
            MarkShape::ChevronDown
        } else {
            MarkShape::ChevronRight
        };
        Mark::new(shape, style.chevron).paint(ui, self.chevron().inset(style.row * 0.2))
    }

    /// The rect the chevron sits in, at the row's start past the depth's indent.
    pub fn chevron(&self) -> Rect {
        parts(self.rect, self.parts.row.depth, self.parts.style).0
    }

    /// The rect past the chevron, for the row's icon and text.
    pub fn body(&self) -> Rect {
        parts(self.rect, self.parts.row.depth, self.parts.style).1
    }
}

fn parts(row: Rect, depth: u16, style: TreeStyle) -> (Rect, Rect) {
    let inset = f32::from(depth) * style.indent;
    let chevron = Rect::new(row.x + inset, row.y, style.row, row.height);
    let body = Rect::new(
        chevron.right(),
        row.y,
        (row.right() - chevron.right()).max(0.0),
        row.height,
    );
    (chevron, body)
}

fn flip(expanded: &mut HashSet<u64>, key: u64) -> bool {
    if !expanded.remove(&key) {
        expanded.insert(key);
    }
    true
}

/// Right opens, then steps in; left closes, then steps out. True when a row opened or closed.
fn tree_keys<Id: WidgetId>(
    ui: &Ui<'_, Id>,
    rows: &[TreeRow<'_>],
    expanded: &mut HashSet<u64>,
    at: &mut Option<usize>,
) -> bool {
    let mut toggled = false;
    for (key, _) in ui.keys() {
        let Some(i) = *at else { continue };
        let Some(row) = rows.get(i) else { continue };
        let open = expanded.contains(&row.key);
        match key {
            KeyCode::Right if row.branch && !open => toggled |= flip(expanded, row.key),
            KeyCode::Right if row.branch => {
                if rows.get(i + 1).is_some_and(|next| next.depth > row.depth) {
                    *at = Some(i + 1);
                }
            }
            KeyCode::Left if row.branch && open => toggled |= flip(expanded, row.key),
            KeyCode::Left => {
                if let Some(parent) = rows[..i].iter().rposition(|r| r.depth < row.depth) {
                    *at = Some(parent);
                }
            }
            KeyCode::Enter if row.branch => toggled |= flip(expanded, row.key),
            _ => {}
        }
    }
    toggled
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::rig::{Rig, left_button_clicks};

    struct Node {
        key: u64,
        name: &'static str,
        kids: Vec<Node>,
    }

    fn node(key: u64, name: &'static str, kids: Vec<Node>) -> Node {
        Node { key, name, kids }
    }

    fn forest() -> Vec<Node> {
        vec![
            node(
                1,
                "src",
                vec![
                    node(2, "ui", vec![node(3, "tree.rs", vec![])]),
                    node(4, "lib.rs", vec![]),
                ],
            ),
            node(5, "README", vec![]),
        ]
    }

    fn rows<'t>(forest: &'t [Node], expanded: &HashSet<u64>) -> Vec<TreeRow<'t>> {
        tree_rows(forest, expanded, |n| (n.key, n.name), |n| &n.kids)
    }

    const AREA: Rect = Rect::new(0.0, 0.0, 300.0, 400.0);

    struct Tree {
        rig: Rig,
        forest: Vec<Node>,
        expanded: HashSet<u64>,
        offset: f32,
        selected: Option<u64>,
        /// Where the keys are, in a tree that keeps it apart.
        cursor: Option<Option<u64>>,
    }

    impl Tree {
        fn new() -> Self {
            Self {
                rig: Rig::new((300, 400)).still(),
                forest: forest(),
                expanded: HashSet::new(),
                offset: 0.0,
                selected: None,
                cursor: None,
            }
        }

        fn frame(&mut self) -> Response {
            let rows = rows(&self.forest, &self.expanded);
            let (offset, expanded, selected) =
                (&mut self.offset, &mut self.expanded, &mut self.selected);
            let cursor = self.cursor.as_mut();
            self.rig.frame(|ui| {
                let mut tree = TreeView::new(offset, &rows, expanded).selected(selected);
                if let Some(cursor) = cursor {
                    tree = tree.cursor(cursor);
                }
                tree.show(ui, 1, AREA).expect("draw")
            })
        }

        fn key(&mut self, key: KeyCode) -> Response {
            self.rig.key(key);
            self.frame()
        }

        fn row(&self) -> f32 {
            TreeStyle::new(&self.rig.theme).row
        }

        fn shown(&self) -> usize {
            rows(&self.forest, &self.expanded).len()
        }
    }

    #[test]
    fn rows_follow_what_is_open_in_order() {
        let forest = forest();
        let mut open = HashSet::new();
        let labels = |open: &HashSet<u64>| -> Vec<(u16, String)> {
            rows(&forest, open)
                .iter()
                .map(|r| (r.depth, r.label.to_owned()))
                .collect()
        };
        assert_eq!(labels(&open).len(), 2);
        open.insert(1);
        open.insert(2);
        assert_eq!(
            labels(&open),
            [
                (0, "src".to_owned()),
                (1, "ui".to_owned()),
                (2, "tree.rs".to_owned()),
                (1, "lib.rs".to_owned()),
                (0, "README".to_owned()),
            ]
        );
        open.remove(&1);
        assert_eq!(labels(&open).len(), 2, "a closed parent hides what is open");
    }

    #[test]
    fn a_chevron_click_opens_and_a_label_click_only_picks() {
        let mut tree = Tree::new();
        tree.frame();
        let y = tree.row() / 2.0;
        tree.rig.click(100, y);
        tree.frame();
        assert_eq!(tree.selected, Some(1));
        assert!(tree.expanded.is_empty(), "the label does not open it");
        tree.rig.click(y, y);
        assert!(tree.frame().changed);
        assert!(tree.expanded.contains(&1));
        assert_eq!(tree.shown(), 4);
    }

    #[test]
    fn a_double_click_opens_a_branch_and_activates_a_leaf() {
        let mut tree = Tree::new();
        let double = |tree: &mut Tree, y: f32| {
            tree.rig.send(left_button_clicks(100.0, y, true, 2));
            tree.rig.send(left_button_clicks(100.0, y, false, 2));
            tree.frame()
        };
        tree.frame();
        let row = tree.row();
        let response = double(&mut tree, row / 2.0);
        assert!(tree.expanded.contains(&1));
        assert!(!response.activated, "a branch opens instead");
        tree.frame();
        // src, ui, lib.rs, README: lib.rs is a leaf.
        let response = double(&mut tree, row * 2.5);
        assert_eq!(tree.selected, Some(4));
        assert!(response.activated);
    }

    #[test]
    fn arrow_keys_open_step_in_close_and_step_out() {
        let mut tree = Tree::new();
        tree.selected = Some(1);
        tree.frame();
        let y = tree.row() / 2.0;
        tree.rig.click(100, y);
        tree.frame();
        tree.rig.key(KeyCode::Right);
        tree.frame();
        assert!(tree.expanded.contains(&1));
        assert_eq!(tree.selected, Some(1), "opening does not move the pick");
        tree.rig.key(KeyCode::Right);
        tree.frame();
        assert_eq!(tree.selected, Some(2));
        tree.rig.key(KeyCode::Left);
        tree.frame();
        assert_eq!(tree.selected, Some(1), "left on a closed branch steps out");
        tree.rig.key(KeyCode::Left);
        tree.frame();
        assert!(!tree.expanded.contains(&1));
    }

    /// With a cursor of its own, `src` open and `lib.rs` picked.
    fn tree_with_cursor(cursor: Option<u64>) -> Tree {
        let mut tree = Tree::new();
        tree.cursor = Some(cursor);
        tree.expanded.insert(1);
        tree.selected = Some(4);
        tree.frame();
        tree
    }

    #[test]
    fn a_cursor_walks_and_folds_apart_from_the_pick() {
        let mut tree = tree_with_cursor(None);
        // below the last row: the keyboard comes, at the pick
        let y = tree.row() * 6.5;
        tree.rig.click(100, y);
        tree.frame();
        assert_eq!((tree.selected, tree.cursor), (Some(4), Some(Some(4))));
        tree.key(KeyCode::Left);
        assert_eq!((tree.selected, tree.cursor), (Some(4), Some(Some(1))));
        tree.key(KeyCode::Enter);
        assert!(tree.expanded.is_empty(), "Enter closes the branch");
        tree.frame();
        assert_eq!(tree.selected, Some(4), "still the pick, folded away");
        let response = tree.key(KeyCode::Down);
        assert!(!response.changed);
        let response = tree.key(KeyCode::Enter);
        assert!(response.changed && response.activated);
        assert_eq!(tree.selected, Some(5));
    }

    #[test]
    fn a_chevron_leaves_the_pick_and_space_picks_a_branch() {
        let mut tree = tree_with_cursor(Some(4));
        let y = tree.row() / 2.0;
        tree.rig.click(y, y);
        tree.frame();
        assert!(tree.expanded.is_empty());
        assert_eq!((tree.selected, tree.cursor), (Some(4), Some(Some(1))));
        tree.key(KeyCode::Space);
        assert_eq!(tree.selected, Some(1));
        assert!(tree.expanded.is_empty(), "Space does not open it");
    }

    #[test]
    fn stepping_out_scrolls_to_the_parent() {
        let mut tree = Tree::new();
        let leaves = (10..60).map(|key| node(key, "leaf", vec![])).collect();
        tree.forest = vec![node(1, "src", leaves)];
        tree.expanded.insert(1);
        tree.selected = Some(1);
        tree.rig.state.focus(1, 1);
        tree.frame();
        tree.key(KeyCode::End);
        assert!(tree.offset > 0.0);
        tree.key(KeyCode::Left);
        assert_eq!((tree.selected, tree.offset), (Some(1), 0.0));
    }

    #[test]
    fn the_pick_stays_with_its_node_as_rows_move() {
        let mut tree = Tree::new();
        tree.selected = Some(5);
        tree.frame();
        tree.expanded.insert(1);
        tree.frame();
        assert_eq!(tree.selected, Some(5));
    }

    #[test]
    fn a_pick_whose_node_went_away_is_dropped() {
        let mut tree = Tree::new();
        tree.expanded.insert(1);
        tree.selected = Some(4);
        tree.frame();
        tree.expanded.remove(&1);
        tree.frame();
        assert_eq!(tree.selected, None);
    }
}
