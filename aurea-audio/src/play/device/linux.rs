//! Linux: PulseAudio, which PipeWire stands in for, or ALSA without it.

use std::env;
use std::ffi::{CString, c_char, c_int, c_long, c_uint, c_void};
use std::mem::transmute;
use std::ptr::{self, NonNull};
use std::time::Duration;

use super::library::{Library, functions};
use super::{HELD, Lost};
use crate::play::{Frame, RATE};

/// The bytes of a frame.
const SIZE: u32 = 8;

/// `pa_sample_spec`.
#[repr(C)]
struct Format {
    kind: c_int,
    rate: u32,
    channels: u8,
}

/// `pa_buffer_attr`, in bytes.
#[repr(C)]
struct Buffering {
    most: u32,
    held: u32,
    /// How much there is before it starts.
    before: u32,
    least: u32,
    /// For recording.
    part: u32,
}

functions!(Pulse {
    open: c"pa_simple_new" fn(
        *const c_char,
        *const c_char,
        c_int,
        *const c_char,
        *const c_char,
        *const Format,
        *const c_void,
        *const Buffering,
        *mut c_int
    ) -> *mut c_void,
    write: c"pa_simple_write" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int,
    latency: c"pa_simple_get_latency" fn(*mut c_void, *mut c_int) -> u64,
    close: c"pa_simple_free" fn(*mut c_void),
});

/// `snd_local_error_handler_t`: gets the errors of ALSA on one thread in place of what prints them.
/// The last is a `va_list`, passed as a pointer is.
type Handler =
    extern "C" fn(*const c_char, c_int, *const c_char, c_int, *const c_char, *mut c_void);

extern "C" fn say_nothing(
    _: *const c_char,
    _: c_int,
    _: *const c_char,
    _: c_int,
    _: *const c_char,
    _: *mut c_void,
) {
}

functions!(Alsa {
    set_print: c"snd_lib_error_set_local" fn(Option<Handler>) -> Option<Handler>,
    open: c"snd_pcm_open" fn(*mut *mut c_void, *const c_char, c_int, c_int) -> c_int,
    set: c"snd_pcm_set_params" fn(
        *mut c_void,
        c_int,
        c_int,
        c_uint,
        c_uint,
        c_int,
        c_uint
    ) -> c_int,
    write: c"snd_pcm_writei" fn(*mut c_void, *const c_void, usize) -> c_long,
    recover: c"snd_pcm_recover" fn(*mut c_void, c_int, c_int) -> c_int,
    delay: c"snd_pcm_delay" fn(*mut c_void, *mut c_long) -> c_int,
    close: c"snd_pcm_close" fn(*mut c_void) -> c_int,
});

pub(super) struct Speaker(Output);

enum Output {
    Pulse(Pulse, NonNull<c_void>),
    Alsa(Alsa, NonNull<c_void>),
}

/// What the system's mixer shows for this program.
fn program() -> CString {
    let path = env::current_exe().unwrap_or_default();
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    CString::new(name.as_bytes()).unwrap_or_default()
}

fn open_pulse() -> Option<Speaker> {
    let pulse = Pulse::find(&Library::open(c"libpulse-simple.so.0")?)?;
    let format = Format {
        // little endian floats, or big endian ones
        kind: if cfg!(target_endian = "little") { 5 } else { 6 },
        rate: RATE,
        channels: 2,
    };
    let held = u32::try_from(HELD.as_millis()).unwrap_or(0) * (RATE / 1000) * SIZE;
    let buffering = Buffering {
        most: u32::MAX,
        held,
        before: held / 2,
        least: held / 4,
        part: u32::MAX,
    };
    // SAFETY: all that is given lives as long as the call, and what may be left out is null.
    let stream = unsafe {
        (pulse.open)(
            ptr::null(),
            program().as_ptr(),
            1,
            ptr::null(),
            c"Sound".as_ptr(),
            &format,
            ptr::null(),
            &buffering,
            ptr::null_mut(),
        )
    };
    Some(Speaker(Output::Pulse(pulse, NonNull::new(stream)?)))
}

fn open_alsa() -> Option<Speaker> {
    let alsa = Alsa::find(&Library::open(c"libasound.so.2")?)?;
    let held = u32::try_from(HELD.as_micros()).unwrap_or(0);
    let mut device = ptr::null_mut();
    // SAFETY: the device is written to `device`, and closed when it is not used.
    unsafe {
        // a machine without a sound card is no error
        let print = (alsa.set_print)(Some(say_nothing));
        let status = (alsa.open)(&mut device, c"default".as_ptr(), 0, 0);
        (alsa.set_print)(print);
        if status < 0 {
            return None;
        }
        let speaker = Speaker(Output::Alsa(alsa, NonNull::new(device)?));
        let kind = if cfg!(target_endian = "little") {
            14
        } else {
            15
        };
        // one sample of each channel in turn, at another rate if need be
        ((alsa.set)(device, kind, 3, 2, RATE, 1, held) >= 0).then_some(speaker)
    }
}

/// Writes all `frames`, going on after the device ran out.
fn write_alsa(alsa: &Alsa, device: *mut c_void, mut frames: &[Frame]) -> Result<Duration, Lost> {
    while !frames.is_empty() {
        // SAFETY: the device is open, and reads no more frames than there are.
        let written = unsafe { (alsa.write)(device, frames.as_ptr().cast(), frames.len()) };
        if let Ok(written) = usize::try_from(written) {
            frames = frames.get(written..).unwrap_or(&[]);
            continue;
        }
        let error = c_int::try_from(written).unwrap_or(-1);
        // SAFETY: the device is open.
        if unsafe { (alsa.recover)(device, error, 1) } < 0 {
            return Err(Lost);
        }
    }
    let mut left = 0;
    // SAFETY: the device is open, and the number is written to `left`.
    unsafe { (alsa.delay)(device, &mut left) };
    let left = u32::try_from(left).unwrap_or(0);
    Ok(Duration::from_secs_f64(f64::from(left) / f64::from(RATE)))
}

impl Speaker {
    pub(super) fn open() -> Result<Self, Lost> {
        open_pulse().or_else(open_alsa).ok_or(Lost)
    }

    pub(super) fn write(&mut self, frames: &[Frame]) -> Result<Duration, Lost> {
        match &mut self.0 {
            Output::Pulse(pulse, stream) => {
                let stream = stream.as_ptr();
                let (data, len) = (frames.as_ptr().cast(), size_of_val(frames));
                // SAFETY: the stream is open, and reads `len` bytes of the frames.
                unsafe {
                    if (pulse.write)(stream, data, len, ptr::null_mut()) < 0 {
                        return Err(Lost);
                    }
                    let delay = (pulse.latency)(stream, ptr::null_mut());
                    Ok(Duration::from_micros(delay).min(Duration::from_secs(1)))
                }
            }
            Output::Alsa(alsa, device) => write_alsa(alsa, device.as_ptr(), frames),
        }
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        // SAFETY: it is open, and not used after this.
        unsafe {
            match &mut self.0 {
                Output::Pulse(pulse, stream) => (pulse.close)(stream.as_ptr()),
                Output::Alsa(alsa, device) => {
                    (alsa.close)(device.as_ptr());
                }
            }
        }
    }
}
