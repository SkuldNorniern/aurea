//! Decodes files of half a second with a tone of 440 Hz at half loudness on the left, and one of
//! 1000 Hz at a quarter on the right.

use aurea_audio::{Error as SoundError, aac, flac as flac_sound, mp3 as mp3_sound, opus, vorbis};
use aurea_media::{Codec, Error as MediaError, Track, flac, mp3, mp4, ogg, webm};
use std::error::Error;
use std::f64::consts::TAU;
use std::time::Duration;

const MP4: &[u8] = include_bytes!("tone.mp4");
const WEBM: &[u8] = include_bytes!("tone.webm");
const OGG: &[u8] = include_bytes!("tone.ogg");
const MP3: &[u8] = include_bytes!("tone.mp3");
const FLAC: &[u8] = include_bytes!("tone.flac");

type Fallible = Result<(), Box<dyn Error>>;

/// The packets of a file, each with how much of it comes before the start.
struct Packets(Vec<(Vec<u8>, Duration)>);

impl Packets {
    /// Takes them from `next`.
    fn read(
        mut next: impl FnMut(&mut Vec<u8>) -> Result<Option<Duration>, MediaError>,
    ) -> Result<Self, MediaError> {
        let (mut all, mut packet) = (Vec::new(), Vec::new());
        while let Some(early) = next(&mut packet)? {
            all.push((packet.clone(), early));
        }
        Ok(Self(all))
    }

    /// Checks that `decode` gives back the tones in time.
    fn give_the_tones(
        &self,
        rate: u32,
        mut decode: impl FnMut(&[u8], &mut Vec<f32>) -> Result<(), SoundError>,
    ) -> Result<(), SoundError> {
        let (mut samples, mut all) = (Vec::new(), Vec::new());
        for (packet, early) in &self.0 {
            decode(packet, &mut samples)?;
            all.extend_from_slice(cut(&samples, *early, rate));
        }
        let off = off_by(&all, rate);
        assert!(off < 0.02, "off by {off}");
        Ok(())
    }

    /// Checks that `decode` never panics on damaged ones, and gives numbers.
    fn survive_damage(
        &self,
        mut decode: impl FnMut(&[u8], &mut Vec<f32>) -> Result<(), SoundError>,
    ) {
        let (mut samples, mut breaker) = (Vec::new(), Breaker(SEED));
        for (packet, _) in &self.0 {
            for _ in 0..200 {
                let _ = decode(&breaker.broken(packet), &mut samples);
                assert!(samples.iter().all(|x| x.is_finite()));
            }
        }
    }
}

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

/// Packets like `packet` with a few bytes changed, some cut off.
struct Breaker(u64);

impl Breaker {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % bound as u64).unwrap_or(0)
    }

    fn broken(&mut self, packet: &[u8]) -> Vec<u8> {
        let mut broken = packet.to_vec();
        for _ in 0..=self.below(4) {
            broken[self.below(packet.len())] = self.below(256).to_le_bytes()[0];
        }
        broken.truncate(1 + self.below(packet.len() * 2));
        broken
    }
}

const SEED: u64 = 0x9E37_79B9_7F4A_7C15;

#[test]
fn aac_gives_back_the_tones_in_time() -> Fallible {
    let mut reader = mp4::Reader::new(MP4, Track::Sound)?;
    let Codec::Aac(config) = reader.codec().clone() else {
        return Err("not AAC".into());
    };
    let mut decoder = aac::Decoder::new(&config)?;
    assert_eq!((decoder.rate(), decoder.channels()), (44_100, 2));
    let packets = Packets::read(|packet| {
        let time = reader.next_packet(packet)?;
        Ok(time.map(|_| reader.early()))
    })?;
    packets.give_the_tones(44_100, |packet, out| decoder.decode(packet, out))?;
    packets.survive_damage(|packet, out| decoder.decode(packet, out));
    Ok(())
}

#[test]
fn opus_gives_back_the_tones_in_time() -> Fallible {
    let mut reader = webm::Reader::new(WEBM, Track::Sound)?;
    let Codec::Opus { channels, .. } = *reader.codec() else {
        return Err("not Opus".into());
    };
    let mut decoder = opus::Decoder::new(channels)?;
    let packets = Packets::read(|packet| {
        let time = reader.next_packet(packet)?;
        Ok(time.map(|_| reader.early()))
    })?;
    packets.give_the_tones(48_000, |packet, out| decoder.decode(packet, out))?;
    let mut kind = 0_u8;
    packets.survive_damage(|packet, out| {
        // the first byte says how the rest is coded
        kind = kind.wrapping_add(1);
        let mut packet = packet.to_vec();
        packet[0] = kind;
        decoder.decode(&packet, out)
    });
    Ok(())
}

#[test]
fn vorbis_gives_back_the_tones_in_time() -> Fallible {
    let mut reader = ogg::Reader::new(OGG)?;
    let Codec::Vorbis { info, setup } = reader.codec().clone() else {
        return Err("not Vorbis".into());
    };
    let mut decoder = vorbis::Decoder::new(&info, &setup)?;
    assert_eq!((decoder.rate(), decoder.channels()), (44_100, 2));
    let packets = Packets::read(|packet| {
        let time = reader.next_packet(packet)?;
        Ok(time.map(|_| reader.early()))
    })?;
    packets.give_the_tones(44_100, |packet, out| decoder.decode(packet, out))?;
    packets.survive_damage(|packet, out| decoder.decode(packet, out));
    let mut breaker = Breaker(SEED);
    for _ in 0..200 {
        let _ = vorbis::Decoder::new(&info, &breaker.broken(&setup));
    }
    Ok(())
}

#[test]
fn mp3_gives_back_the_tones_in_time() -> Fallible {
    let mut reader = mp3::Reader::new(MP3)?;
    let Codec::Mp3 { rate, channels } = *reader.codec() else {
        return Err("not MP3".into());
    };
    let mut decoder = mp3_sound::Decoder::new(channels)?;
    let packets = Packets::read(|packet| {
        let time = reader.next_packet(packet)?;
        Ok(time.map(|_| reader.early()))
    })?;
    packets.give_the_tones(rate, |packet, out| decoder.decode(packet, out))?;
    packets.survive_damage(|packet, out| decoder.decode(packet, out));
    Ok(())
}

#[test]
fn flac_gives_back_the_tones_in_time() -> Fallible {
    let mut reader = flac::Reader::new(FLAC)?;
    let Codec::Flac(info) = *reader.codec() else {
        return Err("not FLAC".into());
    };
    let mut decoder = flac_sound::Decoder::new(&info)?;
    let packets = Packets::read(|packet| {
        let time = reader.next_packet(packet)?;
        Ok(time.map(|_| Duration::ZERO))
    })?;
    packets.give_the_tones(44_100, |packet, out| decoder.decode(packet, out))?;
    packets.survive_damage(|packet, out| decoder.decode(packet, out));
    Ok(())
}

/// Checks that a jump leads to the packet that plays then or an earlier one, and that files cut
/// short never panic.
macro_rules! check_reader {
    ($reader:path, $file:expr) => {{
        let mut reader = <$reader>::new($file)?;
        assert_eq!(reader.duration(), Some(Duration::from_millis(500)));
        let (mut packet, mut times) = (Vec::new(), Vec::new());
        while let Some(time) = reader.next_packet(&mut packet)? {
            times.push(time);
        }
        assert!(times.is_sorted());
        for ms in (0..500).step_by(20) {
            let target = Duration::from_millis(ms);
            reader.seek(target)?;
            let time = reader.next_packet(&mut packet)?.ok_or("no packet")?;
            assert!(
                time <= target && times.contains(&time),
                "{time:?} for {target:?}"
            );
        }
        for len in (0..$file.len()).step_by(7) {
            if let Ok(mut reader) = <$reader>::new(&$file[..len]) {
                while let Ok(Some(_)) = reader.next_packet(&mut packet) {}
                let _ = reader.seek(Duration::from_millis(400));
            }
        }
    }};
}

#[test]
fn ogg_can_be_read_from_any_place() -> Fallible {
    check_reader!(ogg::Reader<&[u8]>, OGG);
    Ok(())
}

#[test]
fn mp3_can_be_read_from_any_place() -> Fallible {
    check_reader!(mp3::Reader<&[u8]>, MP3);
    Ok(())
}

#[test]
fn flac_can_be_read_from_any_place() -> Fallible {
    check_reader!(flac::Reader<&[u8]>, FLAC);
    Ok(())
}
