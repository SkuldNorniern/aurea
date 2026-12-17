//! Widgets drawn on a canvas, styled by a [`Theme`] and the same on every platform.

pub mod accessibility;
pub mod component;
mod drag;
mod fling;
mod frame;
pub mod paint;
mod scroll_input;
mod state;
pub mod text_edit;
mod theme;
mod tokens;
pub mod widget;

pub use component::{
    EditMenuLabels, EditableText, FocusRing, Knob, PanZoom, StateColors, TextOutcome, Track, card,
};
pub use drag::DragEnd;
pub use fling::{FLING_DECAY, Fling, Throw};
pub use frame::{Align, Eased, FrameAsk, PressAt, PressDrag, Response, TypedInput, Ui};
pub use paint::{
    Badge, BadgeTone, Border, Component, DetailRow, FmtLabel, IconMark, IconSource, Label, Mark,
    MarkShape, Overflow, Panel, PromptLine, Separator, Shadow, Spinner, Surface, TextSize,
};
pub use state::ScopedId;
pub use state::{Channel, Fonts, InputResponse, Interaction, Sense, UiState, WidgetId};
pub use theme::{Motion, Palette, Sizes, Theme};
pub use tokens::{Shape, TextRole, Tokens};
pub use widget::Widget;
pub use widget::adorn::{Adornment, Leading, OwnedAdornment, OwnedBadge, OwnedIcon, OwnedLeading};
pub use widget::button::{Button, ButtonParts, ButtonStyle, Tone};
pub use widget::chip::{Chip, ChipParts, ChipStyle};
pub use widget::dial::{Dial, DialParts, DialStyle};
pub use widget::dialog::{Dialog, DialogAnswer, DialogKind, DialogParts};
pub use widget::disclosure::{Disclosure, DisclosureParts, DisclosureStyle};
#[cfg(feature = "ui-dock")]
pub use widget::dock::{
    Dock, DockAxis, DockBar, DockGroup, DockLayout, DockMetrics, DockPlan, DockSide, DockStyle,
    DockTabEvent, DockTree, DockView, FloatingPanel,
};
pub use widget::dropdown::{Dropdown, DropdownOption, DropdownParts, DropdownStyle};
pub use widget::empty::{EmptyParts, EmptyState};
pub use widget::link::{Link, LinkParts, LinkStyle};
pub use widget::look::Look;
pub use widget::pager::{Pager, PagerDot, PagerParts, PagerStyle};
pub use widget::popup::{MenuItem, MenuOptions, OwnedMenuItem, PopupStyle};
pub use widget::progress::{ProgressBar, ProgressParts, ProgressStyle};
pub use widget::radio::{RadioGroup, RadioParts, RadioStyle};
pub use widget::ruler::{Ruler, RulerParts};
pub use widget::scroll::{
    ListRow, ListView, Picks, RowHeights, ScrollArea, ScrollStyle, VariableList, scroll_into_view,
    visible_rows, wheel_axis, wheel_steps,
};
pub use widget::segmented::{Segment, Segmented, SegmentedParts, SegmentedStyle};
pub use widget::sheet::{BottomSheet, SheetParts, SheetState};
pub use widget::slider::{Slider, SliderParts, SliderStyle, SliderTrack};
pub use widget::splitter::{Splitter, SplitterHandle, SplitterParts, SplitterStyle};
pub use widget::stepper::{Stepper, StepperParts, StepperStyle};
pub use widget::tabs::{Tab, TabBar, TabBarParts, TabOverflow, TabStyle};
#[cfg(feature = "ui-text-edit")]
pub use widget::text_area::{TextArea, TextAreaParts};
pub use widget::text_field::{FieldStyle, TextField, TextFieldParts};
pub use widget::toast::{Toast, ToastLook, ToastTone, Toasts, ToastsParts};
pub use widget::toggle::{
    Checkbox, CheckboxParts, CheckboxStyle, Toggle, ToggleParts, ToggleStyle,
};
pub use widget::tooltip::TooltipOptions;
pub use widget::tree::{TreeRow, TreeRowParts, TreeStyle, TreeView, tree_rows};
#[cfg(feature = "ui-color")]
pub use widget::{
    color::{ColorPicker, PickerParts, PickerStyle},
    swatch::{Swatch, SwatchParts, SwatchStyle, Swatches},
    wheel::{ColorWheel, WheelParts},
};
#[cfg(feature = "ui-graph")]
pub use {
    component::PlotView,
    paint::{AxisMarks, AxisSide, AxisStyle, GridLines, GridStyle, Marker, Stroke, Trace},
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
        let mut raster = CpuRasterizer::new(100, 100);
        let edge = Rect::new(0.0, 0.0, 20.0, 100.0);
        let inside = Point::new(5.0, 50.0);
        {
            let mut ctx = raster.begin_frame().expect("frame");
            let mut ui = state.frame(&mut *ctx, &theme);
            ui.shield(edge);
            assert!(!ui.state.shielded(inside), "not until the frame ends");
        }
        assert!(state.shielded(inside));
        assert!(!state.shielded(Point::new(50.0, 50.0)));
        {
            let mut ctx = raster.begin_frame().expect("frame");
            drop(state.frame(&mut *ctx, &theme));
        }
        assert!(!state.shielded(inside), "gone once it isn't marked again");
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
        assert!(rig.rig.state.text_focused());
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
        assert!(rig.rig.state.text_focused());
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

/// A canvas, UI state and theme that UI tests draw frames into and feed input to.
#[cfg(test)]
pub(crate) mod rig {
    use super::widget::scroll::wheel_line_pixels;
    use super::{Theme, Ui, UiState, WidgetId};
    use crate::render::{CpuRasterizer, Renderer};
    use crate::window::{
        KeyCode, Modifiers, MouseButton, MouseButtons, PointerKind, ScrollEvent, ScrollPhase,
        ScrollSource, WindowEvent,
    };

    /// A pointer move to `(x, y)` with `buttons` held.
    pub(crate) fn mouse_move(x: impl Into<f64>, y: impl Into<f64>, buttons: u32) -> WindowEvent {
        WindowEvent::MouseMove {
            x: x.into(),
            y: y.into(),
            buttons: MouseButtons::from_bits(buttons),
            modifiers: Modifiers::default(),
            pointer: PointerKind::Mouse,
            time: Default::default(),
        }
    }

    /// The left button going down or up at `(x, y)`.
    pub(crate) fn left_button(x: impl Into<f64>, y: impl Into<f64>, pressed: bool) -> WindowEvent {
        left_button_clicks(x, y, pressed, 1)
    }

    /// Like [`left_button`], as click `clicks` in a row.
    pub(crate) fn left_button_clicks(
        x: impl Into<f64>,
        y: impl Into<f64>,
        pressed: bool,
        clicks: u8,
    ) -> WindowEvent {
        WindowEvent::MouseButton {
            button: MouseButton::Left,
            pressed,
            modifiers: Modifiers::default(),
            x: x.into(),
            y: y.into(),
            click_count: clicks,
            pointer: PointerKind::Mouse,
            time: Default::default(),
        }
    }

    /// A key going down with `modifiers`.
    pub(crate) fn key_down(key: KeyCode, modifiers: Modifiers) -> WindowEvent {
        WindowEvent::KeyInput {
            key,
            pressed: true,
            modifiers,
        }
    }

    pub(crate) struct Rig<Id: WidgetId = u8> {
        pub(crate) raster: CpuRasterizer,
        pub(crate) state: UiState<Id>,
        pub(crate) theme: Theme,
    }

    impl<Id: WidgetId> Rig<Id> {
        /// A `width` by `height` canvas with the dark theme.
        pub(crate) fn new(width: u32, height: u32) -> Self {
            Self {
                raster: CpuRasterizer::new(width, height),
                state: UiState::new(),
                theme: Theme::dark(),
            }
        }

        /// Values land at once instead of easing.
        pub(crate) fn still(mut self) -> Self {
            self.state.set_reduced_motion(true);
            self
        }

        /// Like [`Self::frame`], also counting the allocations `draw` makes on this thread.
        pub(crate) fn counted<R>(&mut self, draw: impl FnOnce(&mut Ui<'_, Id>) -> R) -> (R, u64) {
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

        /// Draws one frame with `draw`.
        pub(crate) fn frame<R>(&mut self, draw: impl FnOnce(&mut Ui<'_, Id>) -> R) -> R {
            let mut ctx = self.raster.begin_frame().expect("frame");
            let out = draw(&mut self.state.frame(&mut *ctx, &self.theme));
            drop(ctx);
            self.raster.end_frame().expect("end");
            out
        }

        /// Hands `event` to the state; whether it changed anything.
        pub(crate) fn send(&mut self, event: WindowEvent) -> bool {
            self.state.handle(&event)
        }

        /// Moves the pointer to `(x, y)`, no button held.
        pub(crate) fn at(&mut self, x: impl Into<f64>, y: impl Into<f64>) {
            self.send(mouse_move(x, y, 0));
        }

        /// Moves the pointer to `(x, y)` with the left button held.
        pub(crate) fn drag_to(&mut self, x: impl Into<f64>, y: impl Into<f64>) {
            self.send(mouse_move(x, y, 1));
        }

        /// The left button going down or up at `(x, y)`.
        pub(crate) fn button(&mut self, x: impl Into<f64>, y: impl Into<f64>, pressed: bool) {
            self.send(left_button(x, y, pressed));
        }

        /// A press and release at `(x, y)`.
        pub(crate) fn click(&mut self, x: impl Into<f64> + Copy, y: impl Into<f64> + Copy) {
            self.button(x, y, true);
            self.button(x, y, false);
        }

        /// The pointer at `(x, y)` and the wheel turned by `(dx, dy)` notches.
        pub(crate) fn wheel(
            &mut self,
            x: impl Into<f64> + Copy,
            y: impl Into<f64> + Copy,
            dx: impl Into<f64>,
            dy: impl Into<f64>,
        ) {
            self.at(x, y);
            let line = f64::from(wheel_line_pixels());
            self.send(WindowEvent::Scroll(ScrollEvent {
                x: x.into(),
                y: y.into(),
                ..ScrollEvent::wheel(dx.into(), dy.into(), line, Modifiers::default())
            }));
        }

        /// The pointer at `(x, y)` and a trackpad moving `(dx, dy)` pixels in `phase`.
        pub(crate) fn trackpad(
            &mut self,
            x: impl Into<f64> + Copy,
            y: impl Into<f64> + Copy,
            dx: impl Into<f64>,
            dy: impl Into<f64>,
            phase: ScrollPhase,
        ) {
            self.at(x, y);
            self.send(WindowEvent::Scroll(ScrollEvent {
                delta_x: dx.into(),
                delta_y: dy.into(),
                clicks: None,
                source: ScrollSource::Trackpad,
                phase,
                inverted: true,
                x: x.into(),
                y: y.into(),
                modifiers: Modifiers::default(),
            }));
        }

        /// `key` going down, no modifiers.
        pub(crate) fn key(&mut self, key: KeyCode) {
            self.send(key_down(key, Modifiers::default()));
        }

        /// `text` typed.
        pub(crate) fn type_text(&mut self, text: &str) {
            self.send(WindowEvent::TextInput {
                text: text.to_string(),
            });
        }

        /// The drawn pixel at `(x, y)` as the frame stores it: B, G, R, A.
        pub(crate) fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
            let frame = self.raster.frame_output().expect("pixels");
            let at = (y as usize * frame.width as usize + x as usize) * 4;
            let bytes = frame.bytes();
            [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]
        }
    }
}

#[cfg(test)]
mod integration;
