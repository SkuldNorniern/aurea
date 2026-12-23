//! Decode time per frame. `cargo bench -p aurea-video -- file.webm` measures another file.

use aurea_media::Track;
use aurea_media::webm::Reader;
use aurea_video::vp8::Decoder;
use std::env::args;
use std::error::Error;
use std::fs::read;
use std::time::{Duration, Instant};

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
        let mut decoder = Decoder::new(1 << 26);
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
