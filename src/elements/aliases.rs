//! Old names, kept for one release.

use crate::elements;

/// Old name of [`Axis`](crate::elements::Axis). `Horizontal` is `Row`, `Vertical` is `Column`.
#[deprecated(since = "0.2.0", note = "use `aurea::elements::Axis`")]
pub type Orientation = elements::Axis;
/// Old name of [`Axis`](crate::elements::Axis). `Horizontal` is `Row`, `Vertical` is `Column`.
#[deprecated(since = "0.2.0", note = "use `aurea::elements::Axis`")]
pub type DividerOrientation = elements::Axis;
/// Old name of [`Axis`](crate::elements::Axis). `Horizontal` is `Row`, `Vertical` is `Column`.
#[deprecated(since = "0.2.0", note = "use `aurea::elements::Axis`")]
pub type SplitOrientation = elements::Axis;

/// Types the crate root and the prelude still name. A `pub use` cannot warn, a type alias does.
pub(crate) mod root {
    use crate::elements;

    #[cfg(feature = "widgets")]
    #[allow(deprecated)]
    pub use super::SplitOrientation;
    #[allow(deprecated)]
    pub use super::{DividerOrientation, Orientation};

    /// Old path of [`elements::Divider`](crate::elements::Divider).
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::Divider`")]
    pub type Divider = elements::Divider;

    /// Old path of [`elements::Stack`](crate::elements::Stack).
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::Stack`")]
    pub type Stack = elements::Stack;

    /// Old path of [`elements::Button`](crate::elements::Button).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::Button`")]
    pub type Button = elements::Button;

    /// Old path of [`elements::Checkbox`](crate::elements::Checkbox).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::Checkbox`")]
    pub type Checkbox = elements::Checkbox;

    /// Old path of [`elements::ComboBox`](crate::elements::ComboBox).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::ComboBox`")]
    pub type ComboBox = elements::ComboBox;

    /// Old path of [`elements::ImageView`](crate::elements::ImageView).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::ImageView`")]
    pub type ImageView = elements::ImageView;

    /// Old path of [`elements::Label`](crate::elements::Label).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::Label`")]
    pub type Label = elements::Label;

    /// Old path of [`elements::ProgressBar`](crate::elements::ProgressBar).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::ProgressBar`")]
    pub type ProgressBar = elements::ProgressBar;

    /// Old path of [`elements::RadioGroup`](crate::elements::RadioGroup).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::RadioGroup`")]
    pub type RadioGroup = elements::RadioGroup;

    /// Old path of [`elements::RowList`](crate::elements::RowList).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::RowList`")]
    pub type RowList = elements::RowList;

    /// Old path of [`elements::ScrollView`](crate::elements::ScrollView).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::ScrollView`")]
    pub type ScrollView = elements::ScrollView;

    /// Old path of [`elements::ScrollbarPolicy`](crate::elements::ScrollbarPolicy).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::ScrollbarPolicy`")]
    pub type ScrollbarPolicy = elements::ScrollbarPolicy;

    /// Old path of [`elements::SidebarList`](crate::elements::SidebarList).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::SidebarList`")]
    pub type SidebarList = elements::SidebarList;

    /// Old path of [`elements::Slider`](crate::elements::Slider).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::Slider`")]
    pub type Slider = elements::Slider;

    /// Old path of [`elements::Spacer`](crate::elements::Spacer).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::Spacer`")]
    pub type Spacer = elements::Spacer;

    /// Old path of [`elements::SpinBox`](crate::elements::SpinBox).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::SpinBox`")]
    pub type SpinBox = elements::SpinBox;

    /// Old path of [`elements::SplitView`](crate::elements::SplitView).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::SplitView`")]
    pub type SplitView = elements::SplitView;

    /// Old path of [`elements::TabBar`](crate::elements::TabBar).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::TabBar`")]
    pub type TabBar = elements::TabBar;

    /// Old path of [`elements::Table`](crate::elements::Table).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::Table`")]
    pub type Table = elements::Table;

    /// Old path of [`elements::TextEditor`](crate::elements::TextEditor).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::TextEditor`")]
    pub type TextEditor = elements::TextEditor;

    /// Old path of [`elements::TextField`](crate::elements::TextField).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::TextField`")]
    pub type TextField = elements::TextField;

    /// Old path of [`elements::TextView`](crate::elements::TextView).
    #[cfg(feature = "widgets")]
    #[deprecated(since = "0.2.0", note = "use `aurea::elements::TextView`")]
    pub type TextView = elements::TextView;
}
