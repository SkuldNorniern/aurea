//! Streams that load as they play, with what an app does for it.

mod dash;
mod indexed;
mod job;
mod line;
mod player;
mod text;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

use crate::Error;

pub(crate) use indexed::Indexed;
pub use job::Body;
pub use player::{Quality, Stream};

/// Bytes to load.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Request {
    /// The file they are in.
    pub url: String,
    /// Which bytes of it, all without. It is what the `Range` header of HTTP asks for, where the
    /// last byte is told and not the one after it.
    pub range: Option<Range<u64>>,
}

impl Request {
    pub(crate) fn new(url: &str) -> Self {
        Self {
            url: url.into(),
            range: None,
        }
    }
}

/// What was loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Response {
    /// The bytes asked for.
    pub data: Vec<u8>,
    /// Where they came from in the end, when that was another address.
    pub url: Option<String>,
}

impl Response {
    /// `data`, from the address asked for.
    pub fn new(data: impl Into<Vec<u8>>) -> Self {
        Self {
            data: data.into(),
            url: None,
        }
    }

    /// Tells that the request was sent on to `url`. The addresses in a playlist start from there.
    #[must_use]
    pub fn redirected(mut self, url: impl Into<String>) -> Self {
        self.url = Some(url.into());
        self
    }
}

/// Loads the parts of a stream, with the HTTP client of the app.
pub trait Loader: Send + 'static {
    /// Loads what `request` asks for, and returns when it is there. It is called on a thread of its
    /// own, again after a while when it fails.
    ///
    /// # Errors
    ///
    /// [`Error::NotLoaded`] when it cannot.
    fn load(&mut self, request: &Request) -> Result<Response, Error>;

    /// Loads a part, and gives its bytes to `body` as they come. Without this function, it
    /// [loads](Self::load) all of it first. In low-latency DASH the server sends a part while it is
    /// made.
    ///
    /// # Errors
    ///
    /// [`Error::NotLoaded`] when it cannot, and the error of [`Body::push`].
    fn load_into(&mut self, request: &Request, body: &mut Body) -> Result<(), Error> {
        body.take(self.load(request)?.data)
    }

    /// Another loader like this one, for a thread of its own. With it the picture, the sound and the
    /// subtitles load at once. Without this function, one part loads after the other, and
    /// low-latency DASH plays as other live streams do.
    fn another(&mut self) -> Option<Box<dyn Loader>> {
        None
    }

    /// Gives the key called `id`, for parts that are encrypted and do not tell where it is. An app
    /// that may play them has it, or asks the one who gives out the keys.
    ///
    /// # Errors
    ///
    /// [`Error::NoKey`] when there is none, as it is without this function.
    fn load_key(&mut self, id: [u8; 16]) -> Result<[u8; 16], Error> {
        let _ = id;
        Err(Error::NoKey)
    }
}
