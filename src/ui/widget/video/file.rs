//! Video files read a part at a time.

use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aurea_media::{Error, Source};

use crate::AureaResult;
use crate::image::file_error;

/// Where a file is, to be opened for each of its tracks.
#[derive(Clone)]
pub(super) enum Place {
    Path(PathBuf),
    Bytes(Arc<[u8]>),
}

impl Place {
    pub(super) fn open(&self) -> AureaResult<Input> {
        match self {
            Self::Path(path) => Input::file(path),
            Self::Bytes(bytes) => Ok(Input::Bytes(Arc::clone(bytes))),
        }
    }
}

pub(super) enum Input {
    File(File),
    Bytes(Arc<[u8]>),
}

impl Input {
    fn file(path: &Path) -> AureaResult<Self> {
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
