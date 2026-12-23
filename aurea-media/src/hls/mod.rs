//! HLS: streams told by playlists, in several qualities.
//!
//! With the `std` feature, `Stream` plays one, and the app only loads what it asks for.

#[cfg(feature = "std")]
mod aes;
#[cfg(feature = "std")]
mod line;
#[cfg(feature = "std")]
mod player;
mod playlist;
mod url;

#[cfg(feature = "std")]
pub use player::{Quality, Stream};
pub use playlist::{Key, Main, Media, Part, Place, Playlist, Rendition, Variant};
