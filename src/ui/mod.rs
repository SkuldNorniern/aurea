//! Widgets drawn on a canvas, styled by a [`Theme`] and the same on every platform.

pub mod accessibility;
mod builders;
mod clip;
pub(crate) mod clipboard;
// Everything in `component`, `paint` and `widget` is exported here. The module paths stay for
// code that used them, out of the docs so each item has one path.
#[doc(hidden)]
pub mod component;
mod drag;
mod fling;
mod frame;
#[cfg(any(test, feature = "test-harness"))]
pub mod harness;
pub mod layout;
#[doc(hidden)]
pub mod paint;
mod scroll_input;
mod state;
pub mod text_edit;
mod theme;
mod tokens;
#[doc(hidden)]
pub mod widget;

// The frame, what it keeps and what it answers.
pub use clip::Clip;
pub use frame::{Align, Eased, FrameAsk, PressAt, PressDrag, Response, TypedInput, Ui};
pub use state::{Channel, Fonts, InputResponse, Interaction, ScopedId, Sense, UiState, WidgetId};
pub use widget::Widget;
pub use widget::look::Look;

// Drag, fling and pan.
pub use component::PanZoom;
pub use drag::DragEnd;
pub use fling::{FLING_DECAY, Fling, Throw};

// Theme.
pub use theme::{Motion, Palette, Sizes, Theme};
pub use tokens::{Shape, TextRole, Tokens};

// Pieces that draw, for widgets of the app's own.
pub use component::{
    EditMenuLabels, EditRow, EditableText, FocusRing, Knob, StateColors, TextOutcome, Track, card,
};
#[cfg(feature = "ui-color")]
pub use paint::{AlphaStrip, Checker, HueStrip, PickRing, SvField};
pub use paint::{
    Badge, BadgeTone, Border, Component, DetailRow, FmtLabel, IconMark, IconSource, Label, Mark,
    MarkShape, Overflow, Panel, PromptLine, Separator, Shadow, Spinner, Surface, TextSize,
};

// Widgets.
pub use widget::adorn::{Adornment, Leading, OwnedAdornment, OwnedBadge, OwnedIcon, OwnedLeading};
pub use widget::async_image::{AsyncImage, ImageState};
pub use widget::button::{Button, ButtonParts, ButtonStyle, Tone};
pub use widget::chip::{Chip, ChipParts, ChipStyle};
pub use widget::dial::{Dial, DialParts, DialStyle};
pub use widget::dialog::{Dialog, DialogAnswer, DialogBody, DialogKind, DialogParts};
pub use widget::disclosure::{Disclosure, DisclosureParts, DisclosureStyle};
#[cfg(feature = "ui-dock")]
#[allow(deprecated)]
pub use widget::dock::DockAxis;
#[cfg(feature = "ui-dock")]
pub use widget::dock::{
    CloseButtons, Dock, DockBar, DockGroup, DockLayout, DockMetrics, DockPanel, DockPanels,
    DockPlan, DockSide, DockStyle, DockTab, DockTabEvent, DockTree, DockView, FloatingPanel,
};
pub use widget::dropdown::{Dropdown, DropdownOption, DropdownParts, DropdownStyle};
pub use widget::empty::{EmptyParts, EmptyState};
pub use widget::link::{Link, LinkParts, LinkStyle};
pub use widget::pager::{Pager, PagerDot, PagerParts, PagerStyle};
pub use widget::popup::{MenuItem, MenuOptions, OwnedMenuItem, PopupCard, PopupStyle};
pub use widget::progress::{ProgressBar, ProgressParts, ProgressStyle};
pub use widget::radio::{RadioGroup, RadioOption, RadioParts, RadioStyle};
pub use widget::ruler::{Ruler, RulerNumbers, RulerParts};
#[allow(deprecated)]
pub use widget::scroll::wheel_axis;
pub use widget::scroll::{
    ListRow, ListRows, ListView, Picks, RowHeights, Scroll, ScrollArea, ScrollMeasure, ScrollStyle,
    VariableList, VariableRows, dominant_axis, scroll_into_view, visible_rows, wheel_steps,
};
pub use widget::segmented::{Segment, Segmented, SegmentedParts, SegmentedStyle};
pub use widget::sheet::{BottomSheet, SheetBody, SheetParts, SheetState};
pub use widget::slider::{Slider, SliderParts, SliderStyle, SliderTrack};
pub use widget::splitter::{Split, Splitter, SplitterHandle, SplitterParts, SplitterStyle};
pub use widget::stepper::{Stepper, StepperParts, StepperStyle};
pub use widget::tabs::{Tab, TabBar, TabBarParts, TabMove, TabOverflow, TabStyle};
#[cfg(feature = "ui-text-edit")]
pub use widget::text_area::{TextArea, TextAreaParts};
pub use widget::text_field::{FieldStyle, TextField, TextFieldParts};
pub use widget::toast::{Toast, ToastLook, ToastTone, Toasts, ToastsParts};
pub use widget::toggle::{
    Checkbox, CheckboxParts, CheckboxStyle, Toggle, ToggleParts, ToggleStyle,
};
pub use widget::tooltip::{Tooltip, TooltipOptions};
pub use widget::tree::{TreeRow, TreeRowParts, TreeRows, TreeStyle, TreeView, tree_rows};
pub use widget::window_bar::{WindowBar, WindowBarSpace, WindowBarStyle};
#[cfg(feature = "ui-color")]
pub use widget::{
    color::{ColorPicker, PickerParts, PickerStyle},
    swatch::{Swatch, SwatchParts, SwatchStyle, Swatches},
    wheel::{ColorWheel, WheelParts},
};
#[cfg(feature = "ui-graph")]
pub use {
    component::PlotView,
    paint::{
        AxisMarks, AxisSide, AxisStyle, GridLines, GridStyle, Legend, LegendEntry, Marker, Stroke,
        Trace,
    },
    widget::graph::{self, GraphStyle, GraphView, ScopeStyle, ScopeView},
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_on_either_side_of_tab_goes_to_its_own_field() {
        for reverse in [false, true] {
            let mut rig = Rig::new(160, 100);
            let (mut first, mut second) = (String::new(), String::new());
            let frame = |rig: &mut Rig, first: &mut String, second: &mut String, reverse: bool| {
                rig.frame(|ui| {
                    let a = Rect::new(0.0, 0.0, 120.0, 32.0);
                    let b = Rect::new(0.0, 40.0, 120.0, 32.0);
                    if reverse {
                        TextField::new(second).show(ui, 2, b).expect("second");
                        TextField::new(first).show(ui, 1, a).expect("first");
                    } else {
                        TextField::new(first).show(ui, 1, a).expect("first");
                        TextField::new(second).show(ui, 2, b).expect("second");
                    }
                });
            };
            frame(&mut rig, &mut first, &mut second, false);
            rig.key(KeyCode::Tab);
            frame(&mut rig, &mut first, &mut second, false);
            rig.type_text("a");
            rig.key(KeyCode::Tab);
            rig.type_text("b");
            frame(&mut rig, &mut first, &mut second, reverse);
            assert_eq!(first, "a");
            assert_eq!(second, "b");
            rig.type_text("c");
            frame(&mut rig, &mut first, &mut second, reverse);
            assert_eq!(second, "bc");
        }
    }
    use crate::Rect;
    use crate::ui::rig::{Rig, key_down, mouse_move};
    use crate::window::{KeyCode, Modifiers, WindowEvent};

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Id {
        Go,
        Other,
        Switch,
        Name,
        Level,
    }

    #[derive(Default)]
    struct App {
        clicks: u32,
        on: bool,
        name: String,
        level: f32,
    }

    const GO: Rect = Rect::new(10.0, 10.0, 100.0, 30.0);
    const OTHER: Rect = Rect::new(120.0, 10.0, 100.0, 30.0);
    const SWITCH: Rect = Rect::new(10.0, 50.0, 200.0, 28.0);
    const NAME: Rect = Rect::new(10.0, 90.0, 200.0, 30.0);
    const LEVEL: Rect = Rect::new(10.0, 130.0, 200.0, 24.0);

    struct Screen {
        rig: Rig<Id>,
        app: App,
    }

    impl Screen {
        fn new() -> Self {
            let mut screen = Self {
                rig: Rig::new(240, 170).still(),
                app: App::default(),
            };
            screen.frame();
            screen
        }

        fn frame(&mut self) {
            let app = &mut self.app;
            self.rig.frame(|ui| {
                if Button::new("Go")
                    .show(ui, Id::Go, GO)
                    .expect("draw")
                    .clicked
                {
                    app.clicks += 1;
                }
                Button::new("Other")
                    .show(ui, Id::Other, OTHER)
                    .expect("draw");
                Toggle::new(&mut app.on)
                    .label("On")
                    .show(ui, Id::Switch, SWITCH)
                    .expect("draw");
                TextField::new(&mut app.name)
                    .show(ui, Id::Name, NAME)
                    .expect("draw");
                Slider::new(&mut app.level, 0.0..=1.0)
                    .step(0.1)
                    .show(ui, Id::Level, LEVEL)
                    .expect("draw");
            });
        }

        fn click(&mut self, rect: Rect) {
            let (x, y) = (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
            self.rig.click(x, y);
            self.frame();
        }

        fn key(&mut self, key: KeyCode, modifiers: Modifiers) {
            self.rig.send(key_down(key, modifiers));
            self.frame();
        }
    }

    #[test]
    fn a_shield_holds_for_the_next_frames_events() {
        use crate::render::{CpuRasterizer, Point, Renderer};
        let mut state = UiState::<u8>::new();
        let theme = Theme::dark();
        let mut raster = CpuRasterizer::with_size((100, 100));
        let edge = Rect::new(0.0, 0.0, 20.0, 100.0);
        let inside = Point::new(5.0, 50.0);
        {
            let mut ctx = raster.begin_frame().expect("frame");
            let mut ui = state.frame(&mut *ctx, &theme);
            ui.shield(edge);
            assert!(!ui.state.is_shielded(inside), "not until the frame ends");
        }
        assert!(state.is_shielded(inside));
        assert!(!state.is_shielded(Point::new(50.0, 50.0)));
        {
            let mut ctx = raster.begin_frame().expect("frame");
            drop(state.frame(&mut *ctx, &theme));
        }
        assert!(
            !state.is_shielded(inside),
            "gone once it isn't marked again"
        );
    }

    #[test]
    fn a_click_lands_on_what_was_drawn_there() {
        let mut rig = Screen::new();
        rig.click(GO);
        assert_eq!(rig.app.clicks, 1);
        rig.click(OTHER);
        assert_eq!(rig.app.clicks, 1);
    }

    #[test]
    fn letting_go_somewhere_else_is_no_click() {
        let mut rig = Screen::new();
        rig.rig.button(20.0, 20.0, true);
        rig.frame();
        rig.rig.button(200.0, 160.0, false);
        rig.frame();
        assert_eq!(rig.app.clicks, 0);
    }

    #[test]
    fn losing_window_focus_cancels_queued_pointer_actions() {
        let mut rig = Screen::new();
        rig.rig.button(GO.x + 20.0, GO.y + 12.0, true);
        rig.rig.button(GO.x + 20.0, GO.y + 12.0, false);
        rig.rig.send(WindowEvent::Unfocused);
        rig.frame();
        assert_eq!(
            rig.app.clicks, 0,
            "queued click was cancelled on focus loss"
        );
        rig.rig.button(GO.x + 20.0, GO.y + 12.0, false);
        rig.frame();
        assert_eq!(rig.app.clicks, 0, "no stale press survives focus loss");
        rig.click(GO);
        assert_eq!(rig.app.clicks, 1, "subsequent clicks still work");
    }

    #[test]
    fn tab_walks_the_widgets_and_space_presses() {
        let mut rig = Screen::new();
        rig.key(KeyCode::Tab, Modifiers::default());
        rig.key(KeyCode::Space, Modifiers::default());
        assert_eq!(rig.app.clicks, 1, "Tab lands on the first button");
        rig.key(KeyCode::Tab, Modifiers::default());
        rig.key(KeyCode::Tab, Modifiers::default());
        rig.key(KeyCode::Enter, Modifiers::default());
        assert!(rig.app.on, "two more Tabs reach the switch");
        let back = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        rig.key(KeyCode::Tab, back);
        rig.key(KeyCode::Tab, back);
        rig.key(KeyCode::Enter, Modifiers::default());
        assert_eq!(rig.app.clicks, 2, "Shift+Tab goes back");
    }

    #[test]
    fn a_focused_field_takes_typing_and_the_rest_do_not() {
        let mut rig = Screen::new();
        assert!(!rig.rig.send(WindowEvent::TextInput { text: "x".into() }));
        rig.click(NAME);
        assert!(rig.rig.state.is_text_focused());
        assert!(rig.rig.send(WindowEvent::TextInput {
            text: "hello".into()
        }));
        rig.frame();
        rig.key(KeyCode::Backspace, Modifiers::default());
        assert_eq!(rig.app.name, "hell");
        assert!(
            rig.rig.state.ime_area().is_some(),
            "the input method is told where the caret is"
        );
        rig.key(KeyCode::Escape, Modifiers::default());
        assert!(!rig.rig.state.has_focus());
    }

    #[test]
    fn focusing_from_code_selects_the_field() {
        let mut rig = Screen::new();
        rig.app.name = "old".into();
        rig.rig.state.focus(Id::Name, 0);
        rig.frame();
        assert!(rig.rig.state.is_text_focused());
        assert!(rig.rig.send(WindowEvent::TextInput { text: "new".into() }));
        rig.frame();
        assert_eq!(rig.app.name, "new", "typing replaced what was selected");
    }

    #[test]
    fn dragging_a_slider_and_its_keys() {
        let mut rig = Screen::new();
        rig.rig.button(LEVEL.x + 2.0, LEVEL.y + 12.0, true);
        rig.frame();
        rig.rig.send(mouse_move(LEVEL.right(), LEVEL.y + 12.0, 0));
        rig.frame();
        assert_eq!(rig.app.level, 1.0);
        rig.rig.button(LEVEL.right(), LEVEL.y + 12.0, false);
        rig.frame();
        rig.key(KeyCode::Left, Modifiers::default());
        assert!(
            (rig.app.level - 0.9).abs() < 1e-4,
            "the step, from the keyboard"
        );
    }

    #[test]
    fn an_idle_ui_asks_for_no_frames() {
        let mut rig = Screen::new();
        rig.frame();
        assert!(!rig.rig.state.wants_frame());
        assert!(
            !rig.rig.send(mouse_move(230.0, 165.0, 0)),
            "moving over nothing needs no frame"
        );
        assert!(
            rig.rig.send(mouse_move(20.0, 20.0, 0)),
            "moving onto a button does"
        );
    }
}

/// An allocator that counts per thread, so tests can say what a frame allocates.
#[cfg(test)]
mod counting {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    struct Counting;

    thread_local! {
        static MADE: Cell<u64> = const { Cell::new(0) };
    }

    #[global_allocator]
    static GLOBAL: Counting = Counting;

    /// Allocations this thread has made.
    pub(super) fn allocations() -> u64 {
        MADE.with(Cell::get)
    }

    fn count() {
        let _ = MADE.try_with(|made| made.set(made.get() + 1));
    }

    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            count();
            unsafe { System.alloc(layout) }
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            count();
            unsafe { System.alloc_zeroed(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            count();
            unsafe { System.realloc(ptr, layout, size) }
        }
    }
}

/// What a steady frame of each widget allocates.
#[cfg(test)]
mod allocations {
    use crate::Rect;
    use crate::render::{Color, Icon, Point};
    use crate::ui::rig::Rig;
    use crate::ui::{Button, ScrollArea, Slider, TextField, Ui};

    const AT: Rect = Rect::new(10.0, 10.0, 200.0, 24.0);

    /// Allocations in the last of a run of identical frames of `draw`, once the state has settled.
    fn steady(mut draw: impl FnMut(&mut Ui<'_, u8>)) -> u64 {
        let mut rig: Rig = Rig::new(400, 300);
        let mut made = 0;
        for _ in 0..40 {
            made = rig.counted(&mut draw).1;
        }
        made
    }

    #[test]
    fn a_steady_frame_of_a_plain_widget_allocates_nothing() {
        let mut level = 0.5;
        let mut text = String::from("hello");
        let mut offset = 0.0;
        assert_eq!(
            steady(|ui| {
                Slider::new(&mut level, 0.0..=1.0).show(ui, 1, AT).unwrap();
            }),
            0,
            "slider"
        );
        assert_eq!(
            steady(|ui| {
                ui.circle(Point::new(50.0, 50.0), 8.0, Color::rgb(200, 0, 0))
                    .unwrap();
            }),
            0,
            "circle"
        );
        assert_eq!(
            steady(|ui| {
                Button::icon_only(Icon::Plus)
                    .show(ui, 1, Rect::new(10.0, 10.0, 32.0, 32.0))
                    .unwrap();
            }),
            0,
            "icon button"
        );
        assert_eq!(
            steady(|ui| {
                Button::new("Save").show(ui, 1, AT).unwrap();
            }),
            0,
            "text button"
        );
        assert_eq!(
            steady(|ui| {
                TextField::new(&mut text).show(ui, 1, AT).unwrap();
            }),
            0,
            "text field"
        );
        assert_eq!(
            steady(|ui| {
                ScrollArea::new(&mut offset, 1000.0)
                    .show(ui, 1, Rect::new(0.0, 0.0, 300.0, 200.0), |_, _, _| Ok(()))
                    .unwrap();
            }),
            0,
            "scroll area"
        );
    }

    #[test]
    fn a_steady_frame_of_a_field_with_suggestions_allocates_only_their_list() {
        let items = ["alpha", "beta"];
        let focused = |items: &[&str]| {
            let mut text = String::from("a");
            let mut rig: Rig = Rig::new(400, 300);
            rig.state.focus(1, 0);
            let mut made = 0;
            for _ in 0..40 {
                made = rig
                    .counted(|ui| {
                        TextField::new(&mut text)
                            .suggestions(items)
                            .show(ui, 1, AT)
                            .unwrap();
                    })
                    .1;
            }
            made
        };
        assert_eq!(
            focused(&items),
            focused(&items[..0]) + 1,
            "the borrowed list of the items"
        );
    }

    #[cfg(feature = "ui-color")]
    #[test]
    fn a_steady_frame_of_the_colour_widgets_allocates_nothing() {
        use crate::render::Hsv;
        use crate::ui::{ColorPicker, Swatches};
        let colors: Vec<Color> = (0..12).map(|i| Color::rgb(i * 20, 90, 200)).collect();
        let mut picked = Some(2);
        assert_eq!(
            steady(|ui| {
                Swatches::new(&colors, &mut picked)
                    .show(ui, 1, Rect::new(0.0, 0.0, 200.0, 80.0))
                    .unwrap();
            }),
            0,
            "swatches"
        );
        let mut hsv = Hsv::new(200.0, 0.5, 0.5, 1.0);
        let mut hex = String::from("#336699");
        assert_eq!(
            steady(|ui| {
                ColorPicker::new(&mut hsv)
                    .hex_field(&mut hex)
                    .show(ui, 1, Rect::new(0.0, 0.0, 240.0, 220.0))
                    .unwrap();
            }),
            0,
            "colour picker with a hex field"
        );
    }

    #[test]
    fn a_steady_frame_of_a_flex_and_a_grid_allocates_nothing() {
        use crate::ui::layout::flex::{self, Flex, Justify};
        use crate::ui::layout::grid::{self, Grid, Track};
        let flex_items: Vec<_> = (0..60)
            .map(|i| flex::Item::sized(20.0 + (i % 7) as f32 * 9.0, 18.0).grow((i % 3) as f32))
            .collect();
        let mut flexed = flex::Layout::new();
        let area = Rect::new(0.0, 0.0, 380.0, 280.0);
        assert_eq!(
            steady(|_| {
                Flex::row()
                    .wrap()
                    .gap(4.0)
                    .justify(Justify::SpaceBetween)
                    .layout(area, &flex_items, &mut flexed);
            }),
            0,
            "flex"
        );
        let grid_items: Vec<_> = (0..90)
            .map(|i| match i % 9 {
                0 => grid::Item::sized(30.0, 12.0).span(2, 1),
                4 => grid::Item::new().at(1, 2),
                _ => grid::Item::sized(10.0, 10.0),
            })
            .collect();
        let tracks = [
            Track::px(30.0),
            Track::fr(1.0),
            Track::auto(),
            Track::fr(2.0),
        ];
        let mut gridded = grid::Layout::new();
        assert_eq!(
            steady(|_| {
                Grid::new(&tracks, &[Track::auto(); 3]).gap(2.0).layout(
                    area,
                    &grid_items,
                    &mut gridded,
                );
            }),
            0,
            "grid"
        );
    }

    #[cfg(feature = "ui-dock")]
    #[test]
    fn a_steady_frame_of_a_dock_allocates_nothing() {
        use crate::ui::{Dock, DockSide, DockTree, DockView};
        let mut tree = DockTree::new(1u8);
        tree.insert(2, 1, DockSide::Right);
        let mut dock = Dock::new(tree);
        assert_eq!(
            steady(|ui| {
                DockView::new(
                    &mut dock,
                    |p: u8| ["", "One", "Two"][usize::from(p)],
                    |_: &mut Ui<'_, u8>, _, _| Ok(()),
                )
                .show(ui, 0, Rect::new(0.0, 0.0, 400.0, 300.0))
                .unwrap();
            }),
            0
        );
    }
}

/// The harness UI tests draw frames into and feed input to, plus the alloc-counting frame.
#[cfg(test)]
pub(crate) mod rig {
    use super::{Ui, WidgetId};
    use crate::render::Renderer;

    pub(crate) use super::harness::{
        Harness as Rig, key_down, left_button, left_button_clicks, mouse_move,
    };

    impl<Id: WidgetId> Rig<Id> {
        /// Like [`Self::frame`], also counting the allocations `draw` makes on this thread.
        pub(crate) fn counted<R>(&mut self, draw: impl FnOnce(&mut Ui<'_, Id>) -> R) -> (R, u64) {
            // the accessibility tree allocates, and is not what is counted
            self.state.set_accessibility_snapshots(false);
            let mut ctx = self.raster.begin_frame().expect("frame");
            let mut ui = self.state.frame(&mut *ctx, &self.theme);
            let before = super::counting::allocations();
            let out = draw(&mut ui);
            let made = super::counting::allocations() - before;
            drop(ui);
            drop(ctx);
            self.raster.end_frame().expect("end");
            (out, made)
        }
    }
}

#[cfg(test)]
mod integration;
