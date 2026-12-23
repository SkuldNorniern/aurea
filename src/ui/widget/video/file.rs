//! Video files read a part at a time.

use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use aurea_media::{Error, Source};
use aurea_video::Error as DecodeError;

use super::VideoSource;
use super::gpu::Gpu;
use super::mp4::Mp4;
use super::webm::Webm;
use crate::image::{file_error, limit_error};
use crate::{AureaError, AureaResult};

pub(super) enum Input {
    File(File),
    Bytes(Arc<[u8]>),
}

impl Input {
    pub(super) fn file(path: &Path) -> AureaResult<Self> {
        let file = File::open(path).map_err(|error| file_error(path, &error))?;
        Ok(Self::File(file))
    }
}

impl Source for Input {
    fn read_at(&mut self, at: u64, out: &mut [u8]) -> Result<usize, Error> {
        let file = match self {
            Self::Bytes(bytes) => return bytes.read_at(at, out),
            Self::File(file) => file,
        };
        file.seek(SeekFrom::Start(at)).map_err(|_| Error::Damaged)?;
        let mut len = 0;
        while len < out.len() {
            match file.read(&mut out[len..]) {
                Ok(0) => break,
                Ok(read) => len += read,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) => return Err(Error::Damaged),
            }
        }
        Ok(len)
    }
}

/// The video in `input`, in the format its first bytes tell.
pub(super) fn open(mut input: Input, gpu: Gpu) -> AureaResult<Box<dyn VideoSource>> {
    /// What WebM starts with.
    const EBML: [u8; 4] = [0x1A, 0x45, 0xDF, 0xA3];
    let mut head = [0; 4];
    input.read_at(0, &mut head).map_err(video_error)?;
    if head == EBML {
        Ok(Box::new(Webm::new(input, gpu)?))
    } else {
        Ok(Box::new(Mp4::new(input, gpu)?))
    }
}

pub(super) fn video_error(error: Error) -> AureaError {
    match error {
        Error::TooLarge => limit_error(),
        Error::Unsupported => AureaError::unsupported("video_codec"),
        _ => AureaError::ElementOperationFailed,
    }
}

pub(super) fn decode_error(error: DecodeError) -> AureaError {
    match error {
        DecodeError::TooLarge => limit_error(),
        DecodeError::Unsupported => AureaError::unsupported("video_codec"),
        _ => AureaError::ElementOperationFailed,
    }
}
