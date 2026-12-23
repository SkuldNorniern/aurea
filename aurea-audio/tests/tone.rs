//! Decodes files of half a second with a tone of 440 Hz at half loudness on the left, and one of
//! 1000 Hz at a quarter on the right.

use aurea_audio::aac;
use aurea_media::{Codec, Track, mp4};
use std::error::Error;
use std::f64::consts::TAU;
use std::time::Duration;

const MP4: &[u8] = include_bytes!("tone.mp4");

/// How far off the two tones the samples are at most, from 50 to 400 ms: before and
/// after that a codec blurs the edges.
fn off_by(samples: &[f32], rate: u32) -> f64 {
    let rate = rate as usize;
    let pairs = samples.as_chunks::<2>().0.iter().enumerate();
    let off = pairs
        .skip(rate / 20)
        .take(rate * 7 / 20)
        .flat_map(|(at, pair)| {
            let time = at as f64 / rate as f64;
            let tone = |pitch: f64, loudness: f64| (time * pitch * TAU).sin() * loudness;
            let want = [tone(440.0, 0.5), tone(1000.0, 0.25)];
            [0, 1].map(|side| (f64::from(pair[side]) - want[side]).abs())
        });
    off.fold(0.0, f64::max)
}

/// Leaves out of a packet what comes before the start of the file.
fn cut(samples: &[f32], early: Duration, rate: u32) -> &[f32] {
    let count = (early.as_nanos() * u128::from(rate) + 500_000_000) / 1_000_000_000;
    let count = usize::try_from(count).unwrap_or(usize::MAX / 2);
    samples.get(count * 2..).unwrap_or(&[])
}

#[test]
fn aac_gives_back_the_tones_in_time() -> Result<(), Box<dyn Error>> {
    let mut reader = mp4::Reader::new(MP4, Track::Sound)?;
    let Codec::Aac(config) = reader.codec().clone() else {
        return Err("not AAC".into());
    };
    let mut decoder = aac::Decoder::new(&config)?;
    assert_eq!((decoder.rate(), decoder.channels()), (44_100, 2));
    let (mut packet, mut samples, mut all) = (Vec::new(), Vec::new(), Vec::new());
    while reader.next_packet(&mut packet)?.is_some() {
        decoder.decode(&packet, &mut samples)?;
        all.extend_from_slice(cut(&samples, reader.early(), decoder.rate()));
    }
    let off = off_by(&all, decoder.rate());
    assert!(off < 0.02, "off by {off}");
    Ok(())
}

#[test]
fn damaged_aac_never_panics() -> Result<(), Box<dyn Error>> {
    let mut reader = mp4::Reader::new(MP4, Track::Sound)?;
    let Codec::Aac(config) = reader.codec().clone() else {
        return Err("not AAC".into());
    };
    let mut decoder = aac::Decoder::new(&config)?;
    let (mut packet, mut samples) = (Vec::new(), Vec::new());
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut below = |bound: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % bound as u64).unwrap_or(0)
    };
    while reader.next_packet(&mut packet)?.is_some() {
        for _ in 0..200 {
            let mut broken = packet.clone();
            for _ in 0..=below(4) {
                broken[below(packet.len())] = below(256).to_le_bytes()[0];
            }
            broken.truncate(1 + below(packet.len() * 2));
            let _ = decoder.decode(&broken, &mut samples);
        }
    }
    Ok(())
}
