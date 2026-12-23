//! Native controls, and what they share: reading their text, watching their changes, indices,
//! handlers and the spacer a stack adds. Only with `widgets`.

use std::cell::RefCell;
use std::ffi::CStr;
use std::os::raw::{c_int, c_void};
use std::rc::Rc;

use crate::elements::native::{self, CallbackWatch};
use crate::elements::{Container, NativeElement, Stack};
use crate::ffi::{
    ng_platform_element_set_change_id, ng_platform_free_text_content, ng_platform_get_text_content,
};
use crate::{AureaError, AureaResult};

mod button;
mod checkbox;
mod combo_box;
mod image_view;
mod label;
mod progress_bar;
mod radio_group;
mod row_list;
mod scroll_view;
mod sidebar_list;
mod slider;
mod spacer;
mod spin_box;
mod split_view;
mod tab_bar;
mod table;
mod text;

pub use button::Button;
pub use checkbox::Checkbox;
pub use combo_box::ComboBox;
pub use image_view::{ImageScaling, ImageView};
pub use label::{Label, TextStyle};
pub use progress_bar::ProgressBar;
pub use radio_group::RadioGroup;
pub use row_list::RowList;
pub use scroll_view::{ScrollView, ScrollbarPolicy};
pub use sidebar_list::SidebarList;
pub use slider::Slider;
pub use spacer::Spacer;
pub use spin_box::SpinBox;
pub use split_view::SplitView;
pub use tab_bar::TabBar;
pub use table::Table;
pub use text::{TextChange, TextControl, TextEditor, TextFeatures, TextField, TextView};

/// A callback the app can replace while the control is live.
type Handler<T> = Rc<RefCell<Option<Rc<dyn Fn(T)>>>>;

fn put<T>(handler: &Handler<T>, f: impl Fn(T) + 'static) {
    let old = handler.borrow_mut().replace(Rc::new(f));
    drop(old); // after the borrow ends: what it held may reach the handler again
}

fn call<T>(handler: &Handler<T>, value: T) {
    let current = handler.borrow().clone();
    if let Some(handler) = current {
        handler(value);
    }
}

/// `index` as the native calls take it.
fn c_index(index: usize) -> AureaResult<c_int> {
    c_int::try_from(index).map_err(|_| AureaError::ElementOperationFailed)
}

/// What a native call reports as selected; the negative "nothing" is `None`.
fn picked(index: c_int) -> Option<usize> {
    usize::try_from(index).ok()
}

pub(crate) fn read_text(handle: *mut c_void) -> AureaResult<String> {
    let ptr = unsafe { ng_platform_get_text_content(handle) };
    if ptr.is_null() {
        return Err(AureaError::ElementOperationFailed);
    }
    let text = unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .map(str::to_owned)
        .map_err(|_| AureaError::ElementOperationFailed);
    unsafe { ng_platform_free_text_content(ptr) };
    text
}

impl NativeElement {
    pub(crate) fn watch_change(
        &self,
        on_change: impl Fn() + 'static,
    ) -> AureaResult<CallbackWatch> {
        Self::watch_change_of(self.handle(), on_change)
    }

    /// [`Self::watch_change`] for a handle a container took over.
    pub(crate) fn watch_change_of(
        handle: *mut c_void,
        on_change: impl Fn() + 'static,
    ) -> AureaResult<CallbackWatch> {
        native::watch(handle, on_change, ng_platform_element_set_change_id)
    }
}

impl Stack {
    /// Adds a [`Spacer`] that grows by `weight`.
    ///
    /// ```rust,no_run
    /// # fn f() -> aurea::AureaResult<()> {
    /// use aurea::elements::{Axis, Button, Container, Stack};
    ///
    /// let mut row = Stack::new(Axis::Row)?;
    /// row.add_spacer(1.0)?;
    /// row.add(Button::new("OK")?)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn add_spacer(&mut self, weight: f32) -> AureaResult<()> {
        self.add_weighted(Spacer::new()?, weight)
    }
}

#[cfg(all(
    test,
    feature = "widgets",
    any(target_os = "linux", target_os = "windows")
))]
pub(in crate::elements::widgets) mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    pub(in crate::elements::widgets) const TEXT: &str = "연결 · 日本語 🙂 …";

    pub(in crate::elements::widgets) fn recorder<T: 'static>()
    -> (Rc<RefCell<Vec<T>>>, impl Fn(T) + 'static) {
        let got = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&got);
        (got, move |v| seen.borrow_mut().push(v))
    }

    /// A 24-bit BMP filled with the `bgr` colour.
    pub(in crate::elements::widgets) fn bmp(w: u32, h: u32, bgr: [u8; 3]) -> Vec<u8> {
        let row = (w * 3).div_ceil(4) * 4;
        let size = 54 + row * h;
        let mut out = Vec::new();
        out.extend_from_slice(b"BM");
        for v in [size, 0, 54, 40] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&24u16.to_le_bytes());
        out.extend_from_slice(&[0; 24]);
        for _ in 0..h {
            let start = out.len();
            for _ in 0..w {
                out.extend_from_slice(&bgr);
            }
            out.resize(start + row as usize, 0);
        }
        out
    }
    #[cfg(all(test, feature = "widgets", target_os = "linux"))]
    pub(in crate::elements::widgets) mod gtk {
        use super::recorder;
        use crate::elements::*;
        use crate::render::Size;
        use crate::{AureaError, AureaResult, Window};
        use std::ffi::CStr;
        use std::os::raw::{c_char, c_int, c_void};
        use std::thread::sleep;
        use std::time::{Duration, Instant};

        unsafe extern "C" {
            fn gtk_container_get_children(container: *mut c_void) -> *mut c_void;
            fn g_list_nth_data(list: *mut c_void, n: u32) -> *mut c_void;
            fn g_list_length(list: *mut c_void) -> u32;
            fn g_list_free(list: *mut c_void);
            fn gtk_widget_get_allocated_width(widget: *mut c_void) -> c_int;
            fn gtk_widget_get_allocated_height(widget: *mut c_void) -> c_int;
            fn gtk_widget_get_visible(widget: *mut c_void) -> c_int;
            fn gtk_widget_is_sensitive(widget: *mut c_void) -> c_int;
            fn gtk_button_clicked(button: *mut c_void);
            fn gtk_combo_box_set_active(combo: *mut c_void, index: c_int);
            fn g_signal_emit_by_name(instance: *mut c_void, signal: *const c_char, ...);
        }

        pub(in crate::elements::widgets) fn settle(window: &Window) {
            window.show();
            let until = Instant::now() + Duration::from_millis(300);
            while Instant::now() < until {
                window.poll_events();
                sleep(Duration::from_millis(10));
            }
        }

        pub(in crate::elements::widgets) fn tabs(bar: *mut c_void) -> Vec<*mut c_void> {
            unsafe {
                let list = gtk_container_get_children(bar);
                let found = (0..g_list_length(list))
                    .map(|i| g_list_nth_data(list, i))
                    .collect();
                g_list_free(list);
                found
            }
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn dropped_elements_leave_no_reference_behind() -> AureaResult<()> {
            unsafe extern "C" {
                fn g_object_ref(object: *mut c_void) -> *mut c_void;
                fn g_object_unref(object: *mut c_void);
            }
            /// The head of a GObject: its class pointer, then its reference count.
            #[repr(C)]
            struct GObjectHead {
                class: *mut c_void,
                ref_count: u32,
            }
            // Only the test's own reference is left once Aurea lets go.
            fn held_only_by_us(object: *mut c_void) -> bool {
                let count = unsafe { (*object.cast::<GObjectHead>()).ref_count };
                unsafe { g_object_unref(object) };
                count == 1
            }
            let mut window = Window::new("freed elements", (200, 100))?;

            let label = Label::new("alone")?;
            let alone = unsafe { g_object_ref(label.handle()) };
            drop(label);
            assert!(
                held_only_by_us(alone),
                "a label never added kept a reference"
            );

            let first = Stack::new(Axis::Column)?;
            let replaced = unsafe { g_object_ref(first.handle()) };
            window.set_content(first)?;
            window.set_content(Label::new("next")?)?;
            assert!(
                held_only_by_us(replaced),
                "replaced content kept a reference"
            );
            Ok(())
        }

        /// [`settle`], going on while the X server has not answered a resize yet.
        fn settle_at(window: &Window, size: (u32, u32)) {
            window.show();
            let until = Instant::now() + Duration::from_secs(3);
            while window.size() != size && Instant::now() < until {
                window.poll_events();
                sleep(Duration::from_millis(10));
            }
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn an_oversized_window_fits_its_work_area() -> AureaResult<()> {
            #[repr(C)]
            #[derive(Default)]
            struct Area {
                x: c_int,
                y: c_int,
                width: c_int,
                height: c_int,
            }
            unsafe extern "C" {
                fn gdk_display_get_default() -> *mut c_void;
                fn gdk_display_get_monitor(display: *mut c_void, n: c_int) -> *mut c_void;
                fn gdk_monitor_get_workarea(monitor: *mut c_void, area: *mut Area);
            }
            let mut window = Window::new("oversized", (20_000, 20_000))?;
            let root = Stack::new(Axis::Column)?;
            let r = root.handle();
            window.set_content(root)?;
            settle(&window);
            let mut work = Area::default();
            unsafe {
                gdk_monitor_get_workarea(
                    gdk_display_get_monitor(gdk_display_get_default(), 0),
                    &raw mut work,
                )
            };
            let (w, h) = unsafe {
                (
                    gtk_widget_get_allocated_width(r),
                    gtk_widget_get_allocated_height(r),
                )
            };
            assert!(
                w <= work.width && h <= work.height,
                "{w}x{h} in {}x{}",
                work.width,
                work.height
            );
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn an_element_takes_an_accessible_name() -> AureaResult<()> {
            unsafe extern "C" {
                fn gtk_widget_get_accessible(widget: *mut c_void) -> *mut c_void;
                fn atk_object_get_name(object: *mut c_void) -> *const c_char;
                fn gtk_bin_get_child(bin: *mut c_void) -> *mut c_void;
            }
            let name = |widget: *mut c_void| unsafe {
                CStr::from_ptr(atk_object_get_name(gtk_widget_get_accessible(widget)))
                    .to_string_lossy()
                    .into_owned()
            };
            let _window = Window::new("names", (300, 200))?;
            let button = Button::new("+")?;
            button.set_accessible_name("New tab")?;
            assert_eq!(name(button.handle()), "New tab");
            let editor = TextEditor::new()?;
            editor.set_accessible_name("Source")?;
            assert_eq!(
                name(unsafe { gtk_bin_get_child(editor.handle()) }),
                "Source"
            );
            let table = Table::new(["Adapter"])?;
            table.set_accessible_name("Adapters")?;
            assert_eq!(
                name(unsafe { gtk_bin_get_child(table.handle()) }),
                "Adapters"
            );
            let rows = RowList::new()?;
            rows.set_accessible_name("Buses")?;
            let list_box = unsafe { gtk_bin_get_child(gtk_bin_get_child(rows.handle())) };
            assert_eq!(name(list_box), "Buses");
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn screen_readers_skip_empty_labels() -> AureaResult<()> {
            unsafe extern "C" {
                fn gtk_widget_get_accessible(widget: *mut c_void) -> *mut c_void;
                fn atk_object_get_role(object: *mut c_void) -> c_int;
            }
            const ATK_ROLE_FILLER: c_int = 20;
            const ATK_ROLE_LABEL: c_int = 28;
            let role = |widget: *mut c_void| unsafe {
                atk_object_get_role(gtk_widget_get_accessible(widget))
            };
            let _window = Window::new("spacers", (300, 200))?;
            let spacer = Spacer::new()?;
            assert_eq!(role(spacer.handle()), ATK_ROLE_FILLER);
            let mut label = Label::new("")?;
            label.set_text("shown")?;
            assert_eq!(role(label.handle()), ATK_ROLE_LABEL);
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_window_keeps_its_minimum_size() -> AureaResult<()> {
            let window = Window::new("min size", (400, 300))?;
            window.set_min_size((500, 350))?;
            settle_at(&window, (500, 350));
            assert_eq!(window.size(), (500, 350));
            window.set_size((100, 100));
            settle(&window);
            settle(&window);
            assert_eq!(window.size(), (500, 350));
            Ok(())
        }

        #[test]
        #[ignore = "needs a display; run with --ignored"]
        fn weighted_views_share_the_height() -> AureaResult<()> {
            let mut window = Window::new("weights", (820, 620))?;
            let profile = TextView::new()?
                .read_only(true)?
                .initial_content("1\n2\n3\n4\n5\n6")?;
            let log = TextView::new()?.read_only(true)?.initial_content("log")?;
            let (a, b) = (profile.handle(), log.handle());
            let mut root = Stack::new(Axis::Column)?;
            root.add(Label::new("Profile")?)?;
            root.add_weighted(profile, 1.0)?;
            root.add(Button::new("Action")?)?;
            root.add_weighted(log, 1.0)?;
            window.set_content(root)?;
            settle(&window);
            let (a, b) = unsafe {
                (
                    gtk_widget_get_allocated_height(a),
                    gtk_widget_get_allocated_height(b),
                )
            };
            assert!(a > 200 && b > 200, "weighted views got {a} and {b} px");
            Ok(())
        }

        #[test]
        #[ignore = "needs a display; run with --ignored"]
        fn value_controls_report_only_the_user() -> AureaResult<()> {
            let _window = Window::new("changes", (400, 300))?;
            let (checks, on_check) = recorder();
            let (picks, on_pick) = recorder();
            let (moves, on_move) = recorder();
            let mut check = Checkbox::new("Share")?.on_change(on_check)?;
            let mut combo = ComboBox::new()?
                .items(["a", "b", "c"])?
                .on_change(on_pick)?;
            let mut slider = Slider::new(0.0, 1.0)?.on_change(on_move)?;

            check.set_checked(true)?;
            combo.set_selected(Some(1))?;
            slider.set_value(0.5)?;
            assert!(
                checks.borrow().is_empty()
                    && picks.borrow().is_empty()
                    && moves.borrow().is_empty()
            );

            unsafe {
                gtk_button_clicked(check.handle());
                gtk_combo_box_set_active(combo.handle(), 2);
            }
            assert_eq!(*checks.borrow(), [false]);
            assert_eq!(*picks.borrow(), [2]);
            let mut stop: c_int = 0;
            unsafe {
                g_signal_emit_by_name(
                    slider.handle(),
                    c"change-value".as_ptr(),
                    1,
                    0.37,
                    &raw mut stop,
                );
            }
            assert!(
                (slider.value() - 0.37).abs() < 1e-9,
                "dragged to {}",
                slider.value()
            );
            assert_eq!(moves.borrow().len(), 1);
            Ok(())
        }

        #[test]
        #[ignore = "needs a display; run with --ignored"]
        fn a_disabled_stack_greys_its_children() -> AureaResult<()> {
            let mut window = Window::new("enabled", (400, 300))?;
            let button = Button::new("Go")?;
            let b = button.handle();
            let mut root = Stack::new(Axis::Column)?;
            root.add(button)?;
            let root = Shared::new(root);
            window.set_content(root.clone())?;
            root.set_enabled(false)?;
            assert_eq!(unsafe { gtk_widget_is_sensitive(b) }, 0);
            root.set_enabled(true)?;
            assert_ne!(unsafe { gtk_widget_is_sensitive(b) }, 0);
            Ok(())
        }

        #[test]
        #[ignore = "needs a display; run with --ignored"]
        fn a_shared_element_hears_its_window_close() -> AureaResult<()> {
            let mut window = Window::new("destroy", (400, 300))?;
            let label = Shared::new(Label::new("Ready")?);
            let (heard, on_heard) = recorder();
            label.on_destroyed(move || on_heard(()));
            let mut root = Stack::new(Axis::Column)?;
            root.add(label.clone())?;
            window.set_content(root)?;
            drop(window);
            assert_eq!(heard.borrow().len(), 1);
            assert!(matches!(
                label.try_borrow_mut(),
                Err(AureaError::ElementDestroyed)
            ));
            Ok(())
        }

        #[test]
        #[ignore = "needs a display; run with --ignored"]
        fn hidden_and_sized_children_lay_out() -> AureaResult<()> {
            let mut window = Window::new("layout", (400, 300))?;
            let first = Shared::new(Label::new("first")?);
            let button = Button::new("Go")?;
            let b = button.handle();
            button.set_min_size(Size::new(0, 90))?;
            let mut root = Stack::new(Axis::Column)?;
            root.set_spacing(0)?;
            root.add(first.clone())?;
            root.add(button)?;
            window.set_content(root)?;
            first.set_visible(false)?;
            settle(&window);
            assert!(unsafe { gtk_widget_get_allocated_height(b) } >= 90);
            assert_eq!(unsafe { gtk_widget_get_visible(first.handle()) }, 0);
            Ok(())
        }
    }

    #[cfg(all(test, feature = "widgets", target_os = "windows"))]
    pub(in crate::elements::widgets) mod win32 {
        use super::{TEXT, recorder};
        use crate::elements::*;
        use crate::render::Size;
        use crate::{AureaError, AureaResult, Window};
        use std::os::raw::c_void;
        use std::ptr::null_mut;
        use std::thread::sleep;
        use std::time::Duration;

        #[repr(C)]
        #[derive(Default)]
        pub(in crate::elements::widgets) struct Rect {
            pub(in crate::elements::widgets) left: i32,
            pub(in crate::elements::widgets) top: i32,
            pub(in crate::elements::widgets) right: i32,
            pub(in crate::elements::widgets) bottom: i32,
        }

        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetWindowTextW(hwnd: *mut c_void, text: *mut u16, len: i32) -> i32;
            fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
            fn SetWindowTextW(hwnd: *mut c_void, text: *const u16) -> i32;
            fn GetWindow(hwnd: *mut c_void, cmd: u32) -> *mut c_void;
            fn IsWindowEnabled(hwnd: *mut c_void) -> i32;
            fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
            fn SetFocus(hwnd: *mut c_void) -> *mut c_void;
            fn GetFocus() -> *mut c_void;
            fn PostMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> i32;
            fn GetWindowLongPtrW(hwnd: *mut c_void, index: i32) -> isize;
            fn GetKeyboardState(state: *mut u8) -> i32;
            fn SetKeyboardState(state: *const u8) -> i32;
            fn CreateWindowExW(
                ex: u32,
                class: *const u16,
                name: *const u16,
                style: u32,
                x: i32,
                y: i32,
                w: i32,
                h: i32,
                parent: *mut c_void,
                menu: *mut c_void,
                instance: *mut c_void,
                param: *mut c_void,
            ) -> *mut c_void;
        }

        unsafe extern "C" {
            fn ng_windows_detached_parent() -> *mut c_void;
        }

        const BM_CLICK: u32 = 0x00F5;
        const WS_CHILD: u32 = 0x4000_0000;
        const WS_VISIBLE: u32 = 0x1000_0000;
        const WM_COMMAND: u32 = 0x0111;
        const WM_HSCROLL: u32 = 0x0114;
        const CB_SETCURSEL: u32 = 0x014E;
        const CBN_SELCHANGE: usize = 1;
        const TBM_SETPOS: u32 = 0x0405;
        const GWL_STYLE: i32 = -16;
        const WM_KEYDOWN: u32 = 0x0100;

        pub(in crate::elements::widgets) fn wide(s: &str) -> Vec<u16> {
            s.encode_utf16().chain([0]).collect()
        }

        pub(in crate::elements::widgets) fn native_text(hwnd: *mut c_void) -> String {
            let mut buf = [0u16; 256];
            let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), 256) };
            String::from_utf16_lossy(&buf[..usize::try_from(len).unwrap_or(0)])
        }

        pub(in crate::elements::widgets) fn rect(hwnd: *mut c_void) -> Rect {
            let mut r = Rect::default();
            unsafe { GetWindowRect(hwnd, &raw mut r) };
            r
        }

        #[repr(C)]
        #[derive(Default)]
        struct Variant {
            vt: u16,
            reserved: [u16; 3],
            value: i32,
            rest: [u32; 3],
        }

        #[derive(Debug)]
        pub(in crate::elements::widgets) struct Accessible {
            pub(in crate::elements::widgets) role: i32,
            pub(in crate::elements::widgets) name: String,
            pub(in crate::elements::widgets) value: String,
            pub(in crate::elements::widgets) state: i32,
        }

        /// What a screen reader reads through MSAA.
        pub(in crate::elements::widgets) fn accessible(hwnd: *mut c_void) -> Accessible {
            type Get = unsafe extern "system" fn(*mut c_void, Variant, *mut Variant) -> i32;
            type GetText = unsafe extern "system" fn(*mut c_void, Variant, *mut *mut u16) -> i32;
            #[link(name = "oleacc")]
            unsafe extern "system" {
                fn AccessibleObjectFromWindow(
                    hwnd: *mut c_void,
                    object: u32,
                    iid: *const [u8; 16],
                    out: *mut *mut c_void,
                ) -> i32;
            }
            #[link(name = "oleaut32")]
            unsafe extern "system" {
                fn SysStringLen(text: *const u16) -> u32;
                fn SysFreeString(text: *mut u16);
            }
            use std::mem::transmute;
            use std::slice::from_raw_parts;
            const OBJID_CLIENT: u32 = 0xFFFF_FFFC;
            const VT_I4: u16 = 3;
            const IID_IACCESSIBLE: [u8; 16] = [
                0xe0, 0x36, 0x87, 0x61, 0x3d, 0x3c, 0xcf, 0x11, 0x81, 0x0c, 0x00, 0xaa, 0x00, 0x38,
                0x9b, 0x71,
            ];
            let me = || Variant {
                vt: VT_I4,
                ..Variant::default()
            };
            unsafe {
                let mut acc = null_mut();
                assert_eq!(
                    AccessibleObjectFromWindow(hwnd, OBJID_CLIENT, &IID_IACCESSIBLE, &raw mut acc),
                    0
                );
                let vtable = *(acc as *const *const usize);
                let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                    transmute(*vtable.add(2));
                let text = |slot: usize| {
                    let get: GetText = transmute(*vtable.add(slot));
                    let mut text = null_mut();
                    if get(acc, me(), &raw mut text) != 0 || text.is_null() {
                        return String::new();
                    }
                    let read =
                        String::from_utf16_lossy(from_raw_parts(text, SysStringLen(text) as usize));
                    SysFreeString(text);
                    read
                };
                let number = |slot: usize| {
                    let get: Get = transmute(*vtable.add(slot));
                    let mut out = Variant::default();
                    get(acc, me(), &raw mut out);
                    out.value
                };
                let read = Accessible {
                    role: number(13),
                    name: text(10),
                    value: text(11),
                    state: number(14),
                };
                release(acc);
                read
            }
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_window_keeps_its_minimum_size() -> AureaResult<()> {
            let window = Window::new("min size", (400, 300))?;
            window.set_min_size((500, 350))?;
            assert_eq!(window.size(), (500, 350));
            window.set_size((100, 100));
            assert_eq!(window.size(), (500, 350));
            window.set_min_size((0, 0))?;
            window.set_size((300, 200));
            assert_eq!(window.size(), (300, 200));
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn tab_moves_focus_between_controls() -> AureaResult<()> {
            const VK_TAB: usize = 0x09;
            const VK_SHIFT: usize = 0x10;
            let mut window = Window::new("tab order", (400, 300))?;
            let field = TextField::new()?;
            let button = Button::new("Go")?;
            let checkbox = Checkbox::new("Check")?;
            let view = TextView::new()?.read_only(true)?;
            let editor = TextEditor::new()?;
            let order = [
                field.handle(),
                button.handle(),
                checkbox.handle(),
                view.handle(),
                editor.handle(),
            ];
            let mut root = Stack::new(Axis::Column)?;
            let mut row = Stack::new(Axis::Row)?;
            row.add(field)?;
            row.add(button)?;
            root.add(row)?;
            root.add(checkbox)?;
            root.add(view)?;
            root.add(editor)?;
            window.set_content(root)?;
            window.show();
            let tab = |window: &Window| {
                let before = unsafe { GetFocus() };
                unsafe { PostMessageW(before, WM_KEYDOWN, VK_TAB, 0) };
                // A poll stops at its time budget, so one may not reach the key yet.
                for _ in 0..200 {
                    window.poll_events();
                    if unsafe { GetFocus() } != before {
                        break;
                    }
                    sleep(Duration::from_millis(5));
                }
                unsafe { GetFocus() }
            };
            unsafe { SetFocus(order[0]) };
            for pair in order.windows(2) {
                assert_eq!(tab(&window), pair[1]);
            }
            assert_eq!(tab(&window), order[4], "the editor keeps Tab");

            let mut keys = [0u8; 256];
            unsafe { GetKeyboardState(keys.as_mut_ptr()) };
            keys[VK_SHIFT] = 0x80;
            unsafe { SetKeyboardState(keys.as_ptr()) };
            unsafe { SetFocus(order[1]) };
            let back = tab(&window);
            keys[VK_SHIFT] = 0;
            unsafe { SetKeyboardState(keys.as_ptr()) };
            assert_eq!(back, order[0], "Shift+Tab goes back");
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn ampersands_show_as_typed() -> AureaResult<()> {
            const SS_NOPREFIX: isize = 0x80;
            let _window = Window::new("ampersand", (400, 300))?;
            let label = Label::new("Save & Load")?;
            let button = Button::new("Save & Load")?;
            let checkbox = Checkbox::new("Save & Load")?;
            let style = unsafe { GetWindowLongPtrW(label.handle(), GWL_STYLE) };
            assert_ne!(style & SS_NOPREFIX, 0);
            assert_eq!(native_text(label.handle()), "Save & Load");
            assert_eq!(native_text(button.handle()), "Save && Load");
            assert_eq!(native_text(checkbox.handle()), "Save && Load");
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn controls_keep_unicode() -> AureaResult<()> {
            let _window = Window::new("unicode", (400, 300))?;
            let button = Button::new(TEXT)?;
            let label = Label::new(TEXT)?;
            let checkbox = Checkbox::new(TEXT)?;
            let field = TextField::new()?.initial_content(TEXT)?;
            let view = TextView::new()?.initial_content(TEXT)?;
            for hwnd in [
                button.handle(),
                label.handle(),
                checkbox.handle(),
                field.handle(),
            ] {
                assert_eq!(native_text(hwnd), TEXT);
            }
            assert_eq!(view.content()?, TEXT);

            unsafe { SetWindowTextW(field.handle(), wide("한글 🙂").as_ptr()) };
            assert_eq!(field.content()?, "한글 🙂");
            Ok(())
        }

        struct Custom(NativeElement);

        impl Element for Custom {
            fn native(&self) -> &NativeElement {
                &self.0
            }
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn weighted_children_fill_across() -> AureaResult<()> {
            let mut window = Window::new("fill", (600, 400))?;
            let custom = unsafe {
                CreateWindowExW(
                    0,
                    wide("SCROLLBAR").as_ptr(),
                    null_mut(),
                    WS_CHILD | WS_VISIBLE,
                    0,
                    0,
                    40,
                    40,
                    ng_windows_detached_parent(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            let mut root = Stack::new(Axis::Column)?;
            let root_handle = root.handle();
            root.add(Label::new("title")?)?;
            // SAFETY: a control just made, owned by nothing else
            root.add_weighted(Custom(unsafe { NativeElement::from_raw(custom) }), 1.0)?;
            window.set_content(root)?;
            let (outer, inner) = (rect(root_handle), rect(custom));
            assert!(inner.right - inner.left > (outer.right - outer.left) / 2);
            assert!(
                inner.bottom - inner.top > 200,
                "weighted child did not grow"
            );
            Ok(())
        }

        fn as_user(msg: u32, code: usize, control: *mut c_void) {
            unsafe {
                SendMessageW(
                    ng_windows_detached_parent(),
                    msg,
                    code << 16,
                    control as isize,
                )
            };
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_canvas_keeps_its_logical_size() -> AureaResult<()> {
            use crate::render::{Canvas, RendererBackend};
            #[link(name = "user32")]
            unsafe extern "system" {
                fn GetDpiForWindow(hwnd: *mut c_void) -> u32;
            }
            let mut window = Window::new("canvas size", (400, 400))?;
            let mut stack = Stack::new(Axis::Row)?;
            let canvas = Canvas::new((120, 80), RendererBackend::Cpu)?;
            let c = canvas.handle();
            stack.add(canvas)?;
            stack.add(Label::new("after")?)?;
            window.set_content(stack)?;
            let dpi = unsafe { GetDpiForWindow(c) } as i32;
            let r = rect(c);
            assert_eq!(r.right - r.left, 120 * dpi / 96);
            assert_eq!(r.bottom - r.top, 80 * dpi / 96);
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn screen_readers_skip_stacks_and_read_slider_values() -> AureaResult<()> {
            const ROLE_SYSTEM_PANE: i32 = 0x10;
            const ROLE_SYSTEM_SLIDER: i32 = 0x33;
            let mut window = Window::new("accessible", (400, 300))?;
            let mut stack = Stack::new(Axis::Column)?;
            let slider = Slider::new(512.0, 16384.0)?.initial_value(4096.0)?;
            let (st, s) = (stack.handle(), slider.handle());
            stack.add(slider)?;
            window.set_content(stack)?;
            assert_eq!(accessible(st).role, ROLE_SYSTEM_PANE);
            let slider = accessible(s);
            assert_eq!(
                (slider.role, slider.value.as_str()),
                (ROLE_SYSTEM_SLIDER, "4096")
            );
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn screen_readers_skip_empty_labels() -> AureaResult<()> {
            const ROLE_SYSTEM_PANE: i32 = 0x10;
            const ROLE_SYSTEM_STATICTEXT: i32 = 0x29;
            let mut window = Window::new("spacers", (400, 300))?;
            let mut stack = Stack::new(Axis::Column)?;
            let spacer = Spacer::new()?;
            let label = Shared::new(Label::new("shown")?);
            let (sp, l) = (spacer.handle(), label.handle());
            stack.add(spacer)?;
            stack.add(label.clone())?;
            window.set_content(stack)?;
            assert_eq!(accessible(sp).role, ROLE_SYSTEM_PANE);
            assert_eq!(accessible(l).role, ROLE_SYSTEM_STATICTEXT);
            label.borrow_mut().set_text("")?;
            assert_eq!(accessible(l).role, ROLE_SYSTEM_PANE);
            label.borrow_mut().set_text("back")?;
            assert_eq!(accessible(l).role, ROLE_SYSTEM_STATICTEXT);
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn an_element_takes_an_accessible_name() -> AureaResult<()> {
            let mut window = Window::new("names", (400, 300))?;
            let mut stack = Stack::new(Axis::Column)?;
            let editor = TextEditor::new()?;
            let button = Button::new("+")?;
            editor.set_accessible_name("Source")?;
            button.set_accessible_name("New tab")?;
            let (e, b) = (editor.handle(), button.handle());
            stack.add_weighted(editor, 1.0)?;
            stack.add(button)?;
            window.set_content(stack)?;
            assert_eq!(accessible(e).name, "Source");
            assert_eq!(accessible(b).name, "New tab");
            Shared::new(Button::new("x")?).set_accessible_name("")?;

            let table = Table::new(["Adapter"])?;
            table.set_accessible_name("Adapters")?;
            assert_eq!(
                accessible(unsafe { GetWindow(table.handle(), 5) }).name,
                "Adapters"
            );
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_disabled_stack_greys_its_children() -> AureaResult<()> {
            let mut window = Window::new("enabled", (400, 300))?;
            let button = Button::new("Go")?;
            let field = TextField::new()?;
            let (b, f) = (button.handle(), field.handle());
            let mut root = Stack::new(Axis::Column)?;
            root.add(button)?;
            root.add(field)?;
            let root = Shared::new(root);
            window.set_content(root.clone())?;
            root.set_enabled(false)?;
            assert!(unsafe { IsWindowEnabled(b) == 0 && IsWindowEnabled(f) == 0 });
            root.set_enabled(true)?;
            assert!(unsafe { IsWindowEnabled(b) != 0 && IsWindowEnabled(f) != 0 });
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_shared_element_hears_its_window_close() -> AureaResult<()> {
            let mut window = Window::new("destroy", (400, 300))?;
            let label = Shared::new(Label::new("Ready")?);
            let (heard, on_heard) = recorder();
            label.on_destroyed(move || on_heard(()));
            let mut root = Stack::new(Axis::Column)?;
            root.add(label.clone())?;
            window.set_content(root)?;
            assert!(label.is_alive());
            drop(window);
            assert_eq!(heard.borrow().len(), 1);
            assert!(!label.is_alive());
            assert!(matches!(
                label.try_borrow_mut(),
                Err(AureaError::ElementDestroyed)
            ));
            drop(Shared::new(Label::new("loose")?));
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn value_controls_report_the_user() -> AureaResult<()> {
            let mut window = Window::new("changes", (400, 300))?;
            let (checks, on_check) = recorder();
            let (picks, on_pick) = recorder();
            let (moves, on_move) = recorder();
            let check = Checkbox::new("Share")?.on_change(on_check)?;
            let combo = ComboBox::new()?
                .items(["a", "b", "c"])?
                .on_change(on_pick)?;
            let slider = Slider::new(0.0, 1.0)?.on_change(on_move)?;
            let (c, k, s) = (check.handle(), combo.handle(), slider.handle());
            let mut root = Stack::new(Axis::Column)?;
            root.add(check)?;
            root.add(combo)?;
            root.add(slider)?;
            window.set_content(root)?;

            unsafe { SendMessageW(c, BM_CLICK, 0, 0) };
            assert_eq!(*checks.borrow(), [true]);
            unsafe { SendMessageW(k, CB_SETCURSEL, 2, 0) };
            as_user(WM_COMMAND, CBN_SELCHANGE, k);
            assert_eq!(*picks.borrow(), [2]);
            unsafe { SendMessageW(s, TBM_SETPOS, 1, 2500) };
            as_user(WM_HSCROLL, 0, s);
            assert_eq!(moves.borrow().len(), 1);
            assert!((moves.borrow()[0] - 0.25).abs() < 1e-3);
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_hidden_child_leaves_no_gap() -> AureaResult<()> {
            let mut window = Window::new("hidden", (400, 300))?;
            let first = Shared::new(Label::new("first")?);
            let second = Label::new("second")?;
            let s = second.handle();
            let mut root = Stack::new(Axis::Column)?;
            let r = root.handle();
            root.set_padding(0)?;
            root.add(first.clone())?;
            root.add(second)?;
            window.set_content(root)?;
            let before = rect(s).top;
            first.set_visible(false)?;
            assert!(rect(s).top < before, "the gap stayed");
            assert_eq!(rect(s).top, rect(r).top, "padding 0 still padded");
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_min_size_holds() -> AureaResult<()> {
            let mut window = Window::new("min", (400, 300))?;
            let button = Button::new("Go")?;
            let b = button.handle();
            button.set_min_size(Size::new(0, 90))?;
            let mut root = Stack::new(Axis::Column)?;
            root.add(button)?;
            window.set_content(root)?;
            assert!(rect(b).bottom - rect(b).top >= 90);
            Ok(())
        }
    }
}
