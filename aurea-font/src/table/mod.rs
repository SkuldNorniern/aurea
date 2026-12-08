//! The tables a face is read from, one module each. [`Font`](crate::Font) gives each one by its
//! tag.

pub mod cbdt;
pub mod cff;
pub mod cmap;
pub mod colr;
pub mod cpal;
pub mod fvar;
pub mod glyf;
pub mod gsub;
pub mod gvar;
pub mod head;
pub mod hhea;
pub mod hmtx;
pub mod maxp;
pub mod name;
pub mod os2;
pub mod post;
pub mod sbix;
pub(crate) mod variation;
