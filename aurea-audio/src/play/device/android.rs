//! Android: AAudio, which Android 8 and later have.

use std::ffi::c_void;
use std::mem::transmute;
use std::ptr::{self, NonNull};
use std::time::Duration;

use super::library::{Library, functions};
use super::{HELD, Lost};
use crate::play::{Frame, RATE};

/// How long a stream that works makes room at the latest, in ns.
const LIMIT: i64 = 2_000_000_000;

functions!(AAudio {
    new: c"AAudio_createStreamBuilder" fn(*mut *mut c_void) -> i32,
    set_rate: c"AAudioStreamBuilder_setSampleRate" fn(*mut c_void, i32),
    set_channels: c"AAudioStreamBuilder_setChannelCount" fn(*mut c_void, i32),
    set_format: c"AAudioStreamBuilder_setFormat" fn(*mut c_void, i32),
    set_size: c"AAudioStreamBuilder_setBufferCapacityInFrames" fn(*mut c_void, i32),
    open: c"AAudioStreamBuilder_openStream" fn(*mut c_void, *mut *mut c_void) -> i32,
    delete: c"AAudioStreamBuilder_delete" fn(*mut c_void) -> i32,
    start: c"AAudioStream_requestStart" fn(*mut c_void) -> i32,
    write: c"AAudioStream_write" fn(*mut c_void, *const c_void, i32, i64) -> i32,
    written: c"AAudioStream_getFramesWritten" fn(*mut c_void) -> i64,
    read: c"AAudioStream_getFramesRead" fn(*mut c_void) -> i64,
    close: c"AAudioStream_close" fn(*mut c_void) -> i32,
});

pub(super) struct Speaker {
    audio: AAudio,
    stream: NonNull<c_void>,
}

impl Speaker {
    pub(super) fn open() -> Result<Self, Lost> {
        let library = Library::open(c"libaaudio.so").ok_or(Lost)?;
        let audio = AAudio::find(&library).ok_or(Lost)?;
        let frames = i32::try_from(HELD.as_millis()).unwrap_or(0) * (RATE / 1000).cast_signed();
        let (mut builder, mut stream) = (ptr::null_mut(), ptr::null_mut());
        // SAFETY: the builder and the stream are written to where they are asked for, and used
        // only when the calls went well.
        unsafe {
            if (audio.new)(&mut builder) != 0 {
                return Err(Lost);
            }
            (audio.set_rate)(builder, RATE.cast_signed());
            (audio.set_channels)(builder, 2);
            // floats
            (audio.set_format)(builder, 2);
            (audio.set_size)(builder, frames);
            let status = (audio.open)(builder, &mut stream);
            (audio.delete)(builder);
            let stream = NonNull::new(stream).filter(|_| status == 0).ok_or(Lost)?;
            let speaker = Self { audio, stream };
            if (audio.start)(stream.as_ptr()) == 0 {
                Ok(speaker)
            } else {
                Err(Lost)
            }
        }
    }

    pub(super) fn write(&mut self, mut frames: &[Frame]) -> Result<Duration, Lost> {
        let (audio, stream) = (&self.audio, self.stream.as_ptr());
        while !frames.is_empty() {
            let count = i32::try_from(frames.len()).unwrap_or(i32::MAX);
            // SAFETY: the stream is open, and reads `count` frames.
            let written = unsafe { (audio.write)(stream, frames.as_ptr().cast(), count, LIMIT) };
            // less than none is an error, such as headphones pulled out
            let written = usize::try_from(written).ok().filter(|count| *count > 0);
            frames = frames.get(written.ok_or(Lost)?..).unwrap_or(&[]);
        }
        // SAFETY: the stream is open.
        let left = unsafe { (audio.written)(stream) - (audio.read)(stream) };
        let left = u32::try_from(left).unwrap_or(0);
        Ok(Duration::from_secs_f64(f64::from(left) / f64::from(RATE)))
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        // SAFETY: it is open, and not used after this.
        unsafe { (self.audio.close)(self.stream.as_ptr()) };
    }
}
