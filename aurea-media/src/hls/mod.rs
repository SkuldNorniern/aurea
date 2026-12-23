//! HLS: streams told by playlists, in several qualities.

mod playlist;
mod url;

pub use playlist::{Key, Main, Media, Part, Place, Playlist, Rendition, Variant};
