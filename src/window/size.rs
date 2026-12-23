//! Size, minimum size, canvas size and scale factor of a window.

use super::{Window, native};
use crate::ffi::*;
use crate::platform::ui_thread;
use crate::{AureaError, AureaResult, Point, Size};

impl Window {
    /// Moves the window to `position`, in the units
    /// [`WindowPlacement`](crate::window::WindowPlacement) uses. Negative on a screen left of or
    /// above the primary one. It reports no failure: Wayland and tiling window managers place
    /// windows themselves, so read [`Self::position`] or watch for `Moved`.
    pub fn set_position(&self, position: impl Into<Point<i32>>) {
        ui_thread::check("Window::set_position");
        let Point { x, y } = position.into();
        unsafe {
            ng_platform_window_set_position(self.handle, x, y);
        }
    }

    /// Where the window is, in the units [`Self::set_position`] takes.
    pub fn position(&self) -> Point<i32> {
        native::position(self.handle).into()
    }

    /// The scale factor last reported for this window: physical pixels per logical pixel.
    /// [`WindowEvent::ScaleFactorChanged`](crate::window::WindowEvent::ScaleFactorChanged) says
    /// when it moves.
    pub fn scale_factor(&self) -> f32 {
        self.shared.scale_factor.get()
    }

    /// Reads the scale factor from the native window and stores it for [`Self::scale_factor`].
    pub(super) fn update_scale_factor(&self) {
        let new_scale = unsafe { ng_platform_get_scale_factor(self.handle) };
        self.shared.scale_factor.set(new_scale);
    }

    /// Sets the content size in logical pixels (points on macOS). It reports no failure: iOS and
    /// Android fill the screen and do nothing, and a window manager may give another size, so read
    /// [`Self::size`] or watch for `Resized`.
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let window = Window::new("App", (800, 600))?;
    /// window.set_size((1024, 768));
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_size(&self, size: impl Into<Size<u32>>) {
        ui_thread::check("Window::set_size");
        let Size { width, height } = size.into();
        unsafe {
            ng_platform_window_set_size(
                self.handle,
                native::to_native_dim(width),
                native::to_native_dim(height),
            );
        }
    }

    /// Sets the smallest content size, in logical pixels, the user can resize the window to; 0
    /// leaves that axis free. A window already smaller grows to it. Unsupported on iOS and Android.
    pub fn set_min_size(&self, size: impl Into<Size<u32>>) -> AureaResult<()> {
        ui_thread::check("Window::set_min_size");
        let Size { width, height } = size.into();
        let (Ok(width), Ok(height)) = (i32::try_from(width), i32::try_from(height)) else {
            return Err(AureaError::ElementOperationFailed);
        };
        let code = unsafe { ng_platform_window_set_min_size(self.handle, width, height) };
        status("Window::set_min_size", code)
    }

    /// The content size, in logical pixels (points on macOS and iOS). On Android it is the display
    /// size in physical pixels.
    ///
    /// ```rust,no_run
    /// use aurea::Window;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let window = Window::new("App", (800, 600))?;
    /// let size = window.size();
    /// println!("Window size: {}x{}", size.width, size.height);
    /// # Ok(())
    /// # }
    /// ```
    pub fn size(&self) -> Size<u32> {
        let (width, height) = native::size(self.handle);
        Size::new(width.cast_unsigned(), height.cast_unsigned())
    }

    /// The size the canvas draws at, in physical pixels: [`Self::size`] times the screen's
    /// scale, rounded the way [`WindowEvent::Resized`](crate::window::WindowEvent::Resized) reports
    /// it. What a GPU surface should be.
    pub fn canvas_size(&self) -> Size<u32> {
        let Size { width, height } = self.size();
        let scale = native::scale(self.handle);
        Size::new(
            native::canvas_pixels(width, scale),
            native::canvas_pixels(height, scale),
        )
    }
}

#[cfg(test)]
mod tests {

    #[cfg(all(test, windows, feature = "widgets"))]
    mod win32 {
        // A window asked to be bigger than its work area.

        use crate::{AureaResult, Window};
        use std::hint::black_box;
        use std::os::raw::c_void;
        use std::thread::sleep;
        use std::time::Duration;

        #[repr(C)]
        #[derive(Default, Clone, Copy)]
        struct Rect {
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_closed_window_has_a_fixed_size() -> AureaResult<()> {
            let window = Window::new("closed size", (420, 300))?;
            window.show();
            window.close();
            for _ in 0..30 {
                let _ = window.poll_events();
                sleep(Duration::from_millis(10));
            }
            for _ in 0..16 {
                // fill the stack below with numbers a missed rect would pick up
                let filler = black_box([0x3C3C_3C3C_i32; 256]);
                black_box(filler);
                assert_eq!(window.size(), (0, 0));
            }
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn an_oversized_window_fits_its_work_area() -> AureaResult<()> {
            #[repr(C)]
            struct MonitorInfo {
                size: u32,
                monitor: Rect,
                work: Rect,
                flags: u32,
            }
            #[link(name = "user32")]
            unsafe extern "system" {
                fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
                fn MonitorFromWindow(hwnd: *mut c_void, flags: u32) -> *mut c_void;
                fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfo) -> i32;
            }
            const MONITOR_DEFAULTTONEAREST: u32 = 2;
            let window = Window::new("oversized", (20_000, 20_000))?;
            let mut info = MonitorInfo {
                size: u32::try_from(size_of::<MonitorInfo>()).unwrap_or(0),
                monitor: Rect::default(),
                work: Rect::default(),
                flags: 0,
            };
            let mut outer = Rect::default();
            unsafe {
                GetMonitorInfoW(
                    MonitorFromWindow(window.handle, MONITOR_DEFAULTTONEAREST),
                    &mut info,
                );
                GetWindowRect(window.handle, &mut outer);
            }
            let work = info.work;
            assert!(
                outer.left >= work.left
                    && outer.top >= work.top
                    && outer.right <= work.right
                    && outer.bottom <= work.bottom,
                "{:?} outside {:?}",
                (outer.left, outer.top, outer.right, outer.bottom),
                (work.left, work.top, work.right, work.bottom)
            );
            Ok(())
        }

        #[test]
        #[cfg(all(feature = "menu", feature = "widgets"))]
        #[ignore = "creates a native window; run with --ignored"]
        fn content_fills_the_area_below_the_menu_bar() -> AureaResult<()> {
            use crate::elements::Label;
            #[repr(C)]
            #[derive(Default)]
            struct Point {
                x: i32,
                y: i32,
            }
            #[link(name = "user32")]
            unsafe extern "system" {
                fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
                fn GetClientRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
                fn ClientToScreen(hwnd: *mut c_void, point: *mut Point) -> i32;
                fn GetWindow(hwnd: *mut c_void, cmd: u32) -> *mut c_void;
            }
            const GW_CHILD: u32 = 5;
            let mut window = Window::new("menu content", (300, 200))?;
            window
                .create_menu_bar()?
                .add_submenu("File")?
                .add_item("Quit", || {})?;
            window.set_content(Label::new("body")?)?;
            window.show();
            let _ = window.poll_events();
            let content = unsafe { GetWindow(window.handle, GW_CHILD) };
            assert!(!content.is_null());
            let (mut client, mut placed) = (Rect::default(), Rect::default());
            let mut origin = Point::default();
            unsafe {
                GetClientRect(window.handle, &mut client);
                GetWindowRect(content, &mut placed);
                ClientToScreen(window.handle, &mut origin);
            }
            assert_eq!(
                (placed.left, placed.top),
                (origin.x, origin.y),
                "at the client's corner"
            );
            assert_eq!(
                (placed.right - placed.left, placed.bottom - placed.top),
                (client.right, client.bottom),
                "and as big as it"
            );
            Ok(())
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    mod gtk {
        // A canvas is its first size as a preference, not a floor.

        use crate::render::{Canvas, RendererBackend};
        use crate::{AureaResult, Window};
        use std::process::Command;
        use std::thread::sleep;
        use std::time::{Duration, Instant};

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_window_with_a_canvas_shrinks_below_the_canvas() -> AureaResult<()> {
            let mut window = Window::new("canvas shrink", (800, 600))?;
            window.set_content(Canvas::new((800, 600), RendererBackend::Cpu)?)?;
            window.show();
            settle(&window);
            window.set_size((300, 200));
            settle_at(&window, (300, 200));
            assert_eq!(window.size(), (300, 200));
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_placement_before_show_wins_over_the_canvas_first_size() -> AureaResult<()> {
            use crate::window::WindowPlacement;
            let placement = WindowPlacement {
                x: 40,
                y: 40,
                width: 800,
                height: 560,
                maximized: false,
                minimized: false,
            };
            // the canvas put in before the placement, then after it
            for canvas_first in [true, false] {
                let mut window = Window::new("placed under a canvas", (1000, 700))?;
                if canvas_first {
                    window.set_content(Canvas::new((920, 620), RendererBackend::Cpu)?)?;
                }
                window.set_placement(&placement)?;
                if !canvas_first {
                    window.set_content(Canvas::new((920, 620), RendererBackend::Cpu)?)?;
                }
                window.show();
                settle_at(&window, (800, 560));
                assert_eq!(window.size(), (800, 560), "canvas first: {canvas_first}");
            }
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn placement_follows_a_size_set_after_a_canvas_opened_larger() -> AureaResult<()> {
            use crate::window::WindowPlacement;
            let window = Window::new("placed small", (800, 560))?;
            // a minimum holds the window: it opens there, not at the size placed
            window.set_min_size((920, 620))?;
            window.set_placement(&WindowPlacement {
                x: 40,
                y: 40,
                width: 800,
                height: 560,
                maximized: false,
                minimized: false,
            })?;
            window.show();
            settle_at(&window, (920, 620));
            assert_eq!(window.size(), (920, 620), "opens at the minimum");
            window.set_size((1000, 700));
            settle_at(&window, (1000, 700));
            assert_eq!(window.size(), (1000, 700));
            let placed = window.placement()?;
            assert_eq!((placed.width, placed.height), (1000, 700), "{placed:?}");
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_first_size_put_back_late_does_not_stay() -> AureaResult<()> {
            use crate::window::WindowPlacement;
            let title = "put_back";
            let window = Window::new(title, (800, 560))?;
            window.set_placement(&WindowPlacement {
                x: 40,
                y: 40,
                width: 920,
                height: 620,
                maximized: false,
                minimized: false,
            })?;
            window.show();
            let start = Instant::now();
            while sway_size(title) != Some((920, 620)) && start.elapsed() < LIMIT {
                window.poll_events();
            }
            sway(&format!("[title=\"{title}\"] resize set 800 560"));
            // the app is busy meanwhile
            sleep(Duration::from_millis(1200));
            settle_at(&window, (920, 620));
            assert_eq!(window.size(), (920, 620));
            Ok(())
        }

        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn placement_after_show_follows_moves_when_the_size_was_clamped() -> AureaResult<()> {
            use crate::window::WindowPlacement;
            let window = Window::new("placed clamped", (800, 560))?;
            window.set_min_size((400, 300))?;
            window.show();
            settle(&window);
            // asked below the minimum: the size given back is the minimum, not the one asked
            window.set_placement(&WindowPlacement {
                x: 40,
                y: 40,
                width: 200,
                height: 150,
                maximized: false,
                minimized: false,
            })?;
            settle_at(&window, (400, 300));
            assert_eq!(window.size(), (400, 300), "the minimum wins");
            window.set_size((700, 500));
            window.set_position((60, 80));
            settle(&window);
            let placed = window.placement()?;
            assert_eq!((placed.width, placed.height), (700, 500), "{placed:?}");
            assert_eq!(window.position(), (placed.x, placed.y), "{placed:?}");
            Ok(())
        }

        #[cfg(feature = "widgets")]
        #[test]
        #[ignore = "creates a native window; run with --ignored"]
        fn a_window_with_an_image_view_shrinks_below_its_start() -> AureaResult<()> {
            use crate::elements::ImageView;
            let mut window = Window::new("image shrink", (400, 300))?;
            window.set_content(ImageView::new()?)?;
            window.show();
            settle(&window);
            // below the 200x150 start, above GTK's own floor (122 wide on Ubuntu 26.04)
            window.set_size((160, 120));
            settle_at(&window, (160, 120));
            assert_eq!(window.size(), (160, 120), "the 200x150 start is no floor");
            Ok(())
        }
        #[cfg(all(test, target_os = "linux", feature = "widgets"))]
        mod widgets {
            // A native text field does not make its unweighted stack grow: the weighted canvas
            // keeps the room.

            use super::settle;
            use crate::elements::{Axis, Container, Stack, TextField};
            use crate::render::{Canvas, RendererBackend};
            use crate::{AureaResult, Window};

            #[test]
            #[ignore = "creates a native window; run with --ignored"]
            fn a_text_field_in_an_unweighted_stack_leaves_the_canvas_the_room() -> AureaResult<()> {
                let mut window = Window::new("stack growth", (900, 400))?;
                let canvas = Canvas::new((100, 100), RendererBackend::Cpu)?;
                let mut row = Stack::new(Axis::Row)?;
                row.add_weighted(canvas.clone(), 1.0)?;
                let mut panel = Stack::new(Axis::Column)?;
                panel.add(TextField::new()?)?;
                row.add(panel)?;
                window.set_content(row)?;
                window.show();
                settle(&window);
                window.set_size((1000, 400));
                settle(&window);
                let width = canvas.size().width;
                assert!(width >= 600, "the canvas got {width} of 1000 pixels");
                Ok(())
            }
        }
        // Sizes as a tiling compositor sets them, on Wayland or XWayland. Run with linux-sway.sh.

        use crate::WindowEvent;
        use crate::window::WindowPlacement;
        use std::env;

        /// sway's tree, with the spaces of its pretty print removed; None outside sway.
        fn sway_tree() -> Option<String> {
            env::var_os("SWAYSOCK")?;
            let out = Command::new("swaymsg")
                .args(["-t", "get_tree"])
                .output()
                .ok()?;
            Some(
                String::from_utf8_lossy(&out.stdout)
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect(),
            )
        }

        /// Whether sway answers. Without it the test skips, unless AUREA_SWAY says it must run.
        fn sway_up() -> bool {
            let up = sway_tree().is_some_and(|tree| tree.contains("\"type\":\"root\""));
            assert!(
                up || env::var_os("AUREA_SWAY").is_none(),
                "AUREA_SWAY is set but sway does not answer"
            );
            up
        }

        fn sway(command: &str) {
            let _ = Command::new("swaymsg").arg(command).output();
        }

        /// The container sway gives the window titled `title`, border included.
        fn sway_rect(title: &str) -> Option<(i32, i32, i32, i32)> {
            sway_object(title, "rect")
        }

        /// The client area of the window titled `title`.
        fn sway_client(title: &str) -> Option<(i32, i32, i32, i32)> {
            sway_object(title, "window_rect")
        }

        fn sway_object(title: &str, key: &str) -> Option<(i32, i32, i32, i32)> {
            let tree = sway_tree()?;
            let at = tree.find(&format!("\"name\":\"{title}\""))?;
            // a node's rects come before its name
            let start = tree[..at].rfind(&format!("\"{key}\":{{"))? + key.len() + 3;
            let object = &tree[start..];
            let end = object.find('}')?;
            let values: Vec<i32> = object[1..end]
                .split(',')
                .filter_map(|field| field.split(':').nth(1)?.parse().ok())
                .collect();
            match values[..] {
                [x, y, width, height] => Some((x, y, width, height)),
                _ => None,
            }
        }

        /// The client size of the window titled `title`, the space of `Window::size`.
        fn sway_size(title: &str) -> Option<(u32, u32)> {
            let (_, _, width, height) = sway_client(title)?;
            Some((u32::try_from(width).ok()?, u32::try_from(height).ok()?))
        }

        /// How long a slow machine gets.
        const LIMIT: Duration = Duration::from_secs(10);

        /// Polls until no event came for 300 ms, and returns the events.
        fn settle(window: &Window) -> Vec<WindowEvent> {
            let start = Instant::now();
            let mut quiet = start;
            let mut events = Vec::new();
            while quiet.elapsed() < Duration::from_millis(300) && start.elapsed() < LIMIT {
                let new = window.poll_events();
                if !new.is_empty() {
                    quiet = Instant::now();
                }
                events.extend(new);
                sleep(Duration::from_millis(5));
            }
            events
        }

        /// Settles, and waits until the window titled `title` has the size sway gave it.
        fn settle_in_sway(window: &Window, title: &str) -> Vec<WindowEvent> {
            let start = Instant::now();
            let mut events = settle(window);
            while sway_size(title) != Some(window.size().into()) && start.elapsed() < LIMIT {
                events.extend(settle(window));
            }
            events
        }

        /// Settles, and waits until the window is `size`.
        fn settle_at(window: &Window, size: (u32, u32)) {
            let start = Instant::now();
            settle(window);
            while window.size() != size && start.elapsed() < LIMIT {
                settle(window);
            }
        }

        /// A shown window; the launcher floats every window.
        fn shown(title: &str, width: u32, height: u32) -> AureaResult<Window> {
            let window = Window::new(title, (width, height))?;
            window.show();
            settle_in_sway(&window, title);
            Ok(window)
        }

        /// A shown window put into the tiling layout.
        fn tiled(title: &str, width: u32, height: u32) -> AureaResult<Window> {
            let window = shown(title, width, height)?;
            tile(&window, title);
            Ok(window)
        }

        fn tile(window: &Window, title: &str) {
            sway(&format!("[title=\"{title}\"] floating disable"));
            settle_in_sway(window, title);
        }

        /// The last `Resized` as (width, height, canvas width, canvas height).
        fn last_resize(events: &[WindowEvent]) -> Option<(u32, u32, u32, u32)> {
            events.iter().rev().find_map(|event| match event {
                WindowEvent::Resized {
                    width,
                    height,
                    canvas_width,
                    canvas_height,
                    ..
                } => Some((*width, *height, *canvas_width, *canvas_height)),
                _ => None,
            })
        }

        #[test]
        #[ignore = "needs sway; run through linux-sway.sh"]
        fn a_split_gives_each_window_its_tile() -> AureaResult<()> {
            if !sway_up() {
                return Ok(());
            }
            let a = tiled("split-a", 600, 400)?;
            let b = tiled("split-b", 600, 400)?;
            let events = settle_in_sway(&a, "split-a");
            let (width, height): (u32, u32) = a.size().into();
            assert_eq!(sway_size("split-a"), Some((width, height)));
            assert_eq!(sway_size("split-b"), Some(b.size().into()));
            assert_eq!(
                last_resize(&events).map(|r| (r.0, r.1)),
                Some((width, height)),
                "{events:?}"
            );
            Ok(())
        }

        #[test]
        #[ignore = "needs sway; run through linux-sway.sh"]
        fn a_closed_sibling_hands_its_space_back() -> AureaResult<()> {
            if !sway_up() {
                return Ok(());
            }
            let a = tiled("close-a", 600, 400)?;
            let b = tiled("close-b", 600, 400)?;
            settle_in_sway(&a, "close-a");
            sway("[title=\"close-b\"] kill");
            let events = settle_in_sway(&a, "close-a");
            drop(b);
            let (width, height): (u32, u32) = a.size().into();
            assert_eq!(sway_size("close-a"), Some((width, height)));
            assert_eq!(
                last_resize(&events).map(|r| (r.0, r.1)),
                Some((width, height)),
                "{events:?}"
            );
            Ok(())
        }

        #[test]
        #[ignore = "needs sway; run through linux-sway.sh"]
        fn a_size_asked_for_while_tiled_reports_the_tile() -> AureaResult<()> {
            if !sway_up() {
                return Ok(());
            }
            let a = tiled("refused-a", 600, 400)?;
            let _b = tiled("refused-b", 600, 400)?;
            a.set_size((900, 700));
            settle_in_sway(&a, "refused-a");
            assert_eq!(sway_size("refused-a"), Some(a.size().into()));
            assert_ne!(a.size(), (900, 700));
            Ok(())
        }

        #[test]
        #[ignore = "needs sway; run through linux-sway.sh"]
        fn a_minimum_wider_than_the_tile_reports_the_tile() -> AureaResult<()> {
            if !sway_up() {
                return Ok(());
            }
            let a = tiled("min-a", 600, 400)?;
            let _b = tiled("min-b", 600, 400)?;
            a.set_min_size((800, 300))?;
            settle_in_sway(&a, "min-a");
            assert_eq!(sway_size("min-a"), Some(a.size().into()));
            Ok(())
        }

        #[test]
        #[ignore = "needs sway; run through linux-sway.sh"]
        fn a_placement_on_a_floating_window_is_the_size_asked() -> AureaResult<()> {
            if !sway_up() {
                return Ok(());
            }
            let a = shown("place-a", 600, 400)?;
            sway("[title=\"place-a\"] floating enable");
            settle_in_sway(&a, "place-a");
            a.set_placement(&WindowPlacement {
                x: 10,
                y: 20,
                width: 500,
                height: 300,
                maximized: false,
                minimized: false,
            })?;
            settle_at(&a, (500, 300));
            assert_eq!(a.size(), (500, 300));
            assert_eq!(sway_size("place-a"), Some((500, 300)));
            let placed = a.placement()?;
            assert_eq!((placed.width, placed.height), (500, 300));
            Ok(())
        }

        #[test]
        #[ignore = "needs sway; run through linux-sway.sh"]
        fn a_placement_keeps_the_size_asked_when_maximized() -> AureaResult<()> {
            if !sway_up() {
                return Ok(());
            }
            let a = shown("max-a", 600, 400)?;
            sway("[title=\"max-a\"] floating enable");
            settle_in_sway(&a, "max-a");
            let rect = |width, height, maximized| WindowPlacement {
                x: 10,
                y: 20,
                width,
                height,
                maximized,
                minimized: false,
            };
            a.set_placement(&rect(500, 300, false))?;
            settle_in_sway(&a, "max-a");
            a.set_placement(&rect(700, 500, true))?;
            settle_in_sway(&a, "max-a");
            // sway can ignore the maximize and keep the old size, which is then the normal size
            let want = if a.size() == (500, 300) {
                (500, 300)
            } else {
                (700, 500)
            };
            let placed = a.placement()?;
            assert_eq!((placed.width, placed.height), want, "{placed:?}");
            Ok(())
        }

        #[test]
        #[ignore = "needs sway; run through linux-sway.sh"]
        fn a_size_asked_for_while_tiled_is_not_applied_when_floated() -> AureaResult<()> {
            if !sway_up() {
                return Ok(());
            }
            let a = tiled("held-a", 600, 400)?;
            let _b = tiled("held-b", 600, 400)?;
            a.set_size((900, 700));
            settle_in_sway(&a, "held-a");
            sway("[title=\"held-a\"] floating enable");
            settle_in_sway(&a, "held-a");
            let (width, height): (u32, u32) = a.size().into();
            assert_ne!((width, height), (900, 700), "the refused request came back");
            assert_eq!(sway_size("held-a"), Some((width, height)));
            Ok(())
        }

        #[test]
        #[ignore = "needs sway; run through linux-sway.sh"]
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        fn a_canvas_window_shrinks_into_its_tile() -> AureaResult<()> {
            if !sway_up() {
                return Ok(());
            }
            let mut window = Window::new("canvas-tile", (800, 600))?;
            window.set_content(Canvas::new((800, 600), RendererBackend::Cpu)?)?;
            window.show();
            settle_in_sway(&window, "canvas-tile");
            tile(&window, "canvas-tile");
            let _b = tiled("canvas-tile-b", 600, 400)?;
            let (a_width, _) = sway_size("canvas-tile").unwrap_or_default();
            let (b_width, _) = sway_size("canvas-tile-b").unwrap_or_default();
            sway("[title=\"canvas-tile-b\"] focus");
            sway(&format!("resize set width {} px", a_width + b_width - 400));
            settle_in_sway(&window, "canvas-tile");
            let (width, height): (u32, u32) = window.size().into();
            let scale = window.scale_factor().round() as u32;
            assert_eq!(sway_size("canvas-tile"), Some((width, height)));
            assert_eq!(width, 400);
            assert_eq!(window.canvas_size(), (width * scale, height * scale));
            Ok(())
        }

        #[test]
        #[ignore = "needs sway; run through linux-sway.sh"]
        fn a_floating_canvas_window_can_be_smaller_than_its_canvas() -> AureaResult<()> {
            if !sway_up() {
                return Ok(());
            }
            let mut window = Window::new("canvas-float", (800, 600))?;
            window.set_content(Canvas::new((800, 600), RendererBackend::Cpu)?)?;
            window.show();
            settle_in_sway(&window, "canvas-float");
            sway("[title=\"canvas-float\"] floating enable");
            settle_in_sway(&window, "canvas-float");
            sway("[title=\"canvas-float\"] resize set width 400 px height 300 px");
            settle_at(&window, (400, 300));
            assert_eq!(window.size(), (400, 300));
            assert_eq!(sway_size("canvas-float"), Some((400, 300)));
            Ok(())
        }

        #[test]
        #[ignore = "needs sway; run through linux-sway.sh"]
        fn fullscreen_keeps_the_floating_size_for_the_restore() -> AureaResult<()> {
            if !sway_up() {
                return Ok(());
            }
            let a = shown("full-a", 600, 400)?;
            sway("[title=\"full-a\"] floating enable");
            settle_in_sway(&a, "full-a");
            a.set_placement(&WindowPlacement {
                x: 10,
                y: 20,
                width: 500,
                height: 300,
                maximized: false,
                minimized: false,
            })?;
            settle_in_sway(&a, "full-a");
            sway("[title=\"full-a\"] fullscreen enable");
            let events = settle_in_sway(&a, "full-a");
            assert_eq!(a.size(), sway_size("full-a").unwrap_or_default());
            assert_ne!(a.size(), (500, 300), "{events:?}");
            let placed = a.placement()?;
            assert_eq!((placed.width, placed.height), (500, 300), "{placed:?}");
            sway("[title=\"full-a\"] fullscreen disable");
            settle_at(&a, (500, 300));
            assert_eq!(a.size(), (500, 300));
            Ok(())
        }

        #[test]
        #[ignore = "needs sway; run through linux-sway.sh"]
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        fn the_canvas_follows_the_tile_at_the_output_scale() -> AureaResult<()> {
            if !sway_up() {
                return Ok(());
            }
            let mut window = Window::new("canvas-a", (600, 400))?;
            window.set_content(Canvas::new((200, 100), RendererBackend::Cpu)?)?;
            window.show();
            settle_in_sway(&window, "canvas-a");
            tile(&window, "canvas-a");
            let _b = tiled("canvas-b", 600, 400)?;
            let events = settle_in_sway(&window, "canvas-a");
            let (width, height): (u32, u32) = window.size().into();
            let scale = window.scale_factor();
            let canvas = window.canvas_size();
            assert_eq!(sway_size("canvas-a"), Some((width, height)));
            assert_eq!(
                canvas,
                (
                    (width as f32 * scale).round() as u32,
                    (height as f32 * scale).round() as u32
                )
            );
            assert_eq!(
                last_resize(&events),
                Some((width, height, canvas.width, canvas.height)),
                "{events:?}"
            );
            Ok(())
        }

        #[test]
        #[ignore = "needs sway; run through linux-sway.sh"]
        #[allow(clippy::cast_possible_wrap)]
        fn a_border_is_outside_the_client_size() -> AureaResult<()> {
            if !sway_up() {
                return Ok(());
            }
            let a = shown("border-a", 600, 400)?;
            sway("[title=\"border-a\"] border pixel 4");
            settle_in_sway(&a, "border-a");
            let (width, height): (u32, u32) = a.size().into();
            let (_, _, rect_width, rect_height) = sway_rect("border-a").unwrap_or_default();
            assert_eq!(
                (rect_width, rect_height),
                (width as i32 + 8, height as i32 + 8)
            );
            assert_eq!(sway_size("border-a"), Some((width, height)));
            Ok(())
        }
    }
}
