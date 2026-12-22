//! How a dock looks: its style and which tabs show close buttons.

use super::DockMetrics;
use crate::render::{Color, Size};
use crate::ui::component::StateColors;
use crate::ui::paint::TextSize;
use crate::ui::theme::Theme;

/// Which tabs show their close button, when the dock has them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum CloseButtons {
    /// On every tab.
    #[default]
    Always,
    /// On the shown tab and the tab under the pointer.
    ActiveOrHovered,
}

/// How a dock looks.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct DockStyle {
    /// Width and height of a panel torn off the dock.
    pub tear_size: Size,
    /// Behind the panels.
    pub background: Color,
    /// Tab strip background.
    pub strip: Color,
    /// Tab fill by state.
    pub tab: StateColors,
    /// Fill of the shown tab.
    pub active_tab: Color,
    /// Inactive tab text.
    pub text: Color,
    /// Shown tab text.
    pub active_text: Color,
    /// The line under the shown tab, and the bar being dragged.
    pub accent: Color,
    /// Divider between groups.
    pub bar: Color,
    /// Where a dragged tab would land.
    pub preview: Color,
    /// Corner radius of tabs and panels.
    pub radius: f32,
    /// Space either side of a tab's title.
    pub tab_padding: f32,
    /// Widest a tab may be.
    pub max_tab: f32,
    /// Tab title size.
    pub text_size: TextSize,
    /// Strip height, gap and minimum part size.
    pub metrics: DockMetrics,
    /// Which tabs show close buttons, when the view has them.
    pub close_on: CloseButtons,
}

impl DockStyle {
    /// Default style from the theme.
    pub fn new(theme: &Theme) -> Self {
        let p = theme.palette;
        Self {
            tear_size: Size::new(280.0, 220.0),
            background: p.background,
            strip: p.background,
            tab: StateColors::new(p.hover.with_alpha(0), p.hover, p.pressed),
            active_tab: p.surface,
            text: p.dim,
            active_text: p.text,
            accent: p.accent,
            bar: p.border,
            preview: p.accent.fade(0.22),
            radius: theme.radius,
            tab_padding: 12.0,
            max_tab: 180.0,
            text_size: TextSize::Small,
            metrics: DockMetrics {
                strip: theme.sizes.tab,
                gap: 4.0,
                min_part: 64.0,
            },
            close_on: CloseButtons::Always,
        }
    }
}

crate::ui::builders::builders!(DockStyle {
    tear_size: Size,
    background: Color,
    strip: Color,
    tab: StateColors,
    active_tab: Color,
    text: Color,
    active_text: Color,
    accent: Color,
    bar: Color,
    preview: Color,
    radius: f32,
    tab_padding: f32,
    max_tab: f32,
    text_size: TextSize,
    metrics: DockMetrics,
    close_on: CloseButtons,
});
