//! Docked panels: groups of tabs split across a rect, bars between them that drag to resize, and
//! tabs that drag into another group or to one of its sides.

mod data;
mod drag;
mod float;
mod flyout;
mod plan;
mod strip;
mod style;
mod tabs;
mod tree;
mod view;

pub use data::DockTab;
pub use float::FloatingPanel;
pub use plan::DockPlan;
pub use style::{CloseButtons, DockStyle};
#[allow(deprecated)]
pub use tree::DockAxis;
pub use tree::{DockBar, DockGroup, DockLayout, DockMetrics, DockSide, DockTree};
pub use view::{DockPanel, DockPanels, DockView};

use crate::render::{Point, Rect};
use crate::ui::state::Channel;
use std::mem;

/// First widget id of the split bars. Each group's tab accent takes an id from here up too.
const BAR_PART: u16 = 0x4000;
/// First widget id of the tab close buttons.
const CLOSE_PART: u16 = 0x8000;
/// First widget id of the icons of a collapsed group, one per panel.
const ICON_PART: u16 = 0xC000;
/// The last panel index that gets an icon id of its own, below the popup parts.
const ICON_LAST: u16 = 0x1FFF;
/// Press offset from a bar's middle, along its axis.
const BAR_GRAB: Channel = Channel::Custom(0xD0C0);
/// Diameter of the unsaved-changes dot.
const DIRTY_DOT: f32 = 6.0;
/// Space between a tab's icon and its title.
const ICON_GAP: f32 = 4.0;

/// A [`DockTree`] and what its view keeps between frames.
#[derive(Clone, Debug)]
pub struct Dock<P> {
    tree: DockTree<P>,
    layout: DockLayout<P>,
    press: Option<(P, Point)>,
    drag: Option<P>,
    target: Option<(P, DockSide)>,
    /// Each tab's cell in the last frame, as [`DockLayout::panels`] counts them.
    cells: Vec<Rect>,
    /// The place in the strip under the pointer the dragged tab would take.
    slot: Option<usize>,
    tab_events: Vec<DockTabEvent<P>>,
    floating: Vec<FloatingPanel<P>>,
    moving: float::Moving<P>,
    next_slot: u16,
    /// The panel whose flyout is open over a collapsed group.
    flyout: Option<P>,
    /// Each panel's group's width when last drawn open, for its flyout.
    widths: Vec<(P, f32)>,
    /// The view's settings for this frame.
    feel: Feel,
}

/// How the view's drags behave.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Feel {
    /// How far a tab is dragged before it comes away from its strip.
    drag_from: f32,
    /// How much of a floating panel stays inside the dock.
    keep_in: f32,
}

impl Default for Feel {
    fn default() -> Self {
        Self {
            drag_from: 6.0,
            keep_in: 48.0,
        }
    }
}

/// A tab action for the app to handle after drawing the dock.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum DockTabEvent<P> {
    /// Context menu requested for a tab.
    ContextMenu {
        /// The tab's panel.
        panel: P,
        /// Where the menu should open.
        at: Point,
    },
    /// The panel stays in the tree until the app chooses to remove it.
    CloseRequested(P),
}

impl<P: Copy + PartialEq> Dock<P> {
    /// Creates a dock showing `tree`.
    pub fn new(tree: DockTree<P>) -> Self {
        Self {
            tree,
            layout: DockLayout::default(),
            press: None,
            drag: None,
            target: None,
            cells: Vec::new(),
            slot: None,
            tab_events: Vec::new(),
            floating: Vec::new(),
            moving: None,
            next_slot: 0,
            flyout: None,
            widths: Vec::new(),
            feel: Feel::default(),
        }
    }

    /// The panels and how they are split.
    pub fn tree(&self) -> &DockTree<P> {
        &self.tree
    }

    /// The tree, to add, remove or move panels. To fold a group use [`Dock::collapse`], which also
    /// closes the group's flyout.
    pub fn tree_mut(&mut self) -> &mut DockTree<P> {
        &mut self.tree
    }

    /// Folds the group holding `panel` to a column of its tab icons, or opens it again. `false`
    /// when that panel is not docked or the group already was so. An open flyout closes.
    ///
    /// ```
    /// use aurea::ui::{Dock, DockSide, DockTree};
    ///
    /// let mut tree = DockTree::new(1u8);
    /// tree.insert(2, 1, DockSide::Left);
    /// let mut dock = Dock::new(tree);
    /// assert!(dock.collapse(2, true));
    /// assert!(dock.is_collapsed(2));
    /// assert!(dock.collapse(2, false));
    /// ```
    pub fn collapse(&mut self, panel: P, collapsed: bool) -> bool {
        let changed = self.tree.collapse(panel, collapsed);
        if changed {
            self.flyout = None;
        }
        changed
    }

    /// Whether the group holding `panel` is folded to icons.
    pub fn is_collapsed(&self, panel: P) -> bool {
        self.tree.is_collapsed(panel)
    }

    /// The panel whose flyout is open over a collapsed group.
    pub fn flyout(&self) -> Option<P> {
        self.flyout.filter(|&panel| self.tree.is_collapsed(panel))
    }

    /// Where everything went in the last frame.
    pub fn layout(&self) -> &DockLayout<P> {
        &self.layout
    }

    /// The tab being dragged.
    pub fn dragging(&self) -> Option<P> {
        self.drag
    }

    /// Takes this frame's tab actions.
    ///
    /// ```
    /// use aurea::ui::{Dock, DockTabEvent, DockTree};
    /// let mut dock = Dock::new(DockTree::new(1u8));
    /// for event in dock.take_tab_events() {
    ///     match event {
    ///         DockTabEvent::ContextMenu { panel, at } => {
    ///             // Open the panel menu at `at`.
    ///         }
    ///         DockTabEvent::CloseRequested(panel) => {
    ///             // Save or confirm first if needed; removal is explicit.
    ///             dock.remove(panel);
    ///         }
    ///         _ => {}
    ///     }
    /// }
    /// ```
    #[must_use = "the events are handed out once"]
    pub fn take_tab_events(&mut self) -> Vec<DockTabEvent<P>> {
        mem::take(&mut self.tab_events)
    }
}

#[cfg(test)]
mod tests {
    use super::view::clear_of_swipes;
    use super::*;
    use crate::render::{Color, Rect};
    use crate::ui::frame::Ui;
    use crate::ui::rig::Rig;
    use crate::window::{KeyCode, Modifiers, MouseButton, PointerKind, WindowEvent};

    const AREA: Rect = Rect::new(0.0, 0.0, 404.0, 300.0);

    struct Screen {
        rig: Rig,
        dock: Dock<u8>,
        drawn: Vec<(u8, Rect)>,
        tab_events: Vec<DockTabEvent<u8>>,
        close_on: CloseButtons,
        dirty: Vec<u8>,
        tear: bool,
        feel: Feel,
    }

    /// Tabs are this wide, so a tab's close slot sits at a known x.
    const TAB_WIDTH: f32 = 40.0;
    /// Centre of tab 2's close slot (group 1 starts at 204).
    const TWO_CLOSE: (f32, f32) = (204.0 + TAB_WIDTH - 10.5, 14.0);

    impl Screen {
        fn new() -> Self {
            let mut tree = DockTree::new(1);
            tree.insert(2, 1, DockSide::Right);
            tree.insert(3, 2, DockSide::Center);
            let mut screen = Self {
                rig: Rig::new(404, 300).still(),
                dock: Dock::new(tree),
                drawn: Vec::new(),
                tab_events: Vec::new(),
                close_on: CloseButtons::Always,
                dirty: Vec::new(),
                tear: false,
                feel: Feel::default(),
            };
            screen.frame();
            screen
        }

        fn frame(&mut self) {
            self.drawn.clear();
            let mut style = DockStyle::new(&self.rig.theme);
            style.max_tab = TAB_WIDTH;
            style.close_on = self.close_on;
            let drawn = &mut self.drawn;
            let dirty = &self.dirty;
            let tear = self.tear;
            let feel = self.feel;
            let dock = &mut self.dock;
            self.rig.frame(|ui| {
                let title = |p: u8| ["", "One", "Two", "Three"][usize::from(p)];
                DockView::new(dock, title, |_: &mut Ui<'_, u8>, panel, rect| {
                    drawn.push((panel, rect));
                    Ok(())
                })
                .tear_off(tear)
                .drag_threshold(feel.drag_from)
                .keep_in(feel.keep_in)
                .style(style)
                .close_buttons(true)
                .dirty(move |p| dirty.contains(&p))
                .show(ui, 0, AREA)
                .expect("draw");
            });
            self.tab_events = self.dock.take_tab_events();
        }

        /// Red channel of the pixel at `(x, y)` in the last frame.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        fn red(&self, x: f32, y: f32) -> u8 {
            self.rig.pixel(x as u32, y as u32)[0]
        }

        fn button(&mut self, x: f32, y: f32, pressed: bool) {
            self.rig.button(x, y, pressed);
            self.frame();
        }

        fn move_to(&mut self, x: f32, y: f32) {
            self.rig.at(x, y);
            self.frame();
        }

        fn shown(&self) -> Vec<u8> {
            self.drawn.iter().map(|(p, _)| *p).collect()
        }
    }

    #[test]
    fn panel_by_panel_draws_and_answers_as_the_closures_do() {
        fn title(panel: u8) -> &'static str {
            ["", "One", "Two", "Three"][usize::from(panel)]
        }
        fn frame(rig: &mut Rig, dock: &mut Dock<u8>, plain: bool) -> (String, Vec<u32>) {
            let ink = Color::rgb(0, 200, 0);
            let said = rig.frame(|ui| {
                if plain {
                    let tabs = [
                        DockTab::new(1, title(1)),
                        DockTab::new(2, title(2)).dirty(true),
                        DockTab::new(3, title(3)),
                    ];
                    let view = DockView::tabs(dock, &tabs).close_buttons(true);
                    let mut view = view.begin(ui, 0, AREA).expect("begin");
                    while let Some((ui, panel)) = view.next_panel() {
                        ui.fill(panel.rect.inset(8.0), ink).expect("fill");
                    }
                    view.end().expect("end")
                } else {
                    DockView::new(dock, title, |ui: &mut Ui<'_, u8>, _, rect: Rect| {
                        ui.fill(rect.inset(8.0), ink)
                    })
                    .close_buttons(true)
                    .dirty(|panel| panel == 2)
                    .show(ui, 0, AREA)
                    .expect("show")
                }
            });
            let answers = format!("{said:?} {:?}", dock.take_tab_events());
            (answers, rig.pixels().expect("pixels").0.to_vec())
        }
        let new = || {
            let mut tree = DockTree::new(1);
            tree.insert(2, 1, DockSide::Right);
            tree.insert(3, 2, DockSide::Center);
            (Rig::new(404, 300).still(), Dock::new(tree))
        };
        let (mut plain, mut closure) = (new(), new());
        // switch tabs, then drag one to the other group's bottom edge
        let steps: [Option<(f32, f32, bool)>; 6] = [
            None,
            Some((220.0, 14.0, true)),
            Some((220.0, 14.0, false)),
            Some((220.0, 14.0, true)),
            Some((100.0, 280.0, true)),
            Some((100.0, 280.0, false)),
        ];
        for step in steps {
            if let Some((x, y, down)) = step {
                for rig in [&mut plain.0, &mut closure.0] {
                    rig.at(x, y);
                    rig.button(x, y, down);
                }
            }
            let ours = frame(&mut plain.0, &mut plain.1, true);
            let theirs = frame(&mut closure.0, &mut closure.1, false);
            assert_eq!(ours.0, theirs.0);
            assert!(ours.1 == theirs.1, "pictures differ at {step:?}");
        }
    }

    #[test]
    fn a_floating_panel_moves_and_goes_back_by_its_tab_strip() {
        let mut screen = Screen::new();
        assert!(screen.dock.float(3, Rect::new(60.0, 60.0, 200.0, 150.0)));
        assert!(!screen.dock.tree.contains(3));
        assert!(
            !screen.dock.float(3, Rect::new(0.0, 0.0, 10.0, 10.0)),
            "already out"
        );
        screen.frame();
        assert!(
            screen.drawn.iter().any(|(panel, _)| *panel == 3),
            "its content draws"
        );

        // by its title bar, over the dock's content.
        screen.rig.at(100.0, 70.0);
        screen.frame();
        screen.rig.button(100.0, 70.0, true);
        screen.frame();
        screen.rig.drag_to(150.0, 110.0);
        screen.frame();
        screen.rig.button(150.0, 110.0, false);
        screen.frame();
        let moved = screen.dock.floating()[0].rect;
        assert_eq!((moved.x, moved.y), (110.0, 100.0));
        assert!(!screen.dock.tree.contains(3), "not over a tab strip");

        // onto group 1's strip.
        let grab = (moved.x + 10.0, moved.y + 5.0);
        screen.rig.at(grab.0, grab.1);
        screen.frame();
        screen.rig.button(grab.0, grab.1, true);
        screen.frame();
        screen.rig.drag_to(250.0, 10.0);
        screen.frame();
        screen.rig.button(250.0, 10.0, false);
        screen.frame();
        assert!(screen.dock.floating().is_empty());
        assert_eq!(screen.dock.tree.group_of(&3), Some(&[2_u8, 3][..]));
        assert!(screen.dock.tree.is_active(3));
    }

    #[test]
    fn a_touch_lifted_over_a_tab_strip_docks_there() {
        let mut screen = Screen::new();
        assert!(screen.dock.float(3, Rect::new(60.0, 60.0, 200.0, 150.0)));
        screen.frame();
        screen.rig.at(100.0, 70.0);
        screen.frame();
        screen.rig.button(100.0, 70.0, true);
        screen.frame();
        screen.rig.drag_to(250.0, 10.0);
        screen.frame();
        // a finger leaves the surface as it lifts, before the next frame
        screen.rig.button(250.0, 10.0, false);
        screen.rig.send(WindowEvent::MouseExited);
        screen.frame();
        assert!(screen.dock.floating().is_empty());
        assert_eq!(screen.dock.tree.group_of(&3), Some(&[2_u8, 3][..]));
    }

    #[test]
    fn a_tab_dropped_off_every_group_floats_only_when_asked() {
        for tear in [false, true] {
            let mut screen = Screen::new();
            screen.tear = tear;
            // tab 3 of the second group, off the bottom of the dock.
            let tab = (204.0 + TAB_WIDTH + 10.0, 10.0);
            screen.rig.at(tab.0, tab.1);
            screen.frame();
            screen.rig.button(tab.0, tab.1, true);
            screen.frame();
            screen.rig.drag_to(300.0, 600.0);
            screen.frame();
            screen.rig.button(300.0, 600.0, false);
            screen.frame();
            assert_eq!(screen.dock.tree.contains(3), !tear);
            assert_eq!(screen.dock.floating().len(), usize::from(tear));
        }
    }

    #[test]
    fn a_title_bar_stays_within_reach() {
        let mut screen = Screen::new();
        screen.dock.float(3, Rect::new(60.0, 60.0, 200.0, 150.0));
        screen.frame();
        screen.rig.at(100.0, 70.0);
        screen.frame();
        screen.rig.button(100.0, 70.0, true);
        screen.frame();
        screen.rig.drag_to(2000.0, 2000.0);
        screen.frame();
        let rect = screen.dock.floating()[0].rect;
        assert!(rect.x < AREA.right() && rect.y < AREA.bottom(), "{rect:?}");
        screen.rig.button(2000.0, 2000.0, false);
        screen.frame();
    }

    #[test]
    fn remove_takes_a_panel_from_either_place() {
        let mut tree = DockTree::new(1_u8);
        tree.insert(2, 1, DockSide::Right);
        let mut dock = Dock::new(tree);
        dock.float(2, Rect::new(0.0, 0.0, 50.0, 50.0));
        assert!(dock.remove(2));
        assert!(dock.floating().is_empty());
        assert!(dock.remove(1));
        assert!(!dock.remove(1));
    }

    #[test]
    fn tab_motion_requests_frames_and_reduced_motion_settles_it() {
        let mut rig = Screen::new();
        rig.rig.state.set_reduced_motion(false);
        rig.dock.tree.activate(2);
        rig.frame();
        assert!(rig.rig.state.tweens.busy());
        assert_eq!(rig.shown(), [1, 2], "only active content is called");
        rig.rig.state.set_reduced_motion(true);
        rig.frame();
        assert!(!rig.rig.state.tweens.busy());
        assert_eq!(rig.shown(), [1, 2]);
    }

    #[test]
    fn clicking_a_tab_shows_it() {
        let mut rig = Screen::new();
        rig.move_to(210.0, 14.0);
        rig.button(210.0, 14.0, true);
        rig.button(210.0, 14.0, false);
        rig.frame();
        assert_eq!(rig.shown(), [1, 2]);
    }

    #[test]
    fn tab_context_actions_identify_inactive_panels_without_activating_them() {
        let mut rig = Screen::new();
        rig.rig.send(WindowEvent::MouseButton {
            button: MouseButton::Right,
            pressed: true,
            modifiers: Modifiers::default(),
            x: 210.0,
            y: 14.0,
            click_count: 1,
            time: Default::default(),
            pointer: PointerKind::Mouse,
        });
        rig.frame();
        assert_eq!(
            rig.tab_events,
            [DockTabEvent::ContextMenu {
                panel: 2,
                at: Point::new(210.0, 14.0)
            }]
        );
        assert_eq!(rig.shown(), [1, 3]);
        assert!(rig.dock.take_tab_events().is_empty(), "delivered once");
        rig.frame();
        assert!(rig.tab_events.is_empty());
    }

    #[test]
    fn keyboard_close_requests_leave_the_panel_in_the_tree() {
        let mut rig = Screen::new();
        rig.rig.state.focus(0, CLOSE_PART);
        rig.frame();
        rig.rig.key(KeyCode::Enter);
        rig.frame();
        assert_eq!(rig.tab_events, [DockTabEvent::CloseRequested(1)]);
        assert_eq!(
            rig.shown(),
            [1, 3],
            "the app decides whether to remove a panel"
        );
        rig.frame();
        assert!(rig.tab_events.is_empty());
    }

    #[test]
    fn dragging_a_bar_resizes_the_split() {
        let mut rig = Screen::new();
        rig.move_to(202.0, 150.0);
        rig.button(202.0, 150.0, true);
        rig.move_to(102.0, 150.0);
        rig.button(102.0, 150.0, false);
        rig.frame();
        assert_eq!(rig.dock.layout().groups[0].rect.width, 100.0);
    }

    #[test]
    fn a_bar_grabbed_off_its_middle_keeps_that_place_under_the_pointer() {
        let mut rig = Screen::new();
        rig.move_to(204.0, 150.0);
        rig.button(204.0, 150.0, true);
        rig.move_to(154.0, 150.0);
        rig.move_to(104.0, 150.0);
        rig.frame();
        assert_eq!(rig.dock.layout().groups[0].rect.width, 100.0);
        rig.button(104.0, 150.0, false);
    }

    #[test]
    fn a_tab_waits_for_the_drag_threshold() {
        let mut rig = Screen::new();
        rig.feel.drag_from = 50.0;
        rig.move_to(6.0, 14.0);
        rig.button(6.0, 14.0, true);
        rig.move_to(40.0, 30.0);
        assert_eq!(rig.dock.dragging(), None, "not past 50 yet");
        rig.move_to(80.0, 30.0);
        assert_eq!(rig.dock.dragging(), Some(1));
        rig.button(80.0, 30.0, false);
    }

    #[test]
    fn escape_puts_a_dragged_tab_back() {
        let mut rig = Screen::new();
        rig.move_to(6.0, 14.0);
        rig.button(6.0, 14.0, true);
        rig.move_to(40.0, 30.0);
        assert_eq!(rig.dock.dragging(), Some(1));
        rig.move_to(300.0, 290.0);
        rig.rig.key(KeyCode::Escape);
        rig.frame();
        assert_eq!(rig.dock.dragging(), None);
        rig.move_to(310.0, 290.0);
        assert_eq!(
            rig.dock.dragging(),
            None,
            "the held press does not restart it"
        );
        rig.button(310.0, 290.0, false);
        assert!(
            rig.dock.layout().groups[0].rect.width < 404.0,
            "1 stayed beside 2 and 3"
        );
    }

    #[test]
    fn keep_in_sets_how_much_of_a_float_stays_in_the_dock() {
        let mut screen = Screen::new();
        screen.feel.keep_in = 10.0;
        screen.dock.float(3, Rect::new(60.0, 60.0, 200.0, 150.0));
        screen.frame();
        screen.move_to(100.0, 70.0);
        screen.button(100.0, 70.0, true);
        screen.move_to(2000.0, 2000.0);
        let rect = screen.dock.floating()[0].rect;
        assert_eq!(
            (rect.x, rect.y),
            (AREA.right() - 10.0, AREA.bottom() - 10.0)
        );
        screen.button(2000.0, 2000.0, false);
    }

    #[test]
    fn a_keep_wider_than_the_dock_does_not_panic() {
        let mut screen = Screen::new();
        screen.feel.keep_in = 400.0;
        screen.dock.float(3, Rect::new(60.0, 60.0, 200.0, 150.0));
        screen.frame();
        screen.move_to(100.0, 70.0);
        screen.button(100.0, 70.0, true);
        screen.move_to(2000.0, 70.0);
        assert_eq!(screen.dock.floating()[0].rect.x, 200.0);
        screen.button(2000.0, 70.0, false);
    }
    #[test]
    fn a_tab_dragged_to_a_side_docks_there() {
        let mut rig = Screen::new();
        rig.move_to(6.0, 14.0);
        rig.button(6.0, 14.0, true);
        rig.move_to(40.0, 30.0);
        assert_eq!(rig.dock.dragging(), Some(1));
        rig.move_to(300.0, 290.0);
        rig.button(300.0, 290.0, false);
        rig.frame();
        assert_eq!(rig.dock.dragging(), None);
        let groups = &rig.dock.layout().groups;
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].rect.width, 404.0, "1 left its place");
        assert!(
            groups[1].rect.y > groups[0].rect.y,
            "and went under 2 and 3"
        );
        assert_eq!(rig.shown(), [3, 1]);
    }

    #[test]
    fn a_tab_dropped_in_a_strip_goes_where_it_was_let_go() {
        let mut rig = Screen::new();
        // tab 2 past tab 3 in their own strip
        rig.move_to(210.0, 14.0);
        rig.button(210.0, 14.0, true);
        rig.move_to(204.0 + TAB_WIDTH * 2.0, 14.0);
        rig.button(204.0 + TAB_WIDTH * 2.0, 14.0, false);
        assert_eq!(rig.dock.tree.group_of(&2), Some(&[3_u8, 2][..]));
        // tab 1 from the other group, before both
        rig.frame();
        rig.move_to(6.0, 14.0);
        rig.button(6.0, 14.0, true);
        rig.move_to(208.0, 14.0);
        rig.button(208.0, 14.0, false);
        assert_eq!(rig.dock.tree.group_of(&2), Some(&[1_u8, 3, 2][..]));
    }

    #[test]
    fn active_or_hovered_close_buttons_leave_inactive_tabs_bare() {
        let mut rig = Screen::new();
        rig.close_on = CloseButtons::ActiveOrHovered;
        let (x, y) = TWO_CLOSE;
        rig.move_to(300.0, 290.0);
        let bare = rig.red(x - 8.0, y);
        assert_eq!(rig.red(x, y), bare, "no cross on an unhovered inactive tab");
        rig.move_to(x, y);
        assert_ne!(rig.red(x, y), bare, "hovering the tab shows its cross");
        rig.button(x, y, true);
        rig.button(x, y, false);
        assert_eq!(rig.tab_events, [DockTabEvent::CloseRequested(2)]);
    }

    #[test]
    fn dirty_tabs_show_a_dot_and_clicking_it_closes() {
        let mut rig = Screen::new();
        rig.close_on = CloseButtons::ActiveOrHovered;
        let (x, y) = TWO_CLOSE;
        rig.move_to(300.0, 290.0);
        let bare = rig.red(x - 8.0, y);
        rig.dirty.push(2);
        rig.frame();
        assert_ne!(
            rig.red(x, y),
            bare,
            "the dot sits where the close button is"
        );
        rig.move_to(x, y);
        rig.button(x, y, true);
        rig.button(x, y, false);
        assert_eq!(rig.tab_events, [DockTabEvent::CloseRequested(2)]);
    }

    /// The collapsed second group's icon `i`, as a pointer position.
    fn icon_at(rig: &Screen, i: usize) -> (f32, f32) {
        let strip = rig.dock.layout().groups[1].strip;
        let at = u16::try_from(i).map_or(0.0, f32::from);
        (
            strip.x + strip.width / 2.0,
            strip.y + strip.width * (at + 0.5),
        )
    }

    fn click(rig: &mut Screen, (x, y): (f32, f32)) {
        rig.move_to(x, y);
        rig.button(x, y, true);
        rig.button(x, y, false);
    }

    fn click_icon(rig: &mut Screen, i: usize) {
        let at = icon_at(rig, i);
        click(rig, at);
    }

    #[test]
    fn a_group_folds_to_its_icons_and_opens_again() {
        let mut rig = Screen::new();
        assert!(rig.dock.collapse(3, true), "any panel of the group");
        assert!(rig.dock.is_collapsed(2));
        assert!(!rig.dock.is_collapsed(1));
        assert!(!rig.dock.collapse(2, true), "already folded");
        rig.frame();
        assert_eq!(rig.shown(), [1], "no panel of a folded group is drawn");
        let strip = rig.dock.layout().groups[1].strip;
        assert_eq!(
            strip.width, rig.rig.theme.sizes.tab,
            "the theme's strip size"
        );
        assert!(rig.dock.collapse(2, false));
        rig.frame();
        assert_eq!(rig.shown(), [1, 3]);
    }

    #[test]
    fn an_icon_opens_its_panel_as_a_flyout_until_a_press_outside() {
        let mut rig = Screen::new();
        rig.dock.collapse(2, true);
        rig.frame();
        let strip = rig.dock.layout().groups[1].strip;
        click_icon(&mut rig, 0);
        assert_eq!(rig.dock.flyout(), Some(2));
        assert!(rig.dock.tree.is_active(2));
        let (panel, at) = *rig.drawn.last().expect("the flyout draws");
        assert_eq!(panel, 2);
        assert!(at.right() <= strip.x, "beside the column: {at:?}");
        click_icon(&mut rig, 1);
        click(&mut rig, (50.0, 150.0));
        assert_eq!(rig.dock.flyout(), None, "a press outside closes it");
        assert!(rig.dock.is_collapsed(2), "and the group stays folded");
        assert_eq!(rig.shown(), [1]);
    }

    #[test]
    fn escape_closes_a_flyout() {
        let mut rig = Screen::new();
        rig.dock.collapse(2, true);
        rig.frame();
        click_icon(&mut rig, 1);
        assert_eq!(rig.dock.flyout(), Some(3));
        rig.rig.key(KeyCode::Escape);
        rig.frame();
        assert_eq!(rig.dock.flyout(), None);
    }

    #[test]
    fn enter_on_a_focused_icon_opens_its_flyout() {
        let mut rig = Screen::new();
        rig.dock.collapse(2, true);
        rig.frame();
        // panels 1, 2, 3 are numbered in group order, so panel 3 is the third icon part
        rig.rig.state.focus(0, ICON_PART + 2);
        rig.frame();
        rig.rig.key(KeyCode::Enter);
        rig.frame();
        assert_eq!(rig.dock.flyout(), Some(3));
    }

    #[test]
    fn expanding_a_group_closes_its_flyout() {
        let mut rig = Screen::new();
        rig.dock.collapse(2, true);
        rig.frame();
        click_icon(&mut rig, 0);
        assert!(rig.dock.collapse(2, false));
        assert_eq!(rig.dock.flyout(), None);
        rig.frame();
        assert!(!rig.rig.state.popup.is_open());
    }

    #[cfg(feature = "accessibility")]
    #[test]
    fn collapsed_icons_are_named_buttons() {
        use crate::ui::accessibility::Role;
        let mut rig = Screen::new();
        rig.rig.state.set_accessibility_snapshots(true);
        rig.dock.collapse(2, true);
        rig.frame();
        rig.frame();
        let tree = rig.rig.state.accessibility_snapshot();
        assert!(tree.find(Role::Button, "Two").is_some());
        assert!(tree.find(Role::Button, "Three").is_some());
    }

    #[test]
    fn swipe_zones_only_cut_the_edges_the_dock_shares_with_the_canvas() {
        let canvas = Rect::new(0.0, 0.0, 400.0, 300.0);
        let swipes = [20.0, 0.0, 20.0, 30.0];
        assert_eq!(
            clear_of_swipes(canvas, canvas, swipes),
            Rect::new(20.0, 0.0, 360.0, 270.0)
        );
        // a dock that fills only the middle is nowhere near them
        let inside = Rect::new(50.0, 50.0, 200.0, 100.0);
        assert_eq!(clear_of_swipes(inside, canvas, swipes), inside);
        // on the left edge only
        let left = Rect::new(0.0, 50.0, 100.0, 100.0);
        assert_eq!(
            clear_of_swipes(left, canvas, swipes),
            Rect::new(20.0, 50.0, 80.0, 100.0)
        );
    }
}
