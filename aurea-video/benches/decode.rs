//! Decode time per frame. `cargo bench -p aurea-video -- file.webm` measures another file.

use aurea_media::webm::Reader;
use aurea_media::{Codec, Track};
use aurea_video::{Error as DecodeError, Frame, vp8, vp9};
use std::env::args;
use std::error::Error;
use std::fs::read;
use std::time::{Duration, Instant};

enum Decoder {
    Vp8(vp8::Decoder),
    Vp9(vp9::Decoder),
}

impl Decoder {
    fn new(codec: &Codec) -> Self {
        const MOST: u64 = 1 << 26;
        match codec {
            Codec::Vp9 => Self::Vp9(vp9::Decoder::new(MOST)),
            _ => Self::Vp8(vp8::Decoder::new(MOST)),
        }
    }

    fn decode(&mut self, packet: &[u8]) -> Result<Option<Frame>, DecodeError> {
        match self {
            Self::Vp8(decoder) => decoder.decode(packet),
            Self::Vp9(decoder) => decoder.decode(packet),
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let file = match args().skip(1).find(|arg| !arg.starts_with('-')) {
        Some(path) => read(path)?,
        None => include_bytes!("../tests/clip.webm").to_vec(),
    };
    let mut reader = Reader::new(file, Track::Video)?;
    let (mut packet, mut pixels) = (Vec::new(), Vec::new());
    let (mut decode, mut convert) = (Vec::new(), Vec::new());
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        reader.seek(Duration::ZERO)?;
        let mut decoder = Decoder::new(reader.codec());
        while reader.next_packet(&mut packet)?.is_some() {
            let start = Instant::now();
            let frame = decoder.decode(&packet)?;
            decode.push(start.elapsed());
            if let Some(frame) = frame {
                let start = Instant::now();
                frame.to_rgba(&mut pixels)?;
                convert.push(start.elapsed());
            }
        }
    }
    let (width, height) = reader.size();
    for (name, times) in [("decode", &mut decode), ("to_rgba", &mut convert)] {
        times.sort();
        let at = |part: usize| times.get(times.len() * part / 100).copied();
        println!(
            "{name} {width}x{height}: median {:.2?}, 95% {:.2?} over {} frames",
            at(50).unwrap_or_default(),
            at(95).unwrap_or_default(),
            times.len()
        );
    }
    Ok(())
}
