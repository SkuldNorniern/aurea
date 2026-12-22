/// A width and a height. `Size` is logical pixels (`f32`), `Size<u32>` physical pixels, and
/// `Size<f64>` real units such as millimetres.
///
/// ```
/// use aurea_raster::geometry::size::Size;
///
/// let page: Size<f64> = Size::new(210.0, 297.0);
/// assert_eq!(page, (210.0, 297.0).into());
/// assert!(Size::<u32>::default().is_empty());
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Size<T = f32> {
    /// Horizontal extent.
    pub width: T,
    /// Vertical extent.
    pub height: T,
}

impl<T> Size<T> {
    /// A size of `width` by `height`.
    pub const fn new(width: T, height: T) -> Self {
        Self { width, height }
    }
}

impl<T: Copy + Default + PartialOrd> Size<T> {
    /// Whether the width or the height is 0 or less, or not a number.
    pub fn is_empty(self) -> bool {
        let zero = T::default();
        !(self.width > zero && self.height > zero)
    }
}

impl<T> From<(T, T)> for Size<T> {
    fn from((width, height): (T, T)) -> Self {
        Self { width, height }
    }
}

impl<T: PartialEq> PartialEq<(T, T)> for Size<T> {
    fn eq(&self, other: &(T, T)) -> bool {
        self.width == other.0 && self.height == other.1
    }
}

impl<T> From<Size<T>> for (T, T) {
    fn from(size: Size<T>) -> Self {
        (size.width, size.height)
    }
}
