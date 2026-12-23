//! The sound of a stream, decoded as its packets come.

use std::sync::Arc;
use std::task::Waker;
use std::time::Duration;

use aurea_media::Track;
use aurea_media::stream::{Format, MediaReader, MediaSource, Next, Packet};

use super::convert::Converter;
use super::decoding::{Decoding, SETTLE};
use super::feed::Part;
use super::{Error, Frame};

/// How far the time of a packet may be off, as rounding in files leaves it.
const OFF: Duration = Duration::from_millis(50);

pub(super) struct Packets {
    reader: MediaReader,
    /// From the first packet on, with what it is for.
    decoding: Option<(Arc<Format>, Decoding)>,
    /// Where it plays from.
    from: Duration,
}

impl Packets {
    pub(super) fn new(source: &MediaSource) -> Self {
        Self {
            reader: source.reader(Track::Sound).with_lead(SETTLE),
            decoding: None,
            from: Duration::ZERO,
        }
    }

    pub(super) fn duration(&self) -> Option<Duration> {
        self.reader.source().duration()
    }

    /// Adds the next packet to `out`, and wakes `waker` when there is one again.
    pub(super) fn next(&mut self, waker: &Waker, out: &mut Vec<Frame>) -> Result<Part, Error> {
        match self.reader.poll(waker) {
            Next::Packet(packet) => self.decode(&packet, out),
            Next::End => Ok(Part::Over),
            Next::Failed(error) => Err(error.into()),
            _ => Ok(Part::Waiting),
        }
    }

    fn decode(&mut self, packet: &Packet, out: &mut Vec<Frame>) -> Result<Part, Error> {
        let decoding = match &mut self.decoding {
            Some((format, decoding)) if Arc::ptr_eq(format, &packet.format) => decoding,
            old => {
                let mut from = self.from;
                if let Some((_, old)) = old {
                    old.converter().finish(out);
                    from = old.time();
                }
                let mut new = Decoding::new(&packet.format.codec, None)?;
                new.go(from);
                &mut old.insert((Arc::clone(&packet.format), new)).1
            }
        };
        let due = decoding.time();
        let is_late = packet.time > due + OFF;
        if is_late || packet.time + OFF < due {
            // a part is missing, or one was heard already
            decoding.go(due.max(packet.time));
        }
        decoding.decode(&packet.data, packet.time, packet.early, out)?;
        Ok(if is_late {
            Part::Jump(packet.time)
        } else {
            Part::More
        })
    }

    pub(super) fn converter(&mut self) -> Option<&mut Converter> {
        Some(self.decoding.as_mut()?.1.converter())
    }

    pub(super) fn go(&mut self, time: Duration) {
        self.reader.seek(time);
        self.from = time;
        if let Some((_, decoding)) = &mut self.decoding {
            decoding.reset();
            decoding.go(time);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::play::file::{File, Input};

    const TONE: &[u8] = include_bytes!("../../tests/tone.webm");

    fn whole() -> Result<Vec<Frame>, Error> {
        let mut file = File::open(&Input::Bytes(TONE.into()))?;
        let mut frames = Vec::new();
        while file.next(&mut frames)? {}
        Ok(frames)
    }

    #[test]
    fn it_plays_as_the_file_does_however_it_comes() -> Result<(), Error> {
        let source = MediaSource::new();
        let buffer = source.add_buffer();
        let mut packets = Packets::new(&source);
        let mut frames = Vec::new();
        for part in TONE.chunks(777) {
            buffer.append(part)?;
            while let Part::More = packets.next(Waker::noop(), &mut frames)? {}
        }
        assert!(matches!(
            packets.next(Waker::noop(), &mut frames)?,
            Part::Waiting
        ));
        source.finish();
        assert!(matches!(
            packets.next(Waker::noop(), &mut frames)?,
            Part::Over
        ));
        let whole = whole()?;
        // a file tells how much of its last packet to leave out
        assert!(frames.len() >= whole.len());
        assert!(frames[..whole.len()] == whole[..]);
        Ok(())
    }

    #[test]
    fn it_goes_on_after_a_missing_part() -> Result<(), Error> {
        let ms = Duration::from_millis;
        let source = MediaSource::new();
        let buffer = source.add_buffer();
        buffer.append(TONE)?;
        buffer.remove(ms(200)..ms(400));
        source.finish();
        let mut packets = Packets::new(&source);
        let mut frames = Vec::new();
        let time = loop {
            if let Part::Jump(time) = packets.next(Waker::noop(), &mut frames)? {
                break time;
            }
        };
        assert!(time >= ms(380) && time <= ms(420), "{time:?}");
        while let Part::More = packets.next(Waker::noop(), &mut frames)? {}
        let missing = whole()?.len().abs_diff(frames.len() + 48 * 200);
        assert!(missing < 48 * 60, "{missing}");
        Ok(())
    }
}
