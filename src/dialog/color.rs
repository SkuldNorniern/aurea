//! The colour chooser.

use super::{NG_ERROR_UNSUPPORTED, ng_platform_color_dialog};
use crate::ffi::c_title;
use crate::render::Color;
use crate::{AureaError, AureaResult, Window};
use std::ffi::{c_int, c_uint};

/// A colour chooser to set up, then show with [`show`](Self::show).
#[must_use = "a chooser shows only when asked to"]
#[derive(Clone, Debug)]
pub struct ColorDialog {
    title: String,
    start: Color,
    alpha: bool,
}

impl Default for ColorDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl ColorDialog {
    /// Starts at opaque black, with the alpha option off.
    pub fn new() -> Self {
        Self {
            title: String::new(),
            start: Color::rgb(0, 0, 0),
            alpha: false,
        }
    }

    /// The window title.
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    /// The colour shown first.
    pub fn color(mut self, start: Color) -> Self {
        self.start = start;
        self
    }

    /// Lets the person pick opacity where the platform can. Windows has no opacity in its
    /// chooser, so it ignores this and returns the starting colour's alpha.
    pub fn alpha(mut self, alpha: bool) -> Self {
        self.alpha = alpha;
        self
    }

    /// Shows the chooser over `window`, and waits for the person to pick. `None` when they cancel,
    /// including by closing the chooser.
    ///
    /// ```rust,no_run
    /// use aurea::{Color, dialog::ColorDialog};
    ///
    /// # fn main() -> aurea::AureaResult<()> {
    /// let window = aurea::Window::new("Paint", (640, 480))?;
    /// if let Some(color) = ColorDialog::new()
    ///     .title("Brush colour")
    ///     .color(Color::rgb(255, 0, 0))
    ///     .show(&window)?
    /// {
    ///     println!("{color:?}");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn show(self, window: &Window) -> AureaResult<Option<Color>> {
        let title = c_title(self.title)?;
        let mut picked: c_uint = 0;
        let answer = unsafe {
            ng_platform_color_dialog(
                window.handle(),
                title.as_ptr(),
                argb_of(self.start),
                c_int::from(self.alpha),
                &mut picked,
            )
        };
        match answer {
            1 => Ok(Some(color_of(picked))),
            0 => Ok(None),
            NG_ERROR_UNSUPPORTED => Err(AureaError::unsupported("color_dialog")),
            code => Err(AureaError::PlatformError(code)),
        }
    }
}

fn argb_of(color: Color) -> c_uint {
    u32::from_be_bytes([color.a, color.r, color.g, color.b])
}

fn color_of(argb: c_uint) -> Color {
    let [a, r, g, b] = argb.to_be_bytes();
    Color::rgba(r, g, b, a)
}

#[cfg(test)]
#[cfg(feature = "dialog")]
mod tests {
    use super::*;

    #[test]
    fn argb_words_come_back_as_colours() {
        assert_eq!(color_of(0x4411_2233), Color::rgba(0x11, 0x22, 0x33, 0x44));
        assert_eq!(color_of(0x00FF_8000), Color::rgba(0xFF, 0x80, 0x00, 0x00));
        let c = Color::rgba(9, 8, 7, 6);
        assert_eq!(color_of(argb_of(c)), c);
    }
}
