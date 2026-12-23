//! Windows: WASAPI, shared with other programs.

use std::ptr;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient,
    IAudioRenderClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eConsole,
    eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::Win32::System::Threading::{
    AvSetMmThreadCharacteristicsW, CreateEventW, WaitForSingleObject,
};
use windows::core::{Error as OsError, w};

use super::{HELD, Lost};
use crate::play::{Frame, RATE};

/// How often to look whether the user chose another speaker.
const LOOK: Duration = Duration::from_millis(500);

/// How long a device that works makes room at the latest, in ms.
const LIMIT: u32 = 1000;

/// The bytes of a frame.
const SIZE: u16 = 8;

impl From<OsError> for Lost {
    fn from(_: OsError) -> Self {
        Self
    }
}

/// Is set when there is room.
struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle is this event's own, and nothing uses it after the client stopped.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub(super) struct Speaker {
    client: IAudioClient,
    render: IAudioRenderClient,
    event: Event,
    devices: IMMDeviceEnumerator,
    /// Which device it is.
    id: Vec<u16>,
    looked: Instant,
    /// The frames it holds at most.
    size: u32,
    /// How long after leaving here a frame is heard.
    delay: Duration,
    is_started: bool,
}

fn chosen(devices: &IMMDeviceEnumerator) -> Result<(IMMDevice, Vec<u16>), Lost> {
    // SAFETY: plain COM calls, and the name is copied before it is freed.
    unsafe {
        let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let name = device.GetId()?;
        let id = name.as_wide().to_vec();
        CoTaskMemFree(Some(name.as_ptr().cast()));
        Ok((device, id))
    }
}

impl Speaker {
    pub(super) fn open() -> Result<Self, Lost> {
        let format = WAVEFORMATEX {
            wFormatTag: 3,
            nChannels: 2,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * u32::from(SIZE),
            nBlockAlign: SIZE,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let held = i64::try_from(HELD.as_nanos() / 100).unwrap_or(0);
        // SAFETY: plain COM calls on the thread that keeps all of it, with a format and an event
        // that live as long as the calls and the client need them.
        unsafe {
            // fails when the thread is ready for COM already, which is as good
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            // goes first when the machine is busy, or not, which is fine too
            let _ = AvSetMmThreadCharacteristicsW(w!("Audio"), &mut 0);
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let (device, id) = chosen(&devices)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, held, 0, &format, None)?;
            let event = Event(CreateEventW(None, false, false, None)?);
            client.SetEventHandle(event.0)?;
            let latency = u64::try_from(client.GetStreamLatency()?).unwrap_or(0);
            Ok(Self {
                render: client.GetService()?,
                size: client.GetBufferSize()?,
                client,
                event,
                devices,
                id,
                looked: Instant::now(),
                delay: Duration::from_nanos(latency * 100),
                is_started: false,
            })
        }
    }

    pub(super) fn write(&mut self, mut frames: &[Frame]) -> Result<Duration, Lost> {
        if self.looked.elapsed() >= LOOK {
            self.looked = Instant::now();
            if chosen(&self.devices)?.1 != self.id {
                return Err(Lost);
            }
        }
        let mut full = Instant::now();
        loop {
            // SAFETY: a plain COM call.
            let held = unsafe { self.client.GetCurrentPadding()? };
            if frames.is_empty() {
                let held = Duration::from_secs_f64(f64::from(held) / f64::from(RATE));
                return Ok(held + self.delay);
            }
            let room = self.size.saturating_sub(held);
            if room == 0 {
                // a device that hangs can go on setting the event
                if full.elapsed().as_millis() >= LIMIT.into() {
                    return Err(Lost);
                }
                self.wait()?;
                continue;
            }
            let count = room.min(u32::try_from(frames.len()).unwrap_or(u32::MAX));
            let (now, later) = frames.split_at(count as usize);
            // SAFETY: the buffer has room for `count` frames, as asked for.
            unsafe {
                let to = self.render.GetBuffer(count)?;
                ptr::copy_nonoverlapping(now.as_ptr().cast(), to, size_of_val(now));
                self.render.ReleaseBuffer(count, 0)?;
            }
            frames = later;
            full = Instant::now();
        }
    }

    /// Waits until some of the frames were played.
    fn wait(&mut self) -> Result<(), Lost> {
        // SAFETY: plain calls on the client and its event.
        unsafe {
            if !self.is_started {
                self.is_started = true;
                self.client.Start()?;
            }
            if WaitForSingleObject(self.event.0, LIMIT) == WAIT_OBJECT_0 {
                Ok(())
            } else {
                Err(Lost)
            }
        }
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        // SAFETY: a plain COM call. One that fails is stopped.
        let _ = unsafe { self.client.Stop() };
    }
}
