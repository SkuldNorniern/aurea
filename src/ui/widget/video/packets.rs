//! Where the packets of a picture track come from.

use std::sync::Arc;
use std::task::Waker;
use std::time::Duration;

use aurea_media::stream::{self, Format, MediaReader, MediaSource};
use aurea_media::{Codec, Error, Source, Track, mp4, webm};

use super::file::Input;

/// What comes next.
pub(super) enum Next<T> {
    Some(T),
    /// It has not come to the app yet.
    Waiting,
    End,
}

pub(super) struct Packet<'a> {
    /// When its picture shows.
    pub(super) time: Duration,
    pub(super) data: &'a [u8],
    pub(super) codec: &'a Codec,
    pub(super) size: (u32, u32),
    /// How light follows the samples, as the file codes it.
    pub(super) transfer: u8,
}

pub(super) trait Packets: Send + 'static {
    /// The next packet, in the order to decode. `waker` is woken when one that has not come may be
    /// there.
    fn next(&mut self, waker: &Waker) -> Result<Next<Packet<'_>>, Error>;

    /// The earliest time that packets not read yet may have. `None` when a picture can be shown as
    /// soon as it is decoded.
    fn earliest(&self) -> Option<Duration>;

    /// Goes to the last key frame at or before `time`.
    fn seek(&mut self, time: Duration) -> Result<(), Error>;

    /// As [`seek`](Self::seek), but stays when the packets from here lead to `time` as well. Gives
    /// whether it went.
    fn seek_ahead(&mut self, time: Duration) -> Result<bool, Error> {
        self.seek(time).map(|()| true)
    }

    fn duration(&self) -> Option<Duration>;

    fn quarter_turns(&self) -> u8;
}

/// The packets of a file.
pub(super) struct InFile<R> {
    reader: R,
    packet: Vec<u8>,
}

/// The packets in `input`, in the format its first bytes tell.
pub(super) fn open(mut input: Input) -> Result<Box<dyn Packets>, Error> {
    /// What WebM starts with.
    const EBML: [u8; 4] = [0x1A, 0x45, 0xDF, 0xA3];
    let mut head = [0; 4];
    input.read_at(0, &mut head)?;
    let packet = Vec::new();
    Ok(if head == EBML {
        let reader = webm::Reader::new(input, Track::Video)?;
        Box::new(InFile { reader, packet })
    } else {
        let reader = mp4::Reader::new(input, Track::Video)?;
        Box::new(InFile { reader, packet })
    })
}

impl Packets for InFile<mp4::Reader<Input>> {
    fn next(&mut self, _: &Waker) -> Result<Next<Packet<'_>>, Error> {
        let Some(time) = self.reader.next_packet(&mut self.packet)? else {
            return Ok(Next::End);
        };
        Ok(Next::Some(Packet {
            time,
            data: &self.packet,
            codec: self.reader.codec(),
            size: self.reader.size(),
            transfer: self.reader.transfer(),
        }))
    }

    fn earliest(&self) -> Option<Duration> {
        self.reader.earliest()
    }

    fn seek(&mut self, time: Duration) -> Result<(), Error> {
        self.reader.seek(time)
    }

    fn seek_ahead(&mut self, time: Duration) -> Result<bool, Error> {
        self.reader.seek_ahead(time)
    }

    fn duration(&self) -> Option<Duration> {
        self.reader.duration()
    }

    fn quarter_turns(&self) -> u8 {
        self.reader.quarter_turns()
    }
}

impl Packets for InFile<webm::Reader<Input>> {
    fn next(&mut self, _: &Waker) -> Result<Next<Packet<'_>>, Error> {
        let Some(time) = self.reader.next_packet(&mut self.packet)? else {
            return Ok(Next::End);
        };
        Ok(Next::Some(Packet {
            time,
            data: &self.packet,
            codec: self.reader.codec(),
            size: self.reader.size(),
            transfer: self.reader.transfer(),
        }))
    }

    /// Pictures of the codecs in WebM show in the order they are decoded.
    fn earliest(&self) -> Option<Duration> {
        None
    }

    fn seek(&mut self, time: Duration) -> Result<(), Error> {
        self.reader.seek(time)
    }

    fn seek_ahead(&mut self, time: Duration) -> Result<bool, Error> {
        self.reader.seek_ahead(time)
    }

    fn duration(&self) -> Option<Duration> {
        self.reader.duration()
    }

    fn quarter_turns(&self) -> u8 {
        0
    }
}

/// The packets of a stream.
pub(super) struct InStream {
    reader: MediaReader,
    packet: Arc<[u8]>,
    /// None before the first packet.
    format: Option<Arc<Format>>,
}

impl InStream {
    pub(super) fn new(source: &MediaSource) -> Self {
        Self {
            reader: source.reader(Track::Video),
            packet: Arc::default(),
            format: None,
        }
    }
}

impl Packets for InStream {
    fn next(&mut self, waker: &Waker) -> Result<Next<Packet<'_>>, Error> {
        let packet = match self.reader.poll(waker) {
            stream::Next::Packet(packet) => packet,
            stream::Next::End => return Ok(Next::End),
            stream::Next::Failed(error) => return Err(error),
            _ => return Ok(Next::Waiting),
        };
        self.packet = packet.data;
        let format = self.format.insert(packet.format);
        Ok(Next::Some(Packet {
            time: packet.time,
            data: &self.packet,
            codec: &format.codec,
            size: format.size,
            transfer: format.transfer,
        }))
    }

    fn earliest(&self) -> Option<Duration> {
        self.reader.earliest()
    }

    fn seek(&mut self, time: Duration) -> Result<(), Error> {
        self.reader.seek(time);
        Ok(())
    }

    fn duration(&self) -> Option<Duration> {
        self.reader.source().duration()
    }

    fn quarter_turns(&self) -> u8 {
        self.format
            .as_ref()
            .map_or(0, |format| format.quarter_turns)
    }
}
