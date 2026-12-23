//! The one axis type, for native containers and canvas layout.

/// Which way a row of things runs: side by side, or one above the other. Stacks, split views,
/// dividers, flex containers and dock splits use it. Not `non_exhaustive`: a plane has these two.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Axis {
    /// Side by side: left to right, or right to left when the container is RTL.
    #[default]
    Row,
    /// One above the other, top to bottom.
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
