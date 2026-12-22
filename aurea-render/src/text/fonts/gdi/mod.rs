//! Fonts from bytes handed to GDI too, so native Windows widgets find them.

#[cfg(not(all(windows, feature = "std")))]
mod off;
#[cfg(all(windows, feature = "std"))]
mod on;
#[cfg(not(all(windows, feature = "std")))]
pub(super) use off::expose;
#[cfg(all(windows, feature = "std"))]
pub(super) use on::expose;
