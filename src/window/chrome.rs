//! Custom title bar, and move, minimize, maximize.

use super::Window;
use crate::AureaResult;
use crate::ffi::*;
use crate::platform::ui_thread;
use crate::render::Rect;
use std::os::raw::c_int;
use std::ptr;

const MOVE: c_int = 0;
const MINIMIZE: c_int = 1;
const MAXIMIZE: c_int = 2;
const RESTORE: c_int = 3;
const MENU: c_int = 4;

/// Who draws a window's title bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum TitleBar {
    /// The system.
    #[default]
    System,
    /// The app, with [`WindowBar`](crate::ui::WindowBar) or its own drawing. The content reaches
    /// the window's top and the edges still resize it. On macOS the close, minimize and zoom
    /// buttons stay, over the content.
    Custom,
}

impl Window {
    /// Sets who draws the title bar. With a native menu bar keep [`TitleBar::System`]: the
    /// content would cover the menu on Windows.
    ///
    /// ```rust,no_run
    /// use aurea::window::{TitleBar, Window};
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = Window::new("Notes", (800, 600))?;
    /// window.set_title_bar(TitleBar::Custom)?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`AureaError::Unsupported`](crate::AureaError::Unsupported) on phones.
    pub fn set_title_bar(&self, bar: TitleBar) -> AureaResult<()> {
        ui_thread::check("Window::set_title_bar");
        let custom = c_int::from(bar == TitleBar::Custom);
        let result = unsafe { ng_platform_window_set_title_bar(self.handle, custom) };
        status("Window::set_title_bar", result)
    }

    /// Starts dragging the window with the pointer, until the button is released. Call it while
    /// the button is down. The app may not get the release event.
    pub fn start_move(&self) -> AureaResult<()> {
        self.command("Window::start_move", MOVE)
    }

    /// Minimizes the window.
    pub fn minimize(&self) -> AureaResult<()> {
        self.command("Window::minimize", MINIMIZE)
    }

    /// Maximizes or restores the window. May finish after this returns, with a
    /// [`WindowEvent::Resized`](crate::window::WindowEvent::Resized).
    pub fn set_maximized(&self, maximized: bool) -> AureaResult<()> {
        let command = if maximized { MAXIMIZE } else { RESTORE };
        self.command("Window::set_maximized", command)
    }

    /// Whether the window is maximized now.
    pub fn is_maximized(&self) -> bool {
        self.placement().is_ok_and(|placement| placement.maximized)
    }

    /// Opens the system's window menu at the pointer, as a right click on a title bar does.
    ///
    /// # Errors
    ///
    /// [`AureaError::Unsupported`](crate::AureaError::Unsupported) on macOS and phones, and where
    /// the Linux desktop has no such menu.
    pub fn show_window_menu(&self) -> AureaResult<()> {
        self.command("Window::show_window_menu", MENU)
    }

    /// Where the app draws its own maximize button, in the content's logical pixels: Windows 11
    /// shows its snap layouts when the pointer rests there. Does nothing on other systems.
    pub fn set_maximize_area(&self, area: Option<Rect>) -> AureaResult<()> {
        ui_thread::check("Window::set_maximize_area");
        let rect = area.map(|r| [r.x, r.y, r.width, r.height]);
        let at = rect.as_ref().map_or(ptr::null(), |r| r.as_ptr());
        let result = unsafe { ng_platform_window_set_maximize_area(self.handle, at) };
        status("Window::set_maximize_area", result)
    }

    fn command(&self, name: &'static str, command: c_int) -> AureaResult<()> {
        ui_thread::check(name);
        status(name, unsafe {
            ng_platform_window_command(self.handle, command)
        })
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    mod win32 {
        use super::super::*;
        use std::cell::Cell;
        use std::os::raw::c_void;
        use std::rc::Rc;

        use crate::render::{Canvas, RendererBackend};
        use crate::window::{MouseButton, WindowEvent};

        #[repr(C)]
        #[derive(Clone, Copy, Default)]
        struct Edges {
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
        }

        #[repr(C)]
        #[derive(Clone, Copy, Default)]
        struct At {
            x: i32,
            y: i32,
        }

        unsafe extern "system" {
            fn GetWindowRect(hwnd: *mut c_void, rect: *mut Edges) -> i32;
            fn ClientToScreen(hwnd: *mut c_void, at: *mut At) -> i32;
            fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
        }

        const WM_NCHITTEST: u32 = 0x84;
        const WM_NCLBUTTONDOWN: u32 = 0xA1;
        const HTCLIENT: isize = 1;
        const HTMAXBUTTON: isize = 9;
        const HTTOP: isize = 12;

        /// The content's top left on screen, and the window's.
        fn corners(window: &Window) -> (At, Edges) {
            let (mut at, mut frame) = (At::default(), Edges::default());
            unsafe {
                ClientToScreen(window.handle(), &raw mut at);
                GetWindowRect(window.handle(), &raw mut frame);
            }
            (at, frame)
        }

        fn packed(at: At) -> isize {
            ((at.y as isize & 0xFFFF) << 16) | (at.x as isize & 0xFFFF)
        }

        fn hit(window: &Window, at: At) -> isize {
            unsafe { SendMessageW(window.handle(), WM_NCHITTEST, 0, packed(at)) }
        }

        fn settle(window: &Window) {
            for _ in 0..20 {
                let _ = window.poll_events();
            }
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn a_custom_bar_gives_its_room_to_the_content_and_back() -> AureaResult<()> {
            let window = Window::new("bar", (400, 300))?;
            let before = corners(&window);
            assert!(before.0.y > before.1.top);
            window.set_title_bar(TitleBar::Custom)?;
            let (content, frame) = corners(&window);
            assert_eq!(content.y, frame.top);
            assert_eq!(frame.bottom, before.1.bottom, "the frame stays");

            window.set_maximized(true)?;
            settle(&window);
            assert!(window.is_maximized());
            let (content, frame) = corners(&window);
            // a maximized frame hangs over the screen by its edges; the content does not
            assert_eq!(content.y - frame.top, content.x - frame.left);
            window.set_maximized(false)?;
            settle(&window);
            assert!(!window.is_maximized());

            window.set_title_bar(TitleBar::System)?;
            let (content, frame) = corners(&window);
            assert_eq!(content.y - frame.top, before.0.y - before.1.top);
            Ok(())
        }

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn the_maximize_area_is_windows_button_and_still_presses() -> AureaResult<()> {
            let mut window = Window::new("bar", (400, 300))?;
            window.set_content(Canvas::new((400, 300), RendererBackend::Cpu)?)?;
            window.set_title_bar(TitleBar::Custom)?;
            window.set_maximize_area(Some(Rect::new(100.0, 0.0, 50.0, 40.0)))?;
            let scale = window.scale_factor();
            let content = corners(&window).0;
            #[allow(clippy::cast_possible_truncation)]
            let place = |x: f32, y: f32| At {
                x: content.x + (x * scale) as i32,
                y: content.y + (y * scale) as i32,
            };
            assert_eq!(hit(&window, place(120.0, 25.0)), HTMAXBUTTON);
            assert_eq!(hit(&window, place(50.0, 25.0)), HTCLIENT);
            assert_eq!(hit(&window, place(200.0, 0.0)), HTTOP);

            let pressed = Rc::new(Cell::new(false));
            let heard = Rc::clone(&pressed);
            window.on_event(move |event| {
                if let WindowEvent::MouseButton {
                    button: MouseButton::Left,
                    pressed: true,
                    x,
                    ..
                } = event
                {
                    heard.set((x - 120.0).abs() < 1.5);
                }
            });
            let at = packed(place(120.0, 25.0));
            unsafe { SendMessageW(window.handle(), WM_NCLBUTTONDOWN, HTMAXBUTTON as usize, at) };
            settle(&window);
            assert!(pressed.get());
            Ok(())
        }
    }
}
