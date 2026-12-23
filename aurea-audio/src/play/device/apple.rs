//! macOS and iOS: an audio queue, which moves to another speaker by itself.

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use super::{HELD, Lost};
use crate::play::{Frame, RATE};

/// How long a queue that works gives a buffer back at the latest.
const LIMIT: Duration = Duration::from_secs(2);

/// The frames in a buffer: 10 ms.
const PART: u32 = RATE / 100;

/// How many buffers there are.
const COUNT: usize = HELD.as_millis() as usize / 10;

/// The bytes of a frame.
const SIZE: u32 = 8;

/// `AudioStreamBasicDescription`.
#[repr(C)]
struct Format {
    rate: f64,
    id: u32,
    flags: u32,
    packet_bytes: u32,
    packet_frames: u32,
    frame_bytes: u32,
    channels: u32,
    bits: u32,
    reserved: u32,
}

/// `AudioQueueBuffer`.
#[repr(C)]
struct Buffer {
    capacity: u32,
    data: *mut c_void,
    len: u32,
    user: *mut c_void,
    packet_capacity: u32,
    packets: *mut c_void,
    packet_count: u32,
}

/// `AudioTimeStamp`.
#[repr(C)]
#[derive(Default)]
struct TimeStamp {
    sample: f64,
    host: u64,
    scale: f64,
    word: u64,
    smpte: [u32; 6],
    flags: u32,
    reserved: u32,
}

type Queue = *mut c_void;
type Output = extern "C" fn(*mut c_void, Queue, *mut Buffer);

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioQueueNewOutput(
        format: *const Format,
        output: Output,
        user: *mut c_void,
        run_loop: *const c_void,
        mode: *const c_void,
        flags: u32,
        queue: *mut Queue,
    ) -> i32;
    fn AudioQueueAllocateBuffer(queue: Queue, len: u32, buffer: *mut *mut Buffer) -> i32;
    fn AudioQueueEnqueueBuffer(
        queue: Queue,
        buffer: *mut Buffer,
        count: u32,
        packets: *const c_void,
    ) -> i32;
    fn AudioQueueStart(queue: Queue, at: *const TimeStamp) -> i32;
    fn AudioQueueGetCurrentTime(
        queue: Queue,
        timeline: *const c_void,
        time: *mut TimeStamp,
        broken: *mut u8,
    ) -> i32;
    fn AudioQueueDispose(queue: Queue, at_once: u8) -> i32;
}

/// The buffers that are not in the queue.
#[derive(Default)]
struct Free {
    buffers: Mutex<Vec<Spare>>,
    changed: Condvar,
}

struct Spare(NonNull<Buffer>);

// SAFETY: a buffer is used by whoever holds its `Spare`, one at a time.
unsafe impl Send for Spare {}

extern "C" fn give_back(user: *mut c_void, _: Queue, buffer: *mut Buffer) {
    // SAFETY: `user` is the `Free` of the speaker, which outlives its queue.
    let free = unsafe { &*user.cast::<Free>() };
    if let Some(buffer) = NonNull::new(buffer) {
        let buffers = free.buffers.lock();
        let mut buffers = buffers.unwrap_or_else(PoisonError::into_inner);
        buffers.push(Spare(buffer));
        free.changed.notify_one();
    }
}

fn check(status: i32) -> Result<(), Lost> {
    if status == 0 { Ok(()) } else { Err(Lost) }
}

pub(super) struct Speaker {
    queue: Queue,
    free: Box<Free>,
    /// The frames given to the queue.
    sent: u64,
    is_started: bool,
}

impl Speaker {
    pub(super) fn open() -> Result<Self, Lost> {
        let format = Format {
            rate: f64::from(RATE),
            id: u32::from_be_bytes(*b"lpcm"),
            // packed floats
            flags: 1 | 8,
            packet_bytes: SIZE,
            packet_frames: 1,
            frame_bytes: SIZE,
            channels: 2,
            bits: 32,
            reserved: 0,
        };
        let mut speaker = Self {
            queue: ptr::null_mut(),
            free: Box::default(),
            sent: 0,
            is_started: false,
        };
        let user = ptr::from_ref(&*speaker.free).cast_mut().cast();
        // SAFETY: the format is only read during the call, and `user` lives until the queue is
        // disposed of. Without a run loop it calls back on a thread of its own.
        check(unsafe {
            AudioQueueNewOutput(
                &format,
                give_back,
                user,
                ptr::null(),
                ptr::null(),
                0,
                &mut speaker.queue,
            )
        })?;
        for _ in 0..COUNT {
            let mut buffer = ptr::null_mut();
            // SAFETY: the queue is there, and owns the buffer it gives.
            check(unsafe { AudioQueueAllocateBuffer(speaker.queue, PART * SIZE, &mut buffer) })?;
            give_back(user, speaker.queue, buffer);
        }
        Ok(speaker)
    }

    pub(super) fn write(&mut self, frames: &[Frame]) -> Result<Duration, Lost> {
        for frames in frames.chunks(PART as usize) {
            let buffer = self.free_buffer()?;
            // SAFETY: the buffer is not in the queue and nobody else has it, and it has room for
            // `PART` frames.
            unsafe {
                let buffer = &mut *buffer.0.as_ptr();
                buffer.len = u32::try_from(size_of_val(frames)).unwrap_or(0);
                ptr::copy_nonoverlapping(frames.as_ptr(), buffer.data.cast(), frames.len());
            }
            // SAFETY: the buffer is one of this queue.
            check(unsafe {
                AudioQueueEnqueueBuffer(self.queue, buffer.0.as_ptr(), 0, ptr::null())
            })?;
            self.sent += frames.len() as u64;
        }
        Ok(self.delay())
    }

    /// A buffer that is not in the queue. The first time there is none, the queue starts.
    fn free_buffer(&mut self) -> Result<Spare, Lost> {
        let buffers = self.free.buffers.lock();
        let buffers = buffers.unwrap_or_else(PoisonError::into_inner);
        if buffers.is_empty() && !self.is_started {
            self.is_started = true;
            // SAFETY: the queue is there. It may call back on its thread before this returns, and
            // waits there for the lock.
            check(unsafe { AudioQueueStart(self.queue, ptr::null()) })?;
        }
        let waited =
            (self.free.changed).wait_timeout_while(buffers, LIMIT, |buffers| buffers.is_empty());
        let (mut buffers, _) = waited.unwrap_or_else(PoisonError::into_inner);
        buffers.pop().ok_or(Lost)
    }

    /// How long until all frames are heard.
    fn delay(&self) -> Duration {
        let mut now = TimeStamp::default();
        // SAFETY: the queue is there, and the time is written to `now`.
        let status =
            unsafe { AudioQueueGetCurrentTime(self.queue, ptr::null(), &mut now, ptr::null_mut()) };
        let played = if status == 0 { now.sample } else { 0.0 };
        let left = (self.sent as f64 - played).clamp(0.0, f64::from(RATE));
        Duration::from_secs_f64(left / f64::from(RATE)).min(HELD * 2)
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        if !self.queue.is_null() {
            // SAFETY: disposed of at once, the queue does not call back after this. Its buffers
            // go with it.
            unsafe { AudioQueueDispose(self.queue, 1) };
        }
    }
}
