//! AAC and MP3 as frames that tell their length, one after the other.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::time::Duration;

use crate::stream::{Format, Found, Piece};
use crate::{Codec, Track, UNTOLD, mp3};

/// How the frames are cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cut {
    Aac,
    Mp3,
}

/// What the start of a frame tells.
struct Head {
    codec: Codec,
    /// Its bytes, and how many of them are not for the decoder.
    size: usize,
    head: usize,
    /// The samples of each channel, and those in a second.
    len: u32,
    rate: u32,
}

impl Cut {
    /// The bytes [`head`](Self::head) looks at.
    const HEAD: usize = 7;

    /// The bytes of the frame that starts with `bytes`.
    pub(super) fn size(self, bytes: &[u8]) -> Option<usize> {
        Some(self.head(bytes.first_chunk()?)?.size)
    }

    /// `None` when no frame starts with `bytes`.
    fn head(self, bytes: &[u8; Self::HEAD]) -> Option<Head> {
        const RATES: [u32; 13] = [
            96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
            8_000, 7_350,
        ];
        let [a, b, c, d, e, f, _] = *bytes;
        if self == Self::Mp3 {
            let frame = mp3::Frame::read([a, b, c, d])?;
            return Some(Head {
                codec: Codec::Mp3 {
                    rate: frame.rate,
                    channels: frame.channels,
                },
                size: frame.size,
                head: 0,
                len: frame.len,
                rate: frame.rate,
            });
        }
        if a != 0xFF || b & 0xF6 != 0xF0 {
            return None;
        }
        let kind = (c >> 6) + 1;
        let place = c >> 2 & 15;
        let channels = (c & 1) << 2 | d >> 6;
        let head = if b & 1 == 0 { 9 } else { 7 };
        let size = usize::from(d & 3) << 11 | usize::from(e) << 3 | usize::from(f >> 5);
        let config = [kind << 3 | place >> 1, (place & 1) << 7 | channels << 3];
        Some(Head {
            codec: Codec::Aac(config.to_vec()),
            size: (size > head).then_some(size)?,
            head,
            len: 1024,
            rate: *RATES.get(usize::from(place))?,
        })
    }
}

/// Cuts a track of sound into its frames.
#[derive(Debug)]
pub(super) struct Sound {
    cut: Cut,
    codec: Option<Codec>,
    /// The start of a frame whose rest is in the next part.
    held: Vec<u8>,
    /// The last time that was told, and the samples after it.
    time: Option<i64>,
    count: u64,
}

impl Sound {
    pub(super) fn new(cut: Cut) -> Self {
        Self {
            cut,
            codec: None,
            held: Vec::new(),
            time: None,
            count: 0,
        }
    }

    pub(super) fn abort(&mut self) {
        self.held.clear();
        self.time = None;
    }

    pub(super) fn cut(&self) -> Cut {
        self.cut
    }

    /// Reads the frames in `data`, of which the first that starts there plays at `time`.
    pub(super) fn read(&mut self, data: &[u8], time: Option<i64>, found: &mut VecDeque<Found>) {
        let old = self.held.len();
        let mut time = time;
        self.held.extend_from_slice(data);
        let mut at = 0;
        while let Some(start) = self.held[at..].first_chunk() {
            let Some(head) = self.cut.head(start) else {
                at += 1;
                continue;
            };
            let Some(frame) = self.held.get(at..at + head.size) else {
                break;
            };
            if at >= old
                && let Some(time) = time.take()
            {
                (self.time, self.count) = (Some(time), 0);
            }
            at += head.size;
            let Some(base) = self.time else {
                continue;
            };
            if self.codec.as_ref() != Some(&head.codec) {
                self.codec = Some(head.codec.clone());
                let format = Format {
                    codec: head.codec,
                    size: (0, 0),
                    quarter_turns: 0,
                    transfer: UNTOLD,
                };
                found.push_back(Found::Format(Track::Sound, format));
            }
            let nanos = |count: u64| {
                let nanos = u128::from(count) * 1_000_000_000 / u128::from(head.rate);
                i64::try_from(nanos).unwrap_or(i64::MAX)
            };
            let show = base.saturating_add(nanos(self.count));
            found.push_back(Found::Packet(
                Track::Sound,
                Piece {
                    seal: None,
                    decode: show,
                    show,
                    length: Some(nanos(head.len.into())),
                    is_key: true,
                    data: frame[head.head..].into(),
                    late: Duration::ZERO,
                },
            ));
            self.count += u64::from(head.len);
        }
        self.held.drain(..at);
    }
}
