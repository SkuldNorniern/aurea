//! What there is to choose from in a file.

use alloc::string::String;
use alloc::vec::Vec;

use crate::source::Source;
use crate::{Error, Track, mp4, webm};

/// What people choose a track by.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Label {
    /// Its name. Empty when it has none.
    pub name: String,
    /// The language, such as `en-GB` or `deu`, when told.
    pub language: Option<String>,
    /// Whether it is meant for those who do not choose.
    pub is_default: bool,
}

/// The tracks of an MP4 or WebM file, those in a codec this crate knows.
///
/// ```no_run
/// use aurea_media::{Tracks, subtitles::Subtitles};
///
/// # fn f(file: &[u8]) -> Result<(), aurea_media::Error> {
/// let tracks = Tracks::read(file)?;
/// let is_german = |label: &aurea_media::Label| label.language.as_deref() == Some("deu");
/// if let Some(index) = tracks.subtitles.iter().position(is_german) {
///     let subtitles = Subtitles::from_file(file, index)?;
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Tracks {
    /// Those of sound.
    pub sounds: Vec<Label>,
    /// Those of text.
    pub subtitles: Vec<Label>,
}

impl Tracks {
    /// Reads what the file tells of its tracks.
    ///
    /// # Errors
    ///
    /// [`Error::Damaged`] when it is no such file.
    pub fn read(mut source: impl Source) -> Result<Self, Error> {
        let labels = if webm::is_in(&mut source)? {
            webm::labels
        } else {
            mp4::labels
        };
        Ok(Self {
            sounds: labels(&mut source, Track::Sound)?,
            subtitles: labels(&mut source, Track::Subtitles)?,
        })
    }
}
