//! The one axis type, for native containers and canvas layout.

/// Layout direction of stacks, split views, dividers, flex containers and dock splits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Axis {
    /// Horizontal. Left to right, or right to left in an RTL container.
    #[default]
    Row,
    /// Vertical, top to bottom.
    Column,
}

#[allow(non_upper_case_globals)]
impl Axis {
    /// Old name of [`Axis::Row`].
    #[deprecated(since = "0.2.0", note = "use `Axis::Row`")]
    pub const Horizontal: Self = Self::Row;

    /// Old name of [`Axis::Column`].
    #[deprecated(since = "0.2.0", note = "use `Axis::Column`")]
    pub const Vertical: Self = Self::Column;
}
