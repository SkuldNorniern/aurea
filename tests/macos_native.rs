//! Native element checks on AppKit, the macOS side of the Windows and Linux unit tests. AppKit
//! only works on the main thread, which libtest never runs tests on, so this binary runs them
//! itself. The checks create windows, so they run only with `--ignored`:
//! `cargo test --test macos_native -- --ignored`.

#[cfg(target_os = "macos")]
mod appkit {
    //! Just enough of the Objective-C runtime to read and poke AppKit views.

    use std::ffi::{CStr, CString, c_char, c_void};
    use std::mem::transmute;
    use std::ptr::null_mut;

    pub type Id = *mut c_void;

    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn sel_registerName(name: *const c_char) -> Id;
        fn objc_msgSend();
        #[cfg(target_arch = "x86_64")]
        fn objc_msgSend_stret();
    }

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventCreateKeyboardEvent(source: Id, key: u16, down: bool) -> Id;
        fn CGEventSetFlags(event: Id, flags: u64);
        fn CGEventCreateMouseEvent(source: Id, kind: u32, at: Point, button: u32) -> Id;
        fn CFRelease(object: Id);
    }

    pub fn class(name: &CStr) -> Id {
        unsafe { objc_getClass(name.as_ptr()) }
    }

    fn sel(name: &CStr) -> Id {
        unsafe { sel_registerName(name.as_ptr()) }
    }

    macro_rules! sender {
        ($name:ident, ($($arg:ident: $ty:ty),*) -> $ret:ty) => {
            pub fn $name(object: Id, selector: &CStr $(, $arg: $ty)*) -> $ret {
                let send: unsafe extern "C" fn(Id, Id $(, $ty)*) -> $ret =
                    unsafe { transmute(objc_msgSend as unsafe extern "C" fn()) };
                unsafe { send(object, sel(selector) $(, $arg)*) }
            }
        };
    }

    sender!(id, () -> Id);
    sender!(id_id, (a: Id) -> Id);
    sender!(id_id_id_int, (a: Id, b: Id, c: isize) -> Id);
    sender!(id_int, (a: isize) -> Id);
    sender!(id_int_int_bool, (a: isize, b: isize, c: bool) -> Id);
    sender!(int, () -> isize);
    sender!(boolean, () -> bool);
    sender!(void_id, (a: Id) -> ());
    sender!(void_id_bool, (a: Id, b: bool) -> ());
    sender!(id_id_float, (a: Id, b: f64) -> Id);
    sender!(id_float4, (a: f64, b: f64, c: f64, d: f64) -> Id);
    sender!(float, () -> f64);
    sender!(boolean_id, (a: Id) -> bool);
    sender!(void_id_range_range, (a: Id, b: Range, c: Range) -> ());
    sender!(void_id_range, (a: Id, b: Range) -> ());
    sender!(range, () -> Range);
    sender!(id_range_ptr, (a: Range, b: *mut Range) -> Id);

    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Range {
        pub location: usize,
        pub length: usize,
    }

    #[repr(C)]
    pub struct Point {
        x: f64,
        y: f64,
    }

    pub const LEFT_DOWN: u32 = 1;
    pub const RIGHT_DOWN: u32 = 3;

    /// A button press at a point of the main screen; `kind` is a CGEventType such as
    /// [`LEFT_DOWN`].
    pub fn press(kind: u32) -> Id {
        let button = u32::from(kind == RIGHT_DOWN);
        let at = Point { x: 200.0, y: 200.0 };
        let event = unsafe { CGEventCreateMouseEvent(null_mut(), kind, at, button) };
        let wrapped = id_id(class(c"NSEvent"), c"eventWithCGEvent:", event);
        unsafe { CFRelease(event) };
        wrapped
    }

    pub fn string(text: Id) -> String {
        if text.is_null() {
            return String::new();
        }
        let utf8 = id(text, c"UTF8String").cast::<c_char>();
        if utf8.is_null() {
            return String::new();
        }
        unsafe { CStr::from_ptr(utf8) }
            .to_string_lossy()
            .into_owned()
    }

    pub fn ns_string(text: &str) -> Id {
        let text = CString::new(text).unwrap_or_default();
        id_id(
            class(c"NSString"),
            c"stringWithUTF8String:",
            text.as_ptr().cast_mut().cast(),
        )
    }

    pub fn document(scroll: Id) -> Id {
        id(scroll, c"documentView")
    }

    /// A key press with `flags`, CGEventFlags such as [`COMMAND`], made as the window server
    /// would deliver it.
    pub fn key(code: u16, flags: u64) -> Id {
        let event = unsafe { CGEventCreateKeyboardEvent(null_mut(), code, true) };
        unsafe { CGEventSetFlags(event, flags) };
        let wrapped = id_id(class(c"NSEvent"), c"eventWithCGEvent:", event);
        unsafe { CFRelease(event) };
        wrapped
    }

    pub const KEY_A: u16 = 0;
    pub const KEY_RETURN: u16 = 36;
    pub const COMMAND: u64 = 0x0010_0000;
    pub const CONTROL: u64 = 0x0004_0000;
    pub const KEY_DOWN: u16 = 125;

    /// Selects `row` the way a click does: the table reports it to its delegate.
    pub fn user_selects(table: Id, row: usize) {
        let rows = id_int(
            class(c"NSIndexSet"),
            c"indexSetWithIndex:",
            isize::try_from(row).unwrap_or(0),
        );
        void_id_bool(
            table,
            c"selectRowIndexes:byExtendingSelection:",
            rows,
            false,
        );
    }

    pub fn accessibility_label(view: Id) -> String {
        string(id(view, c"accessibilityLabel"))
    }
    #[repr(C)]
    #[derive(Default)]
    struct Rect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    }

    /// A rect property such as a view's `frame`, as x, y, width, height.
    pub fn rect(object: Id, selector: &CStr) -> (f64, f64, f64, f64) {
        let selector = sel(selector);
        #[cfg(target_arch = "x86_64")]
        let frame = {
            let mut frame = Rect::default();
            let send: unsafe extern "C" fn(*mut Rect, Id, Id) =
                unsafe { transmute(objc_msgSend_stret as unsafe extern "C" fn()) };
            unsafe { send(&raw mut frame, object, selector) };
            frame
        };
        #[cfg(not(target_arch = "x86_64"))]
        let frame = {
            let send: unsafe extern "C" fn(Id, Id) -> Rect =
                unsafe { transmute(objc_msgSend as unsafe extern "C" fn()) };
            unsafe { send(object, selector) }
        };
        (frame.x, frame.y, frame.width, frame.height)
    }

    /// The main screen's visible frame, less the menu bar and Dock.
    pub fn visible_size() -> (f64, f64) {
        let (_, _, width, height) = rect(id(class(c"NSScreen"), c"mainScreen"), c"visibleFrame");
        (width, height)
    }
}

#[cfg(target_os = "macos")]
mod checks {
    use super::appkit::{self, Id};
    use aurea::elements::{
        Axis, Button, Checkbox, Container, Label, RadioGroup, RowList, ScrollView, ScrollbarPolicy,
        Shared, SidebarList, Slider, Spacer, Stack, Table, TextControl, TextEditor, TextFeatures,
        TextView,
    };
    use aurea::platform::device;
    use aurea::render::Image;
    use aurea::window::WindowPlacement;
    use aurea::{AureaError, AureaResult, CursorIcon, Element, Size, Window, WindowEvent};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    fn settle(window: &Window) {
        for _ in 0..5 {
            window.poll_events();
        }
    }

    fn recorder<T: 'static>() -> (Rc<RefCell<Vec<T>>>, impl Fn(T) + 'static) {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&seen);
        (seen, move |value| log.borrow_mut().push(value))
    }

    fn rooted<E: Element + 'static>(window: &mut Window, element: E) -> AureaResult<Shared<E>> {
        let shared = Shared::new(element);
        let mut root = Stack::new(Axis::Column)?;
        root.add_weighted(shared.clone(), 1.0)?;
        window.set_content(root)?;
        Ok(shared)
    }

    fn row(name: &str, detail: &str) -> AureaResult<(Stack, Shared<Label>)> {
        let label = Shared::new(Label::new(name)?);
        let mut row = Stack::new(Axis::Row)?;
        row.add(label.clone())?;
        row.add_weighted(Label::new(detail)?, 1.0)?;
        row.add(Button::new("Open")?)?;
        Ok((row, label))
    }

    pub fn rows_keep_their_ids_and_elements() -> AureaResult<()> {
        let mut window = Window::new("rows", (500, 300))?;
        let list = rooted(&mut window, RowList::new()?)?;
        let (a, _) = row("ft4232h", "USB")?;
        let (b, b_label) = row("mcp2221a", "I2C")?;
        let (c, _) = row("ch347", "SPI")?;
        {
            let mut l = list.borrow_mut();
            l.add_row(10, a)?;
            l.add_row(20, b)?;
            l.insert_row(0, 5, c)?;
            assert_eq!(l.rows(), [5, 10, 20]);
        }
        let table = appkit::document(list.handle());
        assert_eq!(appkit::int(table, c"numberOfRows"), 3);
        b_label.borrow_mut().set_text("mcp2221a · 한글")?;
        list.borrow_mut().remove_row(20)?;
        assert!(!b_label.is_alive(), "a removed row's element is destroyed");
        assert_eq!(list.borrow().rows(), [5, 10]);
        assert_eq!(appkit::int(table, c"numberOfRows"), 2);
        list.borrow_mut().clear()?;
        assert!(list.borrow().rows().is_empty());
        assert_eq!(appkit::int(table, c"numberOfRows"), 0);
        Ok(())
    }

    pub fn bad_rows_are_refused() -> AureaResult<()> {
        let mut window = Window::new("rows refuse", (500, 300))?;
        let list = rooted(&mut window, RowList::new()?)?;
        let mut l = list.borrow_mut();
        l.add_row(5, row("one", "")?.0)?;
        assert!(l.add_row(5, row("dup", "")?.0).is_err(), "ids are unique");
        assert!(l.insert_row(9, 6, row("past the end", "")?.0).is_err());
        assert!(l.remove_row(99).is_err());
        assert!(l.set_selected(Some(99)).is_err());
        assert_eq!(l.rows(), [5]);
        Ok(())
    }

    pub fn only_the_users_row_selection_is_reported() -> AureaResult<()> {
        let mut window = Window::new("rows select", (500, 300))?;
        let list = rooted(&mut window, RowList::new()?)?;
        let (seen, log) = recorder();
        list.borrow().set_on_select(log)?;
        for (id, name) in [(7, "a"), (8, "b"), (9, "c")] {
            list.borrow_mut().add_row(id, row(name, "")?.0)?;
        }
        list.borrow_mut().set_selected(Some(8))?;
        list.borrow_mut().remove_row(7)?;
        assert_eq!(
            list.borrow().selected(),
            Some(8),
            "selection follows its row"
        );
        settle(&window);
        assert!(seen.borrow().is_empty(), "{:?}", seen.borrow());

        let table = appkit::document(list.handle());
        appkit::user_selects(table, 1);
        settle(&window);
        assert_eq!(seen.borrow().as_slice(), [Some(9)]);
        list.borrow_mut().set_selected(Some(8))?;
        appkit::void_id(table, c"keyDown:", appkit::key(appkit::KEY_DOWN, 0));
        settle(&window);
        assert_eq!(seen.borrow().as_slice(), [Some(9), Some(9)]);
        assert_eq!(list.borrow().selected(), Some(9));
        Ok(())
    }

    pub fn enter_activates_the_selected_row() -> AureaResult<()> {
        let mut window = Window::new("rows activate", (500, 300))?;
        let list = rooted(&mut window, RowList::new()?)?;
        let (opened, log) = recorder();
        list.borrow().set_on_activate(log)?;
        list.borrow_mut().add_row(41, row("first", "")?.0)?;
        list.borrow_mut().add_row(42, row("second", "")?.0)?;
        list.borrow_mut().set_selected(Some(42))?;
        let table = appkit::document(list.handle());
        appkit::void_id(table, c"keyDown:", appkit::key(appkit::KEY_RETURN, 0));
        settle(&window);
        assert_eq!(opened.borrow().as_slice(), [42]);
        Ok(())
    }

    pub fn voiceover_reads_a_row_as_its_labels() -> AureaResult<()> {
        let mut window = Window::new("rows voiceover", (500, 300))?;
        let list = rooted(&mut window, RowList::new()?)?;
        let mut stack = Stack::new(Axis::Row)?;
        stack.add(Label::new("ft4232h")?)?;
        stack.add(Spacer::new()?)?;
        stack.add(Label::new("4 channels")?)?;
        list.borrow_mut().add_row(1, stack)?;
        settle(&window);
        let table = appkit::document(list.handle());
        let cell = appkit::id_int_int_bool(table, c"viewAtColumn:row:makeIfNecessary:", 0, 0, true);
        assert_eq!(appkit::accessibility_label(cell), "ft4232h, 4 channels");
        Ok(())
    }

    fn cell(table: Id, row: usize, column: usize) -> String {
        let columns = appkit::id(table, c"tableColumns");
        let column = appkit::id_int(
            columns,
            c"objectAtIndex:",
            isize::try_from(column).unwrap_or(0),
        );
        appkit::string(appkit::id_id_id_int(
            appkit::id(table, c"dataSource"),
            c"tableView:objectValueForTableColumn:row:",
            table,
            column,
            isize::try_from(row).unwrap_or(0),
        ))
    }

    pub fn table_rows_keep_their_ids_and_cells() -> AureaResult<()> {
        let mut window = Window::new("table", (500, 300))?;
        let table = rooted(&mut window, Table::new(["Name", "Bus", "State"])?)?;
        {
            let mut t = table.borrow_mut();
            t.add_row(10, &["ft4232h", "USB", "ready"])?;
            t.add_row(20, &["mcp2221a", "I2C"])?;
            t.insert_row(0, 5, &["ch347", "SPI", "busy"])?;
            assert_eq!(t.rows(), [5, 10, 20]);
            t.set_row(20, &["mcp2221a", "I2C", "한글 ready"])?;
            t.remove_row(10)?;
            assert_eq!(t.rows(), [5, 20]);
        }
        let view = appkit::document(table.handle());
        assert_eq!(appkit::int(view, c"numberOfRows"), 2);
        assert_eq!(cell(view, 0, 0), "ch347");
        assert_eq!(cell(view, 1, 1), "I2C");
        assert_eq!(cell(view, 1, 2), "한글 ready");
        assert_eq!(cell(view, 1, 0), "mcp2221a");
        table.borrow_mut().clear()?;
        assert_eq!(appkit::int(view, c"numberOfRows"), 0);
        Ok(())
    }

    pub fn only_the_users_table_selection_is_reported() -> AureaResult<()> {
        let mut window = Window::new("table select", (500, 300))?;
        let table = rooted(&mut window, Table::new(["Name"])?)?;
        let (seen, log) = recorder();
        table.borrow().set_on_select(log)?;
        let (opened, log) = recorder();
        table.borrow().set_on_activate(log)?;
        for (id, name) in [(7, "a"), (8, "b"), (9, "c")] {
            table.borrow_mut().add_row(id, &[name])?;
        }
        table.borrow_mut().set_selected(Some(8))?;
        table.borrow_mut().remove_row(7)?;
        assert_eq!(table.borrow().selected(), Some(8));
        settle(&window);
        assert!(seen.borrow().is_empty(), "{:?}", seen.borrow());
        let view = appkit::document(table.handle());
        appkit::user_selects(view, 1);
        settle(&window);
        assert_eq!(seen.borrow().as_slice(), [Some(9)]);
        appkit::void_id(view, c"keyDown:", appkit::key(appkit::KEY_RETURN, 0));
        settle(&window);
        assert_eq!(opened.borrow().as_slice(), [9]);
        Ok(())
    }

    /// Types into the editor's text view as the user would.
    fn type_text(editor: &impl Element, text: &str) {
        appkit::void_id(
            appkit::document(editor.handle()),
            c"insertText:",
            appkit::ns_string(text),
        );
    }

    pub fn text_selection_and_replace_work_in_bytes() -> AureaResult<()> {
        let mut window = Window::new("select", (400, 300))?;
        let editor = rooted(&mut window, TextEditor::new()?)?;
        let editor = editor.borrow();
        editor.set_content("a한🙂b\nc")?;
        editor.set_selection(4..8)?;
        assert_eq!(editor.selection()?, 4..8);
        editor.replace_selection("X")?;
        assert_eq!(editor.content()?, "a한Xb\nc");
        assert_eq!(editor.selection()?, 5..5, "cursor after the replacement");
        editor.replace(7..8, "line")?;
        assert_eq!(editor.content()?, "a한Xb\nline");
        assert!(matches!(
            editor.set_selection(2..3),
            Err(AureaError::InvalidTextRange)
        ));
        assert!(matches!(
            editor.replace(5..99, ""),
            Err(AureaError::InvalidTextRange)
        ));
        Ok(())
    }

    pub fn text_edits_undo_and_redo() -> AureaResult<()> {
        let mut window = Window::new("undo", (400, 300))?;
        let editor = rooted(&mut window, TextEditor::new()?)?;
        let editor = editor.borrow();
        editor.set_content("one")?;
        assert!(!editor.can_undo(), "new text starts a new history");
        editor.replace(3..3, " two")?;
        assert!(editor.can_undo());
        editor.undo()?;
        assert_eq!(editor.content()?, "one");
        assert!(editor.can_redo());
        editor.redo()?;
        assert_eq!(editor.content()?, "one two");
        Ok(())
    }

    pub fn only_the_users_edits_are_reported() -> AureaResult<()> {
        let mut window = Window::new("changes", (400, 300))?;
        let editor = rooted(&mut window, TextEditor::new()?)?;
        let (seen, log) = recorder();
        editor.borrow().set_on_change(move |c| log(c.clone()))?;
        editor.borrow().set_content("ab")?;
        editor.borrow().replace(2..2, "c")?;
        assert!(seen.borrow().is_empty());
        let before = editor.borrow().revision();
        editor.borrow().set_selection(3..3)?;
        type_text(&*editor.borrow(), "한");
        let seen = seen.borrow();
        assert_eq!(seen.len(), 1, "{:?}", seen.len());
        assert_eq!(
            (seen[0].range.clone(), seen[0].inserted.as_str()),
            (3..3, "한")
        );
        assert!(seen[0].revision > before);
        Ok(())
    }

    pub fn text_features_switch_at_runtime() -> AureaResult<()> {
        let mut window = Window::new("features", (400, 300))?;
        let editor = rooted(&mut window, TextEditor::new()?)?;
        let editor = editor.borrow();
        assert_eq!(editor.features(), TextFeatures::EDITOR);
        editor.set_content("fixed")?;
        editor.set_features(TextFeatures::EDITOR.read_only(true))?;
        editor.set_selection(5..5)?;
        type_text(&*editor, "!");
        assert_eq!(editor.content()?, "fixed", "typed into a read-only editor");
        editor.set_features(TextFeatures::VIEW)?;
        assert_eq!(editor.features(), TextFeatures::VIEW);
        type_text(&*editor, "!");
        assert_eq!(editor.content()?, "fixed!");
        Ok(())
    }

    pub fn a_scroll_bar_follows_its_policy() -> AureaResult<()> {
        let _window = Window::new("scroll policy", (300, 200))?;
        let mut scroll = ScrollView::new()?.child(Label::new("short")?)?;
        let autohides =
            |scroll: &ScrollView| appkit::boolean(scroll.handle(), c"autohidesScrollers");
        assert!(autohides(&scroll));
        scroll.set_scrollbar(ScrollbarPolicy::Always)?;
        assert!(!autohides(&scroll));
        assert_eq!(
            appkit::int(scroll.handle(), c"scrollerStyle"),
            0,
            "legacy scrollers"
        );
        scroll.set_scrollbar(ScrollbarPolicy::Auto)?;
        assert!(autohides(&scroll));
        Ok(())
    }

    pub fn an_element_takes_an_accessible_name() -> AureaResult<()> {
        let _window = Window::new("names", (300, 200))?;
        let button = Button::new("+")?;
        button.set_accessible_name("New tab")?;
        assert_eq!(appkit::accessibility_label(button.handle()), "New tab");
        let editor = TextEditor::new()?;
        editor.set_accessible_name("Source")?;
        assert_eq!(
            appkit::accessibility_label(appkit::document(editor.handle())),
            "Source"
        );
        let table = Table::new(["Adapter"])?;
        table.set_accessible_name("Adapters")?;
        assert_eq!(
            appkit::accessibility_label(appkit::document(table.handle())),
            "Adapters"
        );
        let rows = RowList::new()?;
        rows.set_accessible_name("Buses")?;
        assert_eq!(
            appkit::accessibility_label(appkit::document(rows.handle())),
            "Buses"
        );
        let sidebar = SidebarList::new()?;
        sidebar.set_accessible_name("Places")?;
        assert_eq!(appkit::accessibility_label(sidebar.handle()), "Places");
        Ok(())
    }

    pub fn voiceover_skips_empty_labels() -> AureaResult<()> {
        let _window = Window::new("spacers", (300, 200))?;
        let element = |view: Id| appkit::boolean(view, c"isAccessibilityElement");
        let spacer = Spacer::new()?;
        assert!(!element(spacer.handle()));
        let mut label = Label::new("")?;
        label.set_text("shown")?;
        assert!(element(label.handle()));
        label.set_text("")?;
        assert!(!element(label.handle()));
        Ok(())
    }

    pub fn a_slider_reads_its_value() -> AureaResult<()> {
        let mut window = Window::new("slider", (300, 200))?;
        let slider = rooted(&mut window, Slider::new(512.0, 16384.0)?)?;
        slider.borrow_mut().set_value(4096.0)?;
        // AppKit exposes a slider to VoiceOver through its cell.
        let value = appkit::id(appkit::id(slider.handle(), c"cell"), c"accessibilityValue");
        let shown = appkit::string(appkit::id(value, c"description"));
        assert_eq!(shown, "4096");
        Ok(())
    }

    pub fn an_oversized_window_fits_the_screen() -> AureaResult<()> {
        let window = Window::new("oversized", (20_000, 20_000))?;
        settle(&window);
        let (w, h): (u32, u32) = window.size().into();
        let (sw, sh) = appkit::visible_size();
        assert!(
            f64::from(w) <= sw && f64::from(h) <= sh,
            "{w}x{h} in {sw}x{sh}"
        );
        Ok(())
    }

    pub fn wrapped_labels_keep_the_window_height() -> AureaResult<()> {
        const LONG: &str = "Permission is hereby granted, free of charge, to any person obtaining a copy \
                            of this software and its documentation files.";
        let mut window = Window::new("labels", (600, 300))?;
        let mut root = Stack::new(Axis::Column)?;
        let mut later = Label::new("short")?;
        later.set_text(LONG)?;
        root.add(later)?;
        for _ in 0..2 {
            root.add(Label::new(LONG)?)?;
        }
        window.set_content(root)?;
        settle(&window);
        assert_eq!(window.size(), (600, 300));
        Ok(())
    }

    pub fn a_styled_text_view_keeps_its_look_when_attached() -> AureaResult<()> {
        let mut window = Window::new("text look", (400, 300))?;
        let view = TextView::new()?
            .read_only(true)?
            .initial_content("light on dark")?;
        let text = appkit::document(view.handle());
        let font = appkit::id_id_float(
            appkit::class(c"NSFont"),
            c"fontWithName:size:",
            appkit::ns_string("Menlo"),
            15.0,
        );
        let color = appkit::id_float4(
            appkit::class(c"NSColor"),
            c"colorWithSRGBRed:green:blue:alpha:",
            0.84,
            0.89,
            0.93,
            1.0,
        );
        appkit::void_id(text, c"setFont:", font);
        appkit::void_id(text, c"setTextColor:", color);
        let mut root = Stack::new(Axis::Column)?;
        root.add_weighted(view, 1.0)?;
        window.set_content(root)?;
        settle(&window);
        let now = appkit::id(text, c"font");
        assert_eq!(appkit::string(appkit::id(now, c"familyName")), "Menlo");
        assert!((appkit::float(now, c"pointSize") - 15.0).abs() < f64::EPSILON);
        assert!(appkit::boolean_id(
            appkit::id(text, c"textColor"),
            c"isEqual:",
            color
        ));
        Ok(())
    }

    pub fn a_window_with_a_filling_canvas_shrinks_both_ways() -> AureaResult<()> {
        use aurea::render::{Canvas, RendererBackend};
        let mut window = Window::new("shrink", (760, 370))?;
        let mut root = Stack::new(Axis::Column)?;
        root.set_padding(0)?;
        root.add(Canvas::new((760, 370), RendererBackend::Cpu)?)?;
        window.set_content(root)?;
        settle(&window);
        window.set_size((400, 200));
        settle(&window);
        assert_eq!(window.size(), (400, 200), "its first size is no floor");
        window.set_size((900, 500));
        settle(&window);
        assert_eq!(window.size(), (900, 500));
        Ok(())
    }

    pub fn weighted_children_share_the_box() -> AureaResult<()> {
        use aurea::render::{Canvas, RendererBackend};
        let size = |view: Id| {
            let (_, _, w, h) = appkit::rect(view, c"frame");
            (w, h)
        };
        // a lone weighted canvas takes the whole window, no band around it
        let mut window = Window::new("weights", (600, 400))?;
        let mut root = Stack::new(Axis::Column)?;
        let canvas = Canvas::new((10, 10), RendererBackend::Cpu)?;
        let lone = canvas.handle();
        root.add_weighted(canvas, 1.0)?;
        window.set_content(root)?;
        settle(&window);
        assert_eq!(size(lone), (600.0, 400.0));

        // weights 1 and 2 split the height 1:2
        let mut root = Stack::new(Axis::Column)?;
        let (one, two) = (
            Canvas::new((10, 10), RendererBackend::Cpu)?,
            Canvas::new((10, 10), RendererBackend::Cpu)?,
        );
        let (a, b) = (one.handle(), two.handle());
        root.add_weighted(one, 1.0)?;
        root.add_weighted(two, 2.0)?;
        window.set_content(root)?;
        let split = || (size(b).1 / size(a).1 - 2.0).abs() < 0.02;
        // AppKit lays the stack's views out in a later pass of its run loop, a few polls in
        for _ in 0..200 {
            if split() {
                break;
            }
            window.poll_events();
        }
        let (ha, hb) = (size(a).1, size(b).1);
        assert!(split(), "{ha} and {hb} are not 1:2");
        assert_eq!((size(a).0, size(b).0), (size(a).0, size(a).0));

        // without weights it stacks from the top
        let mut root = Stack::new(Axis::Column)?;
        let label = Label::new("first")?;
        let first = label.handle();
        root.add(label)?;
        let stack = root.handle();
        window.set_content(root)?;
        let top = || {
            let (_, y, _, h) = appkit::rect(first, c"frame");
            let flipped = appkit::boolean(stack, c"isFlipped");
            if flipped { y } else { size(stack).1 - (y + h) }
        };
        // AppKit lays the stack's views out in a later pass of its run loop, a few polls in
        for _ in 0..200 {
            if top() < 12.0 {
                break;
            }
            window.poll_events();
        }
        assert!(top() < 12.0, "the label sits {} below the top", top());
        Ok(())
    }

    pub fn the_input_method_can_be_kept_out_and_let_back() -> AureaResult<()> {
        let window = Window::new("ime", (300, 200))?;
        settle(&window);
        let content = appkit::id(window.handle() as appkit::Id, c"contentView");
        let has = || !appkit::id(content, c"inputContext").is_null();
        // without ime there is never an input method to let in
        let ime = cfg!(feature = "ime");
        assert_eq!(has(), ime, "on by default");
        window.set_ime_allowed(false)?;
        assert!(!has(), "kept out");
        window.set_ime_allowed(true)?;
        assert_eq!(has(), ime, "let back");
        Ok(())
    }

    pub fn typing_reaches_a_window_without_an_input_method() -> AureaResult<()> {
        use aurea::WindowEvent;
        let window = Window::new("typing", (300, 200))?;
        window.show();
        let heard = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&heard);
        window.on_event(move |event| match event {
            WindowEvent::TextInput { text } => sink.borrow_mut().push(format!("text {text}")),
            WindowEvent::ImePreedit { text, .. } if !text.is_empty() => {
                sink.borrow_mut().push(format!("composing {text}"));
            }
            _ => {}
        });
        window.set_ime_allowed(false)?;
        settle(&window);
        let content = appkit::id(window.handle(), c"contentView");
        // the A key types what the selected layout gives it: "ㅁ" under 2-Set Korean
        let own = appkit::string(appkit::id(appkit::key(appkit::KEY_A, 0), c"characters"));
        for flags in [0, appkit::COMMAND, appkit::CONTROL] {
            appkit::void_id(content, c"keyDown:", appkit::key(appkit::KEY_A, flags));
            settle(&window);
        }
        // without text-input typing simply does not arrive
        let typed = if cfg!(feature = "text-input") {
            vec![format!("text {own}")]
        } else {
            Vec::new()
        };
        assert_eq!(*heard.borrow(), typed, "shortcuts type nothing");
        Ok(())
    }

    /// Every title, label and text value under `element` in the accessibility tree.
    #[cfg(feature = "accessibility")]
    fn spoken(element: Id, out: &mut Vec<String>) {
        let ns_string = appkit::class(c"NSString");
        for selector in [
            c"accessibilityTitle",
            c"accessibilityLabel",
            c"accessibilityValue",
        ] {
            let text = appkit::id(element, selector);
            if !text.is_null() && appkit::boolean_id(text, c"isKindOfClass:", ns_string) {
                let text = appkit::string(text);
                if !text.is_empty() {
                    out.push(text);
                }
            }
        }
        let children = appkit::id(element, c"accessibilityChildren");
        if children.is_null() {
            return;
        }
        for i in 0..appkit::int(children, c"count") {
            spoken(appkit::id_int(children, c"objectAtIndex:", i), out);
        }
    }

    pub fn a_canvas_dialog_is_all_voiceover_reads() -> AureaResult<()> {
        #[cfg(feature = "accessibility")]
        {
            use aurea::render::{Canvas, DrawingContext, Rect, RendererBackend};
            use aurea::ui::{Button, Dialog, Theme, UiState};
            let mut window = Window::new("dialog", (500, 360))?;
            let canvas = Canvas::new((500, 360), RendererBackend::Cpu)?;
            let state = Rc::new(RefCell::new(UiState::<u32>::new()));
            state
                .borrow_mut()
                .enable_accessibility(&canvas, "Dialog test")?;
            let drawn = Rc::clone(&state);
            canvas.set_draw_callback(move |ctx: &mut dyn DrawingContext| {
                let mut state = drawn.borrow_mut();
                let theme = Theme::light();
                let mut ui = state.frame(ctx, &theme);
                Button::new("Behind").show(&mut ui, 1, Rect::new(10.0, 10.0, 100.0, 32.0))?;
                let _answer = Dialog::new("Save changes?")
                    .message("Your edits go away otherwise.")
                    .buttons(&["Discard", "Save"])
                    .show(&mut ui, |button| 10 + u32::try_from(button).unwrap_or(0))?;
                Ok(())
            })?;
            let view = canvas.handle();
            let mut root = Stack::new(Axis::Column)?;
            root.add_weighted(canvas.clone(), 1.0)?;
            window.set_content(root)?;
            window.show();
            // asking for the children turns the tree on; it comes with the next frames
            let mut heard = Vec::new();
            for _ in 0..10 {
                appkit::id(view, c"accessibilityChildren");
                window.poll_events();
                window.process_frames()?;
                heard.clear();
                spoken(view, &mut heard);
                if heard.iter().any(|t| t == "Discard") {
                    break;
                }
            }
            for want in [
                "Save changes?",
                "Your edits go away otherwise.",
                "Discard",
                "Save",
            ] {
                assert!(
                    heard.iter().any(|t| t == want),
                    "{want} missing from {heard:?}"
                );
            }
            assert!(
                !heard.iter().any(|t| t == "Behind"),
                "behind the card: {heard:?}"
            );
        }
        Ok(())
    }

    pub fn the_clipboard_round_trips_text_and_images() -> AureaResult<()> {
        #[cfg(feature = "clipboard")]
        {
            use aurea::clipboard::{self, ClipboardImage};
            // the person's own clipboard goes back afterwards
            let theirs = clipboard::text()?;
            let check = || -> AureaResult<()> {
                clipboard::set_text("aurea 클립보드 ✓")?;
                assert_eq!(clipboard::text()?.as_deref(), Some("aurea 클립보드 ✓"));
                clipboard::clear()?;
                assert_eq!(clipboard::text()?, None);
                let image = ClipboardImage::new((2, 1), vec![255, 0, 0, 255, 0, 0, 255, 255]);
                clipboard::set_image(&image, &[])?;
                let back = clipboard::image(1 << 20)?.expect("an image");
                assert_eq!((back.width, back.height, back.rgba), (2, 1, image.rgba));
                Ok(())
            };
            let result = check();
            match theirs {
                Some(text) => clipboard::set_text(&text)?,
                None => clipboard::clear()?,
            }
            result?;
        }
        Ok(())
    }

    pub fn a_sheet_attaches_to_its_parent_until_it_goes() -> AureaResult<()> {
        let parent = Window::new("parent", (500, 400))?;
        parent.show();
        settle(&parent);
        let sheet = Window::sheet(&parent, "sheet", (300, 160))?;
        animate(&parent, 600);
        let owner = parent.handle();
        let attached = || appkit::id(owner, c"attachedSheet");
        assert_eq!(attached(), sheet.handle(), "attached to its parent");
        assert_eq!(appkit::id(sheet.handle(), c"sheetParent"), owner);
        sheet.hide();
        animate(&parent, 600);
        assert!(attached().is_null(), "hiding ends the sheet");
        sheet.show();
        animate(&parent, 600);
        assert_eq!(attached(), sheet.handle(), "shown again on the same parent");
        drop(sheet);
        animate(&parent, 600);
        assert!(attached().is_null(), "gone with the sheet");
        Ok(())
    }

    pub fn focus_brings_a_minimized_window_back_in_front() -> AureaResult<()> {
        use std::ptr::null_mut;
        let behind = Window::new("behind", (300, 200))?;
        let front = Window::new("front", (300, 200))?;
        front.show();
        behind.show();
        settle(&behind);
        appkit::void_id(front.handle(), c"miniaturize:", null_mut());
        animate(&front, 800);
        assert!(appkit::boolean(front.handle(), c"isMiniaturized"));
        front.focus();
        animate(&front, 800);
        assert!(
            !appkit::boolean(front.handle(), c"isMiniaturized"),
            "restored"
        );
        let app = appkit::id(appkit::class(c"NSApplication"), c"sharedApplication");
        let first = appkit::id(appkit::id(app, c"orderedWindows"), c"firstObject");
        assert_eq!(first, front.handle(), "in front of the others");
        Ok(())
    }

    pub fn an_inserted_menu_row_lands_at_its_index() -> AureaResult<()> {
        let mut window = Window::new("insert", (300, 200))?;
        let bar = window.create_menu_bar()?;
        let mut recent = bar.add_submenu("Recent")?;
        recent.add_item("first", || {})?;
        recent.add_separator()?;
        recent.add_item("last", || {})?;
        recent.insert_item(1, "inserted", || {})?;
        recent.insert_item(99, "past the end", || {})?;
        settle(&window);
        let app = appkit::id(appkit::class(c"NSApplication"), c"sharedApplication");
        let main = appkit::id(app, c"mainMenu");
        let item = appkit::id_id(main, c"itemWithTitle:", appkit::ns_string("Recent"));
        let menu = appkit::id(item, c"submenu");
        let rows: Vec<String> = (0..appkit::int(menu, c"numberOfItems"))
            .map(|i| {
                appkit::string(appkit::id(
                    appkit::id_int(menu, c"itemAtIndex:", i),
                    c"title",
                ))
            })
            .collect();
        assert_eq!(rows, ["first", "inserted", "", "last", "past the end"]);
        Ok(())
    }

    pub fn the_device_reports_this_mac() -> AureaResult<()> {
        let device = device();
        assert!(
            device.total_memory > 1 << 30,
            "{} bytes",
            device.total_memory
        );
        if let Some(used) = device.app_memory {
            assert!(
                used > 0 && used < device.total_memory,
                "{used} of {}",
                device.total_memory
            );
        }
        Ok(())
    }

    pub fn a_press_commits_what_an_input_method_composes() -> AureaResult<()> {
        #[cfg(feature = "ime")]
        {
            use aurea::WindowEvent;
            const NOT_FOUND: usize = isize::MAX as usize;
            for (kind, selector) in [
                (appkit::LEFT_DOWN, c"mouseDown:"),
                (appkit::RIGHT_DOWN, c"rightMouseDown:"),
            ] {
                let window = Window::new("compose", (300, 200))?;
                window.show();
                let heard = Rc::new(RefCell::new(Vec::new()));
                let sink = Rc::clone(&heard);
                window.on_event(move |event| match event {
                    WindowEvent::TextInput { text } => {
                        sink.borrow_mut().push(format!("text {text}"))
                    }
                    WindowEvent::ImePreedit { text, .. } if !text.is_empty() => {
                        sink.borrow_mut().push(format!("composing {text}"));
                    }
                    WindowEvent::MouseButton { pressed: true, .. } => {
                        sink.borrow_mut().push("press".into());
                    }
                    _ => {}
                });
                settle(&window);
                let content = appkit::id(window.handle(), c"contentView");
                // what the Korean input method does with ㅎ before the syllable is finished
                appkit::void_id_range_range(
                    content,
                    c"setMarkedText:selectedRange:replacementRange:",
                    appkit::ns_string("ㅎ"),
                    appkit::Range {
                        location: 1,
                        length: 0,
                    },
                    appkit::Range {
                        location: NOT_FOUND,
                        length: 0,
                    },
                );
                settle(&window);
                appkit::void_id(content, selector, appkit::press(kind));
                settle(&window);
                assert_eq!(
                    heard.borrow().as_slice(),
                    ["composing ㅎ", "text ㅎ", "press"],
                    "{selector:?}"
                );
            }
        }
        Ok(())
    }

    pub fn korean_retyped_in_place_still_composes() -> AureaResult<()> {
        #[cfg(feature = "ime")]
        {
            use appkit::Range;
            use aurea::WindowEvent;
            const NOT_FOUND: usize = isize::MAX as usize;
            let window = Window::new("retype", (300, 200))?;
            window.show();
            let heard = Rc::new(RefCell::new(Vec::new()));
            let sink = Rc::clone(&heard);
            window.on_event(move |event| match event {
                WindowEvent::TextInput { text } => sink.borrow_mut().push(format!("text {text}")),
                WindowEvent::ImePreedit { text, .. } if !text.is_empty() => {
                    sink.borrow_mut().push(format!("composing {text}"));
                }
                WindowEvent::MouseButton { pressed: true, .. } => {
                    sink.borrow_mut().push("press".into());
                }
                _ => {}
            });
            settle(&window);
            let content = appkit::id(window.handle(), c"contentView");
            let insert = |text: &str, location: usize, length: usize| {
                appkit::void_id_range(
                    content,
                    c"insertText:replacementRange:",
                    appkit::ns_string(text),
                    Range { location, length },
                );
                settle(&window);
            };
            // what 2-Set Korean does after an input source switch: type the letter, read it back,
            // retype it in place
            insert("ㄱ", NOT_FOUND, 0);
            let caret = appkit::range(content, c"selectedRange");
            assert_eq!(
                caret,
                Range {
                    location: 1,
                    length: 0
                }
            );
            let mut actual = Range {
                location: 0,
                length: 0,
            };
            let read = appkit::id_range_ptr(
                content,
                c"attributedSubstringForProposedRange:actualRange:",
                Range {
                    location: 0,
                    length: 1,
                },
                &mut actual,
            );
            assert_eq!(appkit::string(appkit::id(read, c"string")), "ㄱ");
            insert("가", 0, 1);
            insert("나", NOT_FOUND, 0);
            appkit::void_id(content, c"mouseDown:", appkit::press(appkit::LEFT_DOWN));
            settle(&window);
            assert_eq!(
                heard.borrow().as_slice(),
                [
                    "composing ㄱ",
                    "composing 가",
                    "text 가",
                    "composing 나",
                    "text 나",
                    "press"
                ]
            );
        }
        Ok(())
    }

    pub fn radios_and_ticks_keep_their_size_in_a_stack() -> AureaResult<()> {
        let mut window = Window::new("radios", (420, 340))?;
        let mut root = Stack::new(Axis::Column)?;
        let group = RadioGroup::new(["Low", "Medium", "High"])?;
        let radios = appkit::id(group.handle(), c"arrangedSubviews");
        root.add(group)?;
        let tick = Checkbox::new("Share usage data")?;
        let tick_view = tick.handle();
        root.add(tick)?;
        window.set_content(root)?;
        settle(&window);
        // the stack has room to spare: none of it may go to stretching a radio or a tick
        let views = (0..3)
            .map(|i| appkit::id_int(radios, c"objectAtIndex:", i))
            .chain([tick_view]);
        for view in views {
            let (_, _, _, height) = appkit::rect(view, c"frame");
            let label = appkit::string(appkit::id(view, c"title"));
            assert!(
                height < 30.0,
                "{label} is {height} tall: stretched or wrapped"
            );
        }
        Ok(())
    }

    // The window checks the Windows and Linux unit tests make, under the same names.

    pub fn ownership_survives_repetition() -> AureaResult<()> {
        let mut window = Window::new("stress", (300, 200))?;
        for round in 0..200 {
            drop(Label::new("loose")?);
            let mut stack = Stack::new(Axis::Column)?;
            stack.add(Button::new("adopted")?)?;
            stack.add(Label::new("also adopted")?)?;
            drop(stack);
            let mut outer = Stack::new(Axis::Column)?;
            let mut inner = Stack::new(Axis::Row)?;
            inner.add(Label::new("deep")?)?;
            outer.add(inner)?;
            drop(outer);
            let mut content = Stack::new(Axis::Column)?;
            content.add(Label::new(&format!("round {round}"))?)?;
            window.set_content(content)?;
        }
        window.set_title("done")?;
        Ok(())
    }

    pub fn images_report_their_upright_size() -> AureaResult<()> {
        use aurea::elements::ImageView;
        const PNG_3X2: &[u8] = &[
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 3, 0, 0, 0, 2,
            8, 2, 0, 0, 0, 18, 22, 241, 77, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 96, 192, 4,
            0, 0, 20, 0, 1, 238, 90, 105, 9, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
        ];
        const JPEG_4X2_TURNED: &[u8] = &[
            255, 216, 255, 224, 0, 16, 74, 70, 73, 70, 0, 1, 1, 0, 0, 1, 0, 1, 0, 0, 255, 225, 0,
            34, 69, 120, 105, 102, 0, 0, 77, 77, 0, 42, 0, 0, 0, 8, 0, 1, 1, 18, 0, 3, 0, 0, 0, 1,
            0, 6, 0, 0, 0, 0, 0, 0, 255, 219, 0, 67, 0, 16, 11, 12, 14, 12, 10, 16, 14, 13, 14, 18,
            17, 16, 19, 24, 40, 26, 24, 22, 22, 24, 49, 35, 37, 29, 40, 58, 51, 61, 60, 57, 51, 56,
            55, 64, 72, 92, 78, 64, 68, 87, 69, 55, 56, 80, 109, 81, 87, 95, 98, 103, 104, 103, 62,
            77, 113, 121, 112, 100, 120, 92, 101, 103, 99, 255, 219, 0, 67, 1, 17, 18, 18, 24, 21,
            24, 47, 26, 26, 47, 99, 66, 56, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
            99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
            99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 255, 192, 0, 17, 8,
            0, 2, 0, 4, 3, 1, 34, 0, 2, 17, 1, 3, 17, 1, 255, 196, 0, 21, 0, 1, 1, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5, 255, 196, 0, 20, 16, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 255, 196, 0, 21, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 4, 6, 255, 196, 0, 20, 17, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255,
            218, 0, 12, 3, 1, 0, 2, 17, 3, 17, 0, 63, 0, 142, 0, 42, 135, 255, 217,
        ];
        let _window = Window::new("image", (200, 100))?;
        let mut view = ImageView::new()?;
        assert_eq!(view.image_size(), None);
        view.load_from_data(PNG_3X2)?;
        assert_eq!(view.image_size(), Some(Size::new(3, 2)));
        view.load_from_data(JPEG_4X2_TURNED)?;
        assert_eq!(view.image_size(), Some(Size::new(2, 4)));
        assert!(view.load_from_data(b"not an image").is_err());
        assert_eq!(view.image_size(), Some(Size::new(2, 4)));
        Ok(())
    }

    pub fn one_radio_is_picked_at_a_time() -> AureaResult<()> {
        let _window = Window::new("radios", (200, 100))?;
        let mut group = RadioGroup::new(["Low", "Mid", "High"])?;
        assert_eq!(group.selected(), Some(0));
        group.set_selected(1)?;
        assert_eq!(group.selected(), Some(1));
        group.set_selected(2)?;
        assert_eq!(group.selected(), Some(2));
        assert!(group.set_selected(9).is_err());
        assert_eq!(group.selected(), Some(2));
        Ok(())
    }

    pub fn selecting_a_radio_stays_quiet() -> AureaResult<()> {
        let _window = Window::new("radios", (200, 100))?;
        let heard = Rc::new(RefCell::new(Vec::new()));
        let mut group = RadioGroup::new(["Low", "Mid"])?;
        let sink = Rc::clone(&heard);
        group.set_on_change(move |i| sink.borrow_mut().push(i))?;
        group.set_selected(1)?;
        assert!(heard.borrow().is_empty());
        Ok(())
    }

    pub fn a_nan_value_leaves_the_slider_where_it_was() -> AureaResult<()> {
        let _window = Window::new("slider", (200, 100))?;
        let mut slider = Slider::new(0.0, 10.0)?;
        assert_eq!(slider.value(), 0.0);
        slider.set_value(4.0)?;
        assert!(slider.set_value(f64::NAN).is_err());
        assert!((slider.value() - 4.0).abs() < 0.01);
        slider.set_value(99.0)?;
        assert_eq!(slider.value(), 10.0);
        Ok(())
    }

    pub fn a_spin_box_stays_in_range_and_quiet() -> AureaResult<()> {
        use aurea::elements::SpinBox;
        let _window = Window::new("spin", (200, 100))?;
        let heard = Rc::new(RefCell::new(0));
        let sink = Rc::clone(&heard);
        let mut spin = SpinBox::new(0.0, 10.0, 0.5)?.on_change(move |_| *sink.borrow_mut() += 1)?;
        assert_eq!(spin.value(), 0.0);
        spin.set_value(2.5)?;
        assert_eq!(spin.value(), 2.5);
        spin.set_value(99.0)?;
        assert_eq!(spin.value(), 10.0);
        spin.set_value(-5.0)?;
        assert_eq!(spin.value(), 0.0);
        assert_eq!(*heard.borrow(), 0, "set_value is not the user's change");
        Ok(())
    }

    pub fn a_split_view_takes_ownership_of_what_it_is_given() -> AureaResult<()> {
        use aurea::elements::SplitView;
        let _window = Window::new("split ownership", (300, 200))?;
        let mut split = SplitView::new(Axis::Row)?;
        split.add(Label::new("left")?)?;
        split.add(Label::new("right")?)?;
        assert!(
            split.add(Label::new("third")?).is_err(),
            "two panes, as on every platform"
        );
        split.set_divider_position(0, 120.0)?;
        assert!(split.set_divider_position(1, 120.0).is_err());
        assert!(split.set_divider_position(0, -1.0).is_err());
        assert!(split.set_divider_position(0, f32::NAN).is_err());
        assert!(split.set_divider_position(0, f32::INFINITY).is_err());
        drop(split);
        Ok(())
    }

    pub fn text_fields_search_tooltip_and_password() -> AureaResult<()> {
        use aurea::elements::TextField;
        let secret = |field: &TextField| {
            let cell = appkit::id(field.handle(), c"cell");
            appkit::boolean_id(
                cell,
                c"isKindOfClass:",
                appkit::class(c"NSSecureTextFieldCell"),
            )
        };
        let _window = Window::new("text fields", (200, 100))?;
        let field = TextField::new()?;
        assert_eq!(field.content()?, "");
        field.set_tooltip("What goes here")?;
        field.set_tooltip("Something else")?;
        field.set_tooltip("")?;
        let search = TextField::search()?;
        search.set_placeholder("Find")?;
        search.set_content("layer")?;
        assert_eq!(search.content()?, "layer");
        let password = TextField::new()?.initial_content("hunter2")?;
        password.set_password(true)?;
        assert!(secret(&password));
        assert_eq!(password.content()?, "hunter2");
        password.set_password(false)?;
        assert!(!secret(&password));
        assert_eq!(password.content()?, "hunter2");
        Ok(())
    }

    pub fn clearing_a_parent_invalidates_descendants_and_releases_callbacks() -> AureaResult<()> {
        use aurea::menu::{MenuShortcut, ShortcutKey};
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
                MenuShortcut::new(ShortcutKey::Char('L')).primary(),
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

    pub fn canvases_draw_retained_immediate_and_per_frame() -> AureaResult<()> {
        use aurea::render::FrameScheduler;
        use aurea::render::{
            Canvas, Color, DrawingContext, Paint, PaintStyle, Rect, RendererBackend,
        };
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        const BG: Color = Color {
            r: 240,
            g: 240,
            b: 240,
            a: 255,
        };
        let square = |ctx: &mut dyn DrawingContext| {
            let fill = Paint::new()
                .color(Color::rgb(100, 150, 200))
                .style(PaintStyle::Fill);
            ctx.draw_rect(Rect::new(10.0, 10.0, 100.0, 100.0), &fill)
        };
        let drawn = |canvas: &Canvas| {
            let bg = 0xFF00_0000 | (240 << 16) | (240 << 8) | 240;
            canvas
                .with_frame_pixels(|pixels, _, _| pixels.iter().filter(|&&p| p != bg).count())
                .unwrap_or(0)
        };
        let shown = |title: &str| -> AureaResult<(Window, Canvas)> {
            let mut window = Window::new(title, (400, 300))?;
            let canvas = Canvas::new((400, 300), RendererBackend::Cpu)?;
            canvas.set_background_color(BG);
            let mut layout = Stack::new(Axis::Column)?;
            layout.add(canvas.clone())?;
            window.set_content(layout)?;
            window.show();
            Ok((window, canvas))
        };
        let frames = |window: &Window, n: usize| -> AureaResult<()> {
            for _ in 0..n {
                window.poll_events();
                window.process_frames()?;
            }
            Ok(())
        };

        // retained, through the layout's resize, capturing its own canvas
        let (window, canvas) = shown("retained")?;
        let ran = Rc::new(RefCell::new(0));
        let (count, own) = (Rc::clone(&ran), canvas.clone());
        canvas.set_draw_callback(move |ctx| {
            *count.borrow_mut() += 1;
            let w = own.size().width;
            square(ctx)?;
            ctx.draw_rect(
                Rect::new(0.0, 0.0, w as f32 / 4.0, 4.0),
                &Paint::new().color(Color::rgb(200, 120, 60)),
            )
        })?;
        frames(&window, 3)?;
        assert!(*ran.borrow() > 0, "the callback never ran");
        assert!(drawn(&canvas) > 1000, "retained canvas went blank");
        drop((window, canvas));

        // immediate, kept through invalidate_all
        let (window, mut canvas) = shown("immediate")?;
        frames(&window, 20)?;
        canvas.draw(square)?;
        let before = drawn(&canvas);
        assert!(before > 1000, "immediate draw produced nothing");
        canvas.invalidate_all();
        frames(&window, 3)?;
        assert_eq!(
            drawn(&canvas),
            before,
            "invalidate_all wiped an immediate canvas"
        );
        drop((window, canvas));

        // a ticker redraws each frame, and stops when it says so
        let (window, canvas) = shown("on_frame")?;
        frames(&window, 20)?;
        let draws = Rc::new(RefCell::new(0));
        let counted = Rc::clone(&draws);
        canvas.set_draw_callback(move |ctx| {
            *counted.borrow_mut() += 1;
            let n = *counted.borrow() % 40;
            let fill = Paint::new()
                .color(Color::rgb(100, 150, 200))
                .style(PaintStyle::Fill);
            ctx.draw_rect(Rect::new(n as f32, 10.0, 20.0, 20.0), &fill)
        })?;
        let ticks = Arc::new(AtomicUsize::new(0));
        let tick = Arc::clone(&ticks);
        let ticker = canvas.on_frame(move |_| {
            tick.fetch_add(1, Ordering::Relaxed);
            true
        });
        let once = Arc::new(AtomicUsize::new(0));
        let one = Arc::clone(&once);
        canvas.on_frame(move |_| {
            one.fetch_add(1, Ordering::Relaxed);
            false
        });
        frames(&window, 4)?;
        FrameScheduler::unregister_ticker(ticker);
        assert!(
            ticks.load(Ordering::Relaxed) >= 3,
            "the ticker should run each frame"
        );
        assert!(
            *draws.borrow() >= 3,
            "the canvas redrew {} time(s)",
            draws.borrow()
        );
        assert_eq!(
            once.load(Ordering::Relaxed),
            1,
            "a ticker that says stop runs once"
        );
        drop((window, canvas));

        // clones share one native element, freed once
        for _ in 0..100 {
            let canvas = Canvas::new((64, 64), RendererBackend::Cpu)?;
            assert!(!canvas.handle().is_null());
            let (a, b) = (canvas.clone(), canvas.clone());
            drop((canvas, a, b));
        }
        Ok(())
    }

    pub fn custom_cursors_replace_and_validate_pixels() -> AureaResult<()> {
        let window = Window::new("cursor lifecycle", (80, 80))?;
        let image = Image::new((16, 16), [255, 0, 0, 128].repeat(256));
        assert!(window.set_cursor_image(&image, (16, 0)).is_err());
        assert!(
            window
                .set_cursor_image(&Image::new((16, 16), vec![0; 4]), (0, 0))
                .is_err()
        );
        for _ in 0..300 {
            window.set_cursor_image(&image, (8, 8))?;
            window.set_cursor_image(&image, (0, 0))?;
            window.set_cursor(CursorIcon::ResizeNwSe)?;
            window.set_cursor(CursorIcon::ResizeNeSw)?;
        }
        window.set_cursor_image(&image, (8, 8))?;
        drop(window);
        Ok(())
    }

    pub fn replacing_window_content_destroys_the_old_content() -> AureaResult<()> {
        let mut window = Window::new("replace", (300, 200))?;
        let first = Label::new("first")?;
        let first_handle = first.handle();
        window.set_content(first)?;
        let second = Label::new("second")?;
        assert_ne!(first_handle, second.handle());
        window.set_content(second)?;
        window.set_title("replaced")?;
        Ok(())
    }

    /// Pumps events for `ms` so a zoom or full-screen change can finish.
    fn animate(window: &Window, ms: u64) {
        use std::thread::sleep;
        use std::time::Duration;
        for _ in 0..ms / 25 {
            settle(window);
            sleep(Duration::from_millis(25));
        }
    }

    fn placed(width: i32, height: i32) -> WindowPlacement {
        WindowPlacement::new((120, 120), (width, height))
    }

    pub fn zooming_keeps_the_placed_rect() -> AureaResult<()> {
        use std::ptr::null_mut;
        let window = Window::new("zoom", (700, 500))?;
        window.show();
        let ns_window = window.handle();
        assert!(appkit::boolean_id(
            ns_window,
            c"isKindOfClass:",
            appkit::class(c"NSWindow")
        ));
        window.set_placement(&placed(700, 500))?;
        settle(&window);
        let before = window.placement()?;
        assert!(!before.maximized);
        // the green button
        appkit::void_id(ns_window, c"zoom:", null_mut());
        animate(&window, 500);
        let zoomed = window.placement()?;
        assert!(zoomed.maximized, "zoomed reads as maximized");
        assert_eq!(
            (zoomed.x, zoomed.y, zoomed.width, zoomed.height),
            (before.x, before.y, before.width, before.height),
            "while zoomed, placement is the rect it goes back to"
        );
        appkit::void_id(ns_window, c"zoom:", null_mut());
        animate(&window, 500);
        let back = window.placement()?;
        assert!(!back.maximized);
        assert_eq!((back.width, back.height), (700, 500));
        Ok(())
    }

    pub fn a_zoomed_placement_reopens_zoomed() -> AureaResult<()> {
        let window = Window::new("zoom again", (300, 200))?;
        window.show();
        window.set_placement(&placed(700, 500).maximized(true))?;
        animate(&window, 500);
        let reopened = window.placement()?;
        assert!(reopened.maximized, "opens zoomed");
        assert_eq!((reopened.width, reopened.height), (700, 500));
        // a plain placement while zoomed unzooms to the new rect
        window.set_placement(&placed(640, 420))?;
        animate(&window, 500);
        let moved = window.placement()?;
        assert!(!moved.maximized);
        assert_eq!((moved.width, moved.height), (640, 420));
        Ok(())
    }

    pub fn full_screen_keeps_the_placed_rect() -> AureaResult<()> {
        use std::ptr::null_mut;
        const FULL_SCREEN: isize = 1 << 14;
        let window = Window::new("full screen", (300, 200))?;
        window.show();
        window.set_placement(&placed(640, 420))?;
        settle(&window);
        let ns_window = window.handle();
        // the mask flips as the transition starts, and a toggle during it is dropped
        let toggle = |full: bool| {
            appkit::void_id(ns_window, c"toggleFullScreen:", null_mut());
            for _ in 0..120 {
                animate(&window, 50);
                if (appkit::int(ns_window, c"styleMask") & FULL_SCREEN != 0) == full {
                    animate(&window, 1500);
                    return true;
                }
            }
            false
        };
        assert!(toggle(true), "full screen did not start");
        let full = window.placement()?;
        assert_eq!(
            (full.width, full.height),
            (640, 420),
            "full screen keeps the rect"
        );
        assert!(!full.maximized, "it was not zoomed before");
        assert!(toggle(false), "full screen did not end");
        let left = window.placement()?;
        assert_eq!((left.width, left.height), (640, 420), "leaving restores it");
        assert!(!left.maximized);
        Ok(())
    }

    /// Pumps until `FullscreenChanged(full)` comes; false after 10 seconds.
    fn hears_fullscreen(window: &Window, full: bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let events = window.poll_events();
            if events
                .iter()
                .any(|e| matches!(e, WindowEvent::FullscreenChanged(now) if *now == full))
            {
                return true;
            }
            sleep(Duration::from_millis(25));
        }
        false
    }

    /// The macOS side of the library's fullscreen test, which libtest runs off the main thread.
    pub fn fullscreen_fills_the_screen_and_leaving_restores_it() -> AureaResult<()> {
        let window = Window::new("fullscreen", (420, 300))?;
        window.show();
        settle(&window);
        let before = window.size();
        assert!(!window.is_fullscreen());
        let told = |full: bool| hears_fullscreen(&window, full);

        window.set_fullscreen(true)?;
        assert!(told(true), "no FullscreenChanged(true)");
        assert!(window.is_fullscreen());
        let monitor = window.monitor().expect("the window is on a monitor");
        let (width, height): (u32, u32) = window.size().into();
        assert_eq!(i64::from(width), i64::from(monitor.rect.width));
        // a screen with a camera housing keeps a strip above a full screen window
        let short = i64::from(monitor.rect.height) - i64::from(height);
        assert!(
            (0..=80).contains(&short),
            "{height} high on {:?}",
            monitor.rect
        );
        window.set_fullscreen(false)?;
        assert!(told(false), "no FullscreenChanged(false)");
        assert!(!window.is_fullscreen());
        animate(&window, 500);
        assert_eq!(window.size(), before);
        Ok(())
    }

    /// A leave asked while the window is still going in is met when it is in.
    pub fn an_early_leave_of_fullscreen_is_met() -> AureaResult<()> {
        let window = Window::new("early leave", (420, 300))?;
        window.show();
        settle(&window);
        window.set_fullscreen(true)?;
        animate(&window, 100);
        window.set_fullscreen(false)?;
        assert!(
            hears_fullscreen(&window, false),
            "the early leave was dropped"
        );
        assert!(!window.is_fullscreen());
        Ok(())
    }

    pub fn a_window_keeps_its_minimum_size() -> AureaResult<()> {
        let window = Window::new("min size", (400, 300))?;
        window.set_min_size((501, 351))?;
        settle(&window);
        assert_eq!(window.size(), (501, 351));
        window.set_size((100, 100));
        settle(&window);
        assert_eq!(window.size(), (501, 351));
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn main() {
    use aurea::AureaResult;
    use std::env;
    use std::panic::catch_unwind;
    use std::process::exit;

    type Check = fn() -> AureaResult<()>;

    macro_rules! checks {
        ($($name:ident),* $(,)?) => {
            &[$((stringify!($name), checks::$name as Check)),*]
        };
    }

    let args: Vec<String> = env::args().skip(1).collect();
    let run_ignored = args
        .iter()
        .any(|a| a == "--ignored" || a == "--include-ignored");
    let filter = args.iter().find(|a| !a.starts_with('-'));
    let tests: &[(&str, Check)] = checks![
        rows_keep_their_ids_and_elements,
        bad_rows_are_refused,
        only_the_users_row_selection_is_reported,
        enter_activates_the_selected_row,
        voiceover_reads_a_row_as_its_labels,
        table_rows_keep_their_ids_and_cells,
        only_the_users_table_selection_is_reported,
        text_selection_and_replace_work_in_bytes,
        text_edits_undo_and_redo,
        only_the_users_edits_are_reported,
        text_features_switch_at_runtime,
        a_scroll_bar_follows_its_policy,
        an_element_takes_an_accessible_name,
        voiceover_skips_empty_labels,
        a_slider_reads_its_value,
        an_oversized_window_fits_the_screen,
        wrapped_labels_keep_the_window_height,
        radios_and_ticks_keep_their_size_in_a_stack,
        ownership_survives_repetition,
        images_report_their_upright_size,
        one_radio_is_picked_at_a_time,
        selecting_a_radio_stays_quiet,
        a_nan_value_leaves_the_slider_where_it_was,
        a_spin_box_stays_in_range_and_quiet,
        a_split_view_takes_ownership_of_what_it_is_given,
        text_fields_search_tooltip_and_password,
        clearing_a_parent_invalidates_descendants_and_releases_callbacks,
        canvases_draw_retained_immediate_and_per_frame,
        custom_cursors_replace_and_validate_pixels,
        replacing_window_content_destroys_the_old_content,
        zooming_keeps_the_placed_rect,
        a_zoomed_placement_reopens_zoomed,
        full_screen_keeps_the_placed_rect,
        weighted_children_share_the_box,
        typing_reaches_a_window_without_an_input_method,
        a_canvas_dialog_is_all_voiceover_reads,
        the_clipboard_round_trips_text_and_images,
        a_sheet_attaches_to_its_parent_until_it_goes,
        focus_brings_a_minimized_window_back_in_front,
        an_inserted_menu_row_lands_at_its_index,
        the_device_reports_this_mac,
        a_press_commits_what_an_input_method_composes,
        korean_retyped_in_place_still_composes,
        a_window_keeps_its_minimum_size,
        fullscreen_fills_the_screen_and_leaving_restores_it,
        an_early_leave_of_fullscreen_is_met,
        a_styled_text_view_keeps_its_look_when_attached,
        a_window_with_a_filling_canvas_shrinks_both_ways,
        the_input_method_can_be_kept_out_and_let_back,
    ];
    let mut failed = Vec::new();
    for (name, test) in tests {
        if filter.is_some_and(|f| !name.contains(f.as_str())) {
            continue;
        }
        if !run_ignored {
            println!("test {name} ... ignored");
            continue;
        }
        let outcome = catch_unwind(test);
        match outcome {
            Ok(Ok(())) => println!("test {name} ... ok"),
            Ok(Err(error)) => {
                println!("test {name} ... FAILED: {error:?}");
                failed.push(*name);
            }
            Err(_) => {
                println!("test {name} ... FAILED");
                failed.push(*name);
            }
        }
    }
    if !failed.is_empty() {
        println!("failures: {failed:?}");
        exit(1);
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {}
