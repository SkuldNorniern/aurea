//! What each tab shows: [`DockTab`] as data, or the closures of a [`DockView`](super::DockView).

use super::view::TabMarks;
use crate::ui::paint::IconSource;

/// The title and marks of one panel's tab, for [`DockView::tabs`](super::DockView::tabs).
///
/// ```
/// use aurea::ui::DockTab;
///
/// let tabs = [DockTab::new(1, "Layers"), DockTab::new(2, "Brushes").dirty(true)];
/// ```
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
#[must_use]
pub struct DockTab<'a, P> {
    /// The panel this is the tab of.
    pub panel: P,
    /// The tab's text.
    pub title: &'a str,
    /// It has unsaved changes: a dot shows where its close button is.
    pub dirty: bool,
    /// Drawn before the title.
    pub icon: Option<IconSource<'a>>,
}

impl<'a, P> DockTab<'a, P> {
    /// The tab of `panel`, titled `title`.
    pub const fn new(panel: P, title: &'a str) -> Self {
        Self {
            panel,
            title,
            dirty: false,
            icon: None,
        }
    }

    /// Marks it as having unsaved changes.
    pub fn dirty(mut self, dirty: bool) -> Self {
        self.dirty = dirty;
        self
    }

    /// Draws `icon` before the title.
    pub fn icon(mut self, icon: impl Into<IconSource<'a>>) -> Self {
        self.icon = Some(icon.into());
        self
    }
}

/// Where the view reads a tab from. A panel with no [`DockTab`] has an empty title.
pub(super) enum TabSource<'s, 't: 's, 'd, P> {
    Data(&'s [DockTab<'d, P>]),
    Calls {
        title: &'s dyn Fn(P) -> &'t str,
        marks: &'s TabMarks<'d, P>,
    },
}

impl<P: Copy + PartialEq> TabSource<'_, '_, '_, P> {
    fn tab(tabs: &[DockTab<'_, P>], panel: P) -> Option<usize> {
        tabs.iter().position(|tab| tab.panel == panel)
    }

    pub(super) fn title(&self, panel: P) -> &str {
        match self {
            Self::Data(tabs) => Self::tab(tabs, panel).map_or("", |at| tabs[at].title),
            Self::Calls { title, .. } => title(panel),
        }
    }

    pub(super) fn dirty(&self, panel: P) -> bool {
        match self {
            Self::Data(tabs) => Self::tab(tabs, panel).is_some_and(|at| tabs[at].dirty),
            Self::Calls { marks, .. } => marks.dirty(panel),
        }
    }

    pub(super) fn icon(&self, panel: P) -> Option<IconSource<'_>> {
        match self {
            Self::Data(tabs) => Self::tab(tabs, panel).and_then(|at| tabs[at].icon),
            Self::Calls { marks, .. } => marks.icon(panel),
        }
    }
}
