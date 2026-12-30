use crate::elements::native::NativeElement;
use crate::elements::traits::Element;
use crate::ffi::c_text;
use crate::render::Size;
use crate::window::require_ui;
use crate::{AureaError, AureaResult, ffi::*};
use aurea_foundation::opaque_debug;

/// How an image is scaled to fit its view.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub enum ImageScaling {
    /// Drawn at its own size.
    None = 0,
    /// Fits inside the view, keeping the aspect ratio.
    AspectFit = 1,
    /// Covers the view, keeping the aspect ratio.
    AspectFill = 2,
    /// Stretches to the view.
    Fill = 3,
}

/// A picture.
///
/// ```rust,no_run
/// # fn f() -> aurea::AureaResult<()> {
/// use aurea::elements::{ImageScaling, ImageView};
///
/// let logo = ImageView::new()?
///     .path("assets/logo.png")?
///     .scaling(ImageScaling::AspectFit)?;
/// # let _ = logo;
/// # Ok(())
/// # }
/// ```
#[must_use = "dropping a widget destroys it"]
pub struct ImageView {
    handle: NativeElement,
}

impl ImageView {
    /// An empty view. Errors off the UI thread or when the platform makes none.
    pub fn new() -> AureaResult<Self> {
        require_ui()?;
        let handle = unsafe { ng_platform_create_image_view() };

        if handle.is_null() {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(Self {
            handle: NativeElement::new(handle)
                .redraws(|h, _| unsafe { ng_platform_image_view_invalidate(h) }),
        })
    }

    /// Builder form of [`Self::load_from_path`].
    pub fn path(mut self, path: &str) -> AureaResult<Self> {
        self.load_from_path(path)?;
        Ok(self)
    }

    /// Builder form of [`Self::load_from_data`].
    pub fn data(mut self, data: &[u8]) -> AureaResult<Self> {
        self.load_from_data(data)?;
        Ok(self)
    }

    /// Builder form of [`Self::set_scaling`].
    pub fn scaling(mut self, scaling: ImageScaling) -> AureaResult<Self> {
        self.set_scaling(scaling)?;
        Ok(self)
    }

    /// A view showing the file at `path`.
    #[deprecated(since = "0.2.0", note = "use `ImageView::new()?.path(p)`")]
    pub fn with_path(path: &str) -> AureaResult<Self> {
        Self::new()?.path(path)
    }

    /// A view showing the image in `data`.
    #[deprecated(since = "0.2.0", note = "use `ImageView::new()?.data(bytes)`")]
    pub fn with_data(data: &[u8]) -> AureaResult<Self> {
        Self::new()?.data(data)
    }

    /// An empty view with a scaling mode.
    #[deprecated(since = "0.2.0", note = "use `ImageView::new()?.scaling(s)`")]
    pub fn with_scaling(scaling: ImageScaling) -> AureaResult<Self> {
        Self::new()?.scaling(scaling)
    }

    /// Shows the image file at `path`. Errors when it cannot be read or decoded; the old image stays.
    pub fn load_from_path(&mut self, path: &str) -> AureaResult<()> {
        let path = c_text(path)?;
        let result =
            unsafe { ng_platform_image_view_load_from_path(self.handle.live()?, path.as_ptr()) };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }

    /// Shows the encoded image in `data`, such as PNG or JPEG bytes. Errors when it cannot be
    /// decoded; the old image stays.
    pub fn load_from_data(&mut self, data: &[u8]) -> AureaResult<()> {
        let result = unsafe {
            ng_platform_image_view_load_from_data(
                self.handle.live()?,
                data.as_ptr(),
                u32::try_from(data.len()).map_err(|_| AureaError::ElementOperationFailed)?,
            )
        };

        if result != 0 {
            return Err(AureaError::ElementOperationFailed);
        }

        Ok(())
    }

    /// The shown image's size in pixels, upright after any EXIF rotation, or `None` when empty.
    pub fn image_size(&self) -> Option<Size<u32>> {
        let (mut width, mut height) = (0, 0);
        let result = unsafe {
            ng_platform_image_view_get_size(self.handle.handle(), &mut width, &mut height)
        };
        (result == 0).then_some(Size::new(width, height))
    }

    /// Sets how the image is scaled to the view.
    pub fn set_scaling(&mut self, scaling: ImageScaling) -> AureaResult<()> {
        unsafe {
            ng_platform_image_view_set_scaling(self.handle.live()?, scaling as i32);
        }
        Ok(())
    }
}

impl Element for ImageView {
    fn native(&self) -> &NativeElement {
        &self.handle
    }
}

opaque_debug! {
    [] ImageView, "ImageView" { handle }
}

// libtest is off the main thread, which Apple needs
#[cfg(all(test, not(target_vendor = "apple")))]
mod tests {
    use super::*;
    use crate::Window;

    const PNG_3X2: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 3, 0, 0, 0, 2, 8, 2,
        0, 0, 0, 18, 22, 241, 77, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 96, 192, 4, 0, 0, 20,
        0, 1, 238, 90, 105, 9, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    const JPEG_4X2_TURNED: &[u8] = &[
        255, 216, 255, 224, 0, 16, 74, 70, 73, 70, 0, 1, 1, 0, 0, 1, 0, 1, 0, 0, 255, 225, 0, 34,
        69, 120, 105, 102, 0, 0, 77, 77, 0, 42, 0, 0, 0, 8, 0, 1, 1, 18, 0, 3, 0, 0, 0, 1, 0, 6, 0,
        0, 0, 0, 0, 0, 255, 219, 0, 67, 0, 16, 11, 12, 14, 12, 10, 16, 14, 13, 14, 18, 17, 16, 19,
        24, 40, 26, 24, 22, 22, 24, 49, 35, 37, 29, 40, 58, 51, 61, 60, 57, 51, 56, 55, 64, 72, 92,
        78, 64, 68, 87, 69, 55, 56, 80, 109, 81, 87, 95, 98, 103, 104, 103, 62, 77, 113, 121, 112,
        100, 120, 92, 101, 103, 99, 255, 219, 0, 67, 1, 17, 18, 18, 24, 21, 24, 47, 26, 26, 47, 99,
        66, 56, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 255, 192, 0, 17, 8, 0, 2, 0, 4, 3, 1, 34, 0, 2, 17, 1, 3, 17,
        1, 255, 196, 0, 21, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5, 255, 196, 0,
        20, 16, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 196, 0, 21, 1, 1, 1, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 6, 255, 196, 0, 20, 17, 1, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 255, 218, 0, 12, 3, 1, 0, 2, 17, 3, 17, 0, 63, 0, 142, 0, 42, 135,
        255, 217,
    ];

    #[test]
    #[ignore = "creates a native widget; run with --ignored"]
    fn images_report_their_upright_size() -> AureaResult<()> {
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

    #[cfg(all(test, feature = "widgets", target_os = "linux"))]
    mod gtk {
        use super::*;
        use crate::elements::widgets::tests::bmp;
        use crate::elements::widgets::tests::gtk::settle;
        use crate::elements::*;
        use crate::{AureaResult, Window};
        use std::os::raw::{c_int, c_void};

        unsafe extern "C" {
            fn gtk_widget_get_allocated_width(widget: *mut c_void) -> c_int;
            fn gtk_widget_get_allocated_height(widget: *mut c_void) -> c_int;
            fn gtk_widget_draw(widget: *mut c_void, cr: *mut c_void);
            fn cairo_image_surface_create(format: c_int, w: c_int, h: c_int) -> *mut c_void;
            fn cairo_create(surface: *mut c_void) -> *mut c_void;
            fn cairo_destroy(cr: *mut c_void);
            fn cairo_surface_flush(surface: *mut c_void);
            fn cairo_surface_destroy(surface: *mut c_void);
            fn cairo_image_surface_get_data(surface: *mut c_void) -> *mut u8;
            fn cairo_image_surface_get_stride(surface: *mut c_void) -> c_int;
        }

        fn render(widget: *mut c_void) -> (Vec<u32>, usize, usize) {
            unsafe {
                let w = gtk_widget_get_allocated_width(widget);
                let h = gtk_widget_get_allocated_height(widget);
                let surface = cairo_image_surface_create(0, w, h);
                let cr = cairo_create(surface);
                gtk_widget_draw(widget, cr);
                cairo_destroy(cr);
                cairo_surface_flush(surface);
                let stride =
                    usize::try_from(cairo_image_surface_get_stride(surface)).unwrap_or(0) / 4;
                let (w, h) = (
                    usize::try_from(w).unwrap_or(0),
                    usize::try_from(h).unwrap_or(0),
                );
                let data = cairo_image_surface_get_data(surface).cast::<u32>();
                let pixels = (0..h)
                    .flat_map(|y| (0..w).map(move |x| *data.add(y * stride + x)))
                    .collect();
                cairo_surface_destroy(surface);
                (pixels, w, h)
            }
        }

        #[test]
        #[ignore = "needs a display; run with --ignored"]
        fn an_image_keeps_its_aspect() -> AureaResult<()> {
            let mut window = Window::new("image", (400, 300))?;
            let view = ImageView::new()?.data(&bmp(40, 20, [0, 0, 255]))?;
            let v = view.handle();
            let mut root = Stack::new(Axis::Column)?;
            root.add_weighted(view, 1.0)?;
            window.set_content(root)?;
            settle(&window);
            let (pixels, w, h) = render(v);
            let at = |x: usize, y: usize| pixels[y * w + x];
            assert_eq!(at(w / 2, h / 2), 0xFFFF_0000, "no image in the middle");
            let reach = h.min(w / 2) / 4;
            assert!(
                reach > 10 && at(w / 2, h / 2 + reach) == 0xFFFF_0000,
                "not scaled"
            );
            let bar = if w > 2 * h {
                at(1, h / 2)
            } else {
                at(w / 2, 1)
            };
            assert_eq!(bar >> 24, 0, "the image covers the letterbox");
            Ok(())
        }
    }

    #[cfg(all(test, feature = "widgets", target_os = "windows"))]
    mod win32 {
        use super::*;
        use crate::elements::widgets::tests::bmp;
        use crate::{AureaResult, Window};
        use std::os::raw::c_void;
        use std::ptr::null_mut;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetDC(hwnd: *mut c_void) -> *mut c_void;
            fn ReleaseDC(hwnd: *mut c_void, dc: *mut c_void) -> i32;
            fn SendMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
        }

        #[link(name = "gdi32")]
        unsafe extern "system" {
            fn CreateCompatibleDC(dc: *mut c_void) -> *mut c_void;
            fn CreateCompatibleBitmap(dc: *mut c_void, w: i32, h: i32) -> *mut c_void;
            fn SelectObject(dc: *mut c_void, object: *mut c_void) -> *mut c_void;
            fn GetPixel(dc: *mut c_void, x: i32, y: i32) -> u32;
            fn DeleteObject(object: *mut c_void) -> i32;
            fn DeleteDC(dc: *mut c_void) -> i32;
        }

        const WM_PRINTCLIENT: u32 = 0x0318;
        const PRF_CLIENT: isize = 4;

        #[test]
        #[ignore = "creates native windows; run with --ignored"]
        fn an_image_keeps_its_aspect() -> AureaResult<()> {
            let _window = Window::new("image", (400, 300))?;
            let view = ImageView::new()?.data(&bmp(40, 20, [0, 0, 255]))?;
            let pixel = |x, y| unsafe {
                let dc = CreateCompatibleDC(null_mut());
                let screen = GetDC(null_mut());
                let bitmap = CreateCompatibleBitmap(screen, 200, 150);
                ReleaseDC(null_mut(), screen);
                let old = SelectObject(dc, bitmap);
                SendMessageW(view.handle(), WM_PRINTCLIENT, dc as usize, PRF_CLIENT);
                let color = GetPixel(dc, x, y);
                SelectObject(dc, old);
                DeleteObject(bitmap);
                DeleteDC(dc);
                color
            };
            assert_eq!(pixel(100, 75), 0x0000_00FF, "no image in the middle");
            assert_ne!(pixel(100, 5), 0x0000_00FF, "stretched over the letterbox");
            Ok(())
        }
    }
}
