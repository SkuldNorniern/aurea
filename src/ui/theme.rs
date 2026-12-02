//! How the canvas widgets look: colours, type, shape and motion.

use crate::render::{Color, Font, FontWeight};

/// The colours widgets are drawn in.
///
/// ```
/// use aurea::ui::Palette;
///
/// let palette = Palette::dark();
/// assert_ne!(palette.background, Palette::light().background);
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// Behind everything.
    pub background: Color,
    /// Panels and cards on the background.
    pub surface: Color,
    /// Controls at rest: buttons, tracks, fields.
    pub raised: Color,
    /// A control under the pointer.
    pub hover: Color,
    /// A control held down.
    pub pressed: Color,
    /// Outlines of controls and dividers.
    pub border: Color,
    /// Primary text.
    pub text: Color,
    /// Secondary text: values, hints.
    pub dim: Color,
    /// Placeholders and disabled text.
    pub faint: Color,
    /// The main action, a picked option, an on switch.
    pub accent: Color,
    /// Text and marks drawn on the accent.
    pub on_accent: Color,
    /// Something that cannot be undone.
    pub danger: Color,
    /// Something that went right.
    pub success: Color,
    /// Needs a look, not yet wrong.
    pub warning: Color,
    /// The ring around what the keyboard is on.
    pub focus: Color,
    /// Selected text behind the glyphs.
    pub selection: Color,
    /// The moving part of a switch or a slider.
    pub knob: Color,
    /// Under what floats: knobs, tooltips.
    pub shadow: Color,
}

/// How fast eased values move, per second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    /// Speed of the hover highlight.
    pub hover: f32,
    /// Speed of the press highlight.
    pub press: f32,
    /// Speed of the release back to rest.
    pub release: f32,
    /// Switches, segment highlights and knobs sliding.
    pub slide: f32,
    /// Speed of the focus ring.
    pub focus: f32,
}

/// The heights a layout reads from the theme, so they grow together for fingers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sizes {
    /// A row in a list or panel.
    pub row: f32,
    /// A dock's tab strip.
    pub tab: f32,
    /// A toolbar or app bar.
    pub toolbar: f32,
    /// A thin strip of controls, such as a modifier row.
    pub strip: f32,
}

impl Default for Sizes {
    fn default() -> Self {
        Self {
            row: 26.0,
            tab: 28.0,
            toolbar: 36.0,
            strip: 28.0,
        }
    }
}

/// Everything a widget needs to know to draw itself.
///
/// ```
/// use aurea::ui::{Palette, Theme};
///
/// let theme = Theme::new(Palette::light());
/// let body = theme.font(theme.text_size);
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    /// Colours.
    pub palette: Palette,
    /// The font family for every widget's text. Empty means `Sans`.
    pub font_family: String,
    /// Body text, in logical pixels.
    pub text_size: f32,
    /// Values, hints and tooltips.
    pub small_size: f32,
    /// A control's height when the layout does not say.
    pub control_height: f32,
    /// The heights of what holds controls.
    pub sizes: Sizes,
    /// Corner radius of buttons, fields and cards.
    pub radius: f32,
    /// Space between a control's edge and its content.
    pub padding: f32,
    /// Outline width in pixels.
    pub border_width: f32,
    /// Focus ring width in pixels.
    pub focus_width: f32,
    /// How opaque a disabled widget is drawn.
    pub disabled_alpha: f32,
    /// Speeds of eased values.
    pub motion: Motion,
    /// Whether a text field's caret blinks.
    pub caret_blink: bool,
}

impl Palette {
    /// Light text on near-black, a soft blue accent.
    pub const fn dark() -> Self {
        Self {
            background: Color::rgb(15, 17, 21),
            surface: Color::rgb(24, 27, 33),
            raised: Color::rgb(34, 38, 46),
            hover: Color::rgb(46, 51, 61),
            pressed: Color::rgb(56, 62, 74),
            border: Color::rgb(52, 57, 68),
            text: Color::rgb(226, 230, 236),
            dim: Color::rgb(134, 141, 153),
            faint: Color::rgb(86, 92, 104),
            accent: Color::rgb(118, 146, 255),
            on_accent: Color::rgb(12, 16, 32),
            danger: Color::rgb(238, 112, 104),
            success: Color::rgb(110, 205, 140),
            warning: Color::rgb(240, 190, 90),
            focus: Color::rgba(118, 146, 255, 170),
            selection: Color::rgba(118, 146, 255, 90),
            knob: Color::rgb(240, 242, 246),
            shadow: Color::rgba(0, 0, 0, 110),
        }
    }

    /// Dark text on white, a deeper blue accent.
    pub const fn light() -> Self {
        Self {
            background: Color::rgb(246, 247, 249),
            surface: Color::rgb(255, 255, 255),
            raised: Color::rgb(236, 238, 242),
            hover: Color::rgb(225, 228, 234),
            pressed: Color::rgb(212, 216, 224),
            border: Color::rgb(208, 212, 220),
            text: Color::rgb(24, 27, 33),
            dim: Color::rgb(92, 99, 112),
            faint: Color::rgb(150, 156, 168),
            accent: Color::rgb(56, 92, 230),
            on_accent: Color::rgb(255, 255, 255),
            danger: Color::rgb(206, 58, 50),
            success: Color::rgb(38, 150, 82),
            warning: Color::rgb(196, 130, 20),
            focus: Color::rgba(56, 92, 230, 150),
            selection: Color::rgba(56, 92, 230, 64),
            knob: Color::rgb(255, 255, 255),
            shadow: Color::rgba(16, 24, 40, 60),
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}

impl Theme {
    /// The default sizes and motion around `palette`.
    pub fn new(palette: Palette) -> Self {
        Self {
            palette,
            font_family: String::new(),
            text_size: 13.0,
            small_size: 11.0,
            control_height: 30.0,
            radius: 7.0,
            padding: 10.0,
            border_width: 1.0,
            focus_width: 2.0,
            disabled_alpha: 0.45,
            motion: Motion {
                hover: 18.0,
                press: 40.0,
                release: 8.0,
                slide: 14.0,
                focus: 20.0,
            },
            caret_blink: true,
            sizes: Sizes::default(),
        }
    }

    /// Sizes for fingers: 44 point controls and more room.
    ///
    /// ```
    /// use aurea::ui::Theme;
    ///
    /// let theme = Theme::light().touch();
    /// assert!(theme.control_height >= 44.0);
    /// ```
    pub fn touch(mut self) -> Self {
        self.control_height = self.control_height.max(44.0);
        self.sizes = Sizes {
            row: self.sizes.row.max(48.0),
            tab: self.sizes.tab.max(40.0),
            toolbar: self.sizes.toolbar.max(44.0),
            strip: self.sizes.strip.max(40.0),
        };
        self.padding = self.padding.max(14.0);
        self.text_size = self.text_size.max(15.0);
        self.small_size = self.small_size.max(13.0);
        self
    }

    /// The dark theme.
    pub fn dark() -> Self {
        Self::new(Palette::dark())
    }

    /// The light theme.
    pub fn light() -> Self {
        Self::new(Palette::light())
    }

    /// This theme with `accent` as its accent, the focus ring and the selection following it.
    ///
    /// ```
    /// use aurea::render::Color;
    /// use aurea::ui::Theme;
    ///
    /// let accent = Color::rgb(200, 80, 160);
    /// let theme = Theme::dark().with_accent(accent, Color::rgb(0, 0, 0));
    /// assert_eq!(theme.palette.accent, accent);
    /// assert_eq!(theme.palette.focus.with_alpha(255), accent);
    /// ```
    pub fn with_accent(mut self, accent: Color, on_accent: Color) -> Self {
        self.palette.accent = accent;
        self.palette.on_accent = on_accent;
        self.palette.focus = accent.with_alpha(self.palette.focus.a);
        self.palette.selection = accent.with_alpha(self.palette.selection.a);
        self
    }

    /// The system's monospace font at `size`.
    pub fn mono(&self, size: f32) -> Font {
        Font::monospace(size)
    }

    /// The theme's font at `size`.
    ///
    /// ```
    /// use aurea::ui::Theme;
    ///
    /// let font = Theme::dark().font(16.0);
    /// assert_eq!(font.size, 16.0);
    /// ```
    pub fn font(&self, size: f32) -> Font {
        Font::new(self.family(), size)
    }

    /// The theme's font at `size`, bold.
    pub fn bold(&self, size: f32) -> Font {
        Font::new(self.family(), size).with_weight(FontWeight::Bold)
    }

    fn family(&self) -> &str {
        if self.font_family.is_empty() {
            DEFAULT_FAMILY
        } else {
            &self.font_family
        }
    }
}

const DEFAULT_FAMILY: &str = "Sans";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touch_grows_only_what_is_small() {
        let theme = Theme::dark().touch();
        assert_eq!(theme.control_height, 44.0);
        let mut big = Theme::dark();
        big.control_height = 60.0;
        assert_eq!(big.touch().control_height, 60.0);
    }

    #[test]
    fn a_new_accent_carries_into_focus_and_selection() {
        let accent = Color::rgb(200, 80, 160);
        let theme = Theme::dark().with_accent(accent, Color::rgb(0, 0, 0));
        assert_eq!(theme.palette.focus.with_alpha(255), accent);
        assert_eq!(theme.palette.selection.with_alpha(255), accent);
    }

    #[test]
    fn the_palettes_differ_but_the_shape_is_shared() {
        let (dark, light) = (Theme::dark(), Theme::light());
        assert_ne!(dark.palette, light.palette);
        assert_eq!(dark.radius, light.radius);
        assert_eq!(dark.font(13.0).family, light.font(13.0).family);
    }
}
