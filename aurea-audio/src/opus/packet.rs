//! What a packet holds: one byte for the kind of its frames, their sizes, and the frames.

use crate::Error;

/// The highest frequency there is sound of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Width {
    Narrow,
    Medium,
    Wide,
    SuperWide,
    Full,
}

/// How a frame is coded: speech, music, or the lower half as speech and the rest as music.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Silk,
    Hybrid,
    Celt,
}

/// The frames of a packet are all of one kind.
#[derive(Clone, Copy, Debug)]
pub(super) struct Kind {
    pub(super) mode: Mode,
    pub(super) width: Width,
    /// The length of a frame at 48 kHz.
    pub(super) len: usize,
    pub(super) is_stereo: bool,
}

impl Kind {
    fn of(byte: u8) -> Self {
        let size = usize::from(byte >> 3 & 3);
        let (mode, width, len) = match byte >> 3 {
            kind @ 0..12 => {
                let width = [Width::Narrow, Width::Medium, Width::Wide][usize::from(kind / 4)];
                (Mode::Silk, width, [480, 960, 1920, 2880][size])
            }
            kind @ 12..16 => {
                let width = [Width::SuperWide, Width::Full][usize::from(kind / 2 % 2)];
                (Mode::Hybrid, width, [480, 960][size % 2])
            }
            kind => {
                let widths = [Width::Narrow, Width::Wide, Width::SuperWide, Width::Full];
                (Mode::Celt, widths[usize::from(kind / 4 - 4)], 120 << size)
            }
        };
        Self {
            mode,
            width,
            len,
            is_stereo: byte & 4 != 0,
        }
    }
}

/// The most frames in a packet: 120 ms of 2.5 ms each.
const MOST: usize = 48;

/// The largest frame.
const LARGEST: usize = 1275;

pub(super) struct Packet<'a> {
    pub(super) kind: Kind,
    sizes: [usize; MOST],
    count: usize,
    data: &'a [u8],
}

/// Takes a size of one or two bytes off the start.
fn take_size(data: &mut &[u8]) -> Result<usize, Error> {
    let [first, rest @ ..] = data else {
        return Err(Error::Damaged);
    };
    let mut size = usize::from(*first);
    *data = rest;
    if size >= 252 {
        let [second, rest @ ..] = data else {
            return Err(Error::Damaged);
        };
        size += usize::from(*second) * 4;
        *data = rest;
    }
    Ok(size)
}

/// Takes the padding off, with its size at the start.
fn cut_padding(data: &mut &[u8]) -> Result<(), Error> {
    let mut padding = 0;
    loop {
        let [size, rest @ ..] = data else {
            return Err(Error::Damaged);
        };
        *data = rest;
        if *size < 255 {
            padding += usize::from(*size);
            break;
        }
        padding += 254;
    }
    let kept = data.len().checked_sub(padding).ok_or(Error::Damaged)?;
    *data = &data[..kept];
    Ok(())
}

impl<'a> Packet<'a> {
    pub(super) fn read(packet: &'a [u8]) -> Result<Self, Error> {
        let [first, data @ ..] = packet else {
            return Err(Error::Damaged);
        };
        let (kind, mut data) = (Kind::of(*first), data);
        let (mut count, mut varied) = ([1, 2, 2, 0][usize::from(first & 3)], first & 3 == 2);
        if count == 0 {
            let [second, rest @ ..] = data else {
                return Err(Error::Damaged);
            };
            data = rest;
            count = usize::from(second & 63);
            varied = second & 128 != 0;
            if count == 0 || count * kind.len > MOST * 120 {
                return Err(Error::Damaged);
            }
            if second & 64 != 0 {
                cut_padding(&mut data)?;
            }
        }
        let mut sizes = [0; MOST];
        if varied {
            for size in &mut sizes[..count - 1] {
                *size = take_size(&mut data)?;
            }
            let before = sizes.iter().sum();
            sizes[count - 1] = data.len().checked_sub(before).ok_or(Error::Damaged)?;
        } else if data.len().is_multiple_of(count) {
            sizes[..count].fill(data.len() / count);
        } else {
            return Err(Error::Damaged);
        }
        if sizes.iter().any(|size| *size > LARGEST) {
            return Err(Error::Damaged);
        }
        Ok(Self {
            kind,
            sizes,
            count,
            data,
        })
    }

    pub(super) fn frames(&self) -> impl Iterator<Item = &'a [u8]> {
        let mut data = self.data;
        self.sizes[..self.count].iter().map(move |size| {
            let (frame, rest) = data.split_at(*size);
            data = rest;
            frame
        })
    }

    /// The samples of each channel at 48 kHz.
    pub(super) fn len(&self) -> usize {
        self.count * self.kind.len
    }
}
