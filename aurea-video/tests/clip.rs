//! Reads and decodes `clip.webm`, 45 frames of 178 by 130 at 30 a second, and clips of other formats.

use aurea_media::webm::Reader;
use aurea_media::{Codec, Track, mp4};
use aurea_video::vp8::{Decoder, is_key};
use aurea_video::{Decoder as Any, Error, Frame, Picture, vp9};
use std::error::Error as StdError;
use std::time::Duration;

const CLIP: &[u8] = include_bytes!("clip.webm");
const FRAMES: usize = 45;
/// FNV-1a of the luma of every frame, as libvpx decodes the clip.
const LUMA: u64 = 0x0092_779A_4B6D_BA34;
const VP9: &[u8] = include_bytes!("vp9.webm");
const VP9_FRAMES: usize = 30;
const VP9_LUMA: u64 = 0xA9F6_8E1E_23A7_6EF3;
const H264: &[u8] = include_bytes!("clip.mp4");
const H264_FRAMES: usize = 24;
/// The same in the order they show, as FFmpeg decodes the clip.
const H264_LUMA: u64 = 0x871E_6E06_22C0_8891;
const H265: &[u8] = include_bytes!("h265.mp4");
const H265_FRAMES: usize = 30;
const H265_LUMA: u64 = 0x6D22_D5FB_0581_83F6;
/// The FNV-1a of nothing.
const SUM: u64 = 0xCBF2_9CE4_8422_2325;

fn luma(frame: &Frame) -> impl Iterator<Item = &[u8]> {
    let y = frame.y();
    let (width, height) = (frame.width() as usize, frame.height() as usize);
    y.data
        .chunks(y.stride)
        .take(height)
        .map(move |l| &l[..width])
}

/// The FNV-1a of what `sum` is of with the luma of a frame behind it.
fn summed(sum: u64, frame: &Frame) -> u64 {
    luma(frame).flatten().fold(sum, |sum, byte| {
        (sum ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01B3)
    })
}

/// How many frames a file shows, and the FNV-1a of their luma.
fn shown(
    file: &'static [u8],
    mut decode: impl FnMut(&[u8]) -> Result<Option<Frame>, Error>,
) -> Result<(usize, u64), Box<dyn StdError>> {
    let mut reader = Reader::new(file, Track::Video)?;
    let (mut packet, mut count, mut sum) = (Vec::new(), 0, SUM);
    while reader.next_packet(&mut packet)?.is_some() {
        if let Some(frame) = decode(&packet)? {
            sum = summed(sum, &frame);
            count += 1;
        }
    }
    Ok((count, sum))
}

/// When a picture shows, and its units.
type Units = (Duration, Vec<Vec<u8>>);

/// A decoder for the video of an MP4 file, and its pictures.
fn pictures(file: &'static [u8]) -> Result<(Any, Vec<Units>), Box<dyn StdError>> {
    let mut reader = mp4::Reader::new(file, Track::Video)?;
    let codec = reader.codec().clone();
    let (Codec::H264(config) | Codec::H265(config)) = &codec else {
        return Err("another codec".into());
    };
    let sets: Vec<&[u8]> = config.sets().iter().map(Vec::as_slice).collect();
    let decoder = if matches!(codec, Codec::H264(_)) {
        Any::h264(1 << 16, &sets)
    } else {
        Any::h265(1 << 16, &sets)
    };
    let mut all = Vec::new();
    let mut packet = Vec::new();
    while let Some(time) = reader.next_packet(&mut packet)? {
        let units = config.units(&packet).map(<[u8]>::to_vec);
        all.push((time, units.collect()));
    }
    Ok((decoder, all))
}

fn decode(decoder: &mut Any, units: &[Vec<u8>]) -> Result<Option<Frame>, Error> {
    let units: Vec<&[u8]> = units.iter().map(Vec::as_slice).collect();
    Ok(match decoder.decode(&units)? {
        Some(Picture::Frame(frame)) => Some(frame),
        _ => None,
    })
}

#[test]
fn every_frame_matches_ffmpeg() -> Result<(), Box<dyn StdError>> {
    for (file, expected) in [
        (H264, (H264_FRAMES, H264_LUMA)),
        (H265, (H265_FRAMES, H265_LUMA)),
    ] {
        let (mut decoder, pictures) = pictures(file)?;
        let mut frames = Vec::new();
        for (time, units) in pictures {
            frames.extend(decode(&mut decoder, &units)?.map(|frame| (time, frame)));
        }
        frames.sort_by_key(|(time, _)| *time);
        let sum = frames
            .iter()
            .fold(SUM, |sum, (_, frame)| summed(sum, frame));
        assert_eq!((frames.len(), sum), expected);
    }
    Ok(())
}

#[test]
fn every_frame_matches_libvpx() -> Result<(), Box<dyn StdError>> {
    assert_eq!(Reader::new(CLIP, Track::Video)?.size(), (178, 130));
    let mut decoder = Decoder::new(1 << 20);
    let played = shown(CLIP, |packet| decoder.decode(packet))?;
    assert_eq!(played, (FRAMES, LUMA));
    let mut decoder = vp9::Decoder::new(1 << 20);
    let played = shown(VP9, |packet| decoder.decode(packet))?;
    assert_eq!(played, (VP9_FRAMES, VP9_LUMA));
    Ok(())
}

#[test]
fn seeking_goes_to_the_last_key_frame_before() -> Result<(), Box<dyn StdError>> {
    let mut reader = Reader::new(CLIP, Track::Video)?;
    let mut packet = Vec::new();
    let mut keys = Vec::new();
    while let Some(time) = reader.next_packet(&mut packet)? {
        if is_key(&packet) {
            keys.push(time);
        }
    }
    for ms in [0, 1, 400, 733, 1200, 60_000] {
        let target = Duration::from_millis(ms);
        reader.seek(target)?;
        let last = keys.iter().rfind(|key| **key <= target).copied();
        assert_eq!(reader.next_packet(&mut packet)?, last);
    }
    Ok(())
}

#[test]
fn a_frame_without_its_key_frame_is_damaged() -> Result<(), Box<dyn StdError>> {
    let mut reader = Reader::new(CLIP, Track::Video)?;
    let mut packet = Vec::new();
    reader.next_packet(&mut packet)?;
    reader.next_packet(&mut packet)?;
    let decoded = Decoder::new(1 << 20).decode(&packet);
    assert_eq!(decoded.err(), Some(Error::Damaged));
    Ok(())
}

#[test]
fn a_frame_over_the_cap_is_too_large() -> Result<(), Box<dyn StdError>> {
    let mut reader = Reader::new(CLIP, Track::Video)?;
    let mut packet = Vec::new();
    reader.next_packet(&mut packet)?;
    let decoded = Decoder::new(178 * 130 - 1).decode(&packet);
    assert_eq!(decoded.err(), Some(Error::TooLarge));
    Ok(())
}

/// Reads the start of a file, going on past frames that do not decode.
fn play(file: &[u8]) {
    let Ok(mut reader) = Reader::new(file, Track::Video) else {
        return;
    };
    let _ = reader.seek(Duration::from_millis(700));
    let _ = reader.seek(Duration::ZERO);
    let mut decoder = Decoder::new(1 << 16);
    let mut other = vp9::Decoder::new(1 << 16);
    let mut packet = Vec::new();
    for _ in 0..5 {
        if !matches!(reader.next_packet(&mut packet), Ok(Some(_))) {
            return;
        }
        if matches!(reader.codec(), Codec::Vp9) {
            let _ = other.decode(&packet);
        } else {
            let _ = decoder.decode(&packet);
        }
    }
}

/// Numbers below a bound, in an order that looks random.
fn numbers() -> impl FnMut(usize) -> usize {
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    move |bound| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % bound as u64).unwrap_or(0)
    }
}

#[test]
fn damaged_units_never_panic() -> Result<(), Box<dyn StdError>> {
    let mut below = numbers();
    for file in [H264, H265] {
        let (_, all) = pictures(file)?;
        for _ in 0..200 {
            let (mut decoder, _) = pictures(file)?;
            for (_, units) in &all[..6] {
                let mut units = units.clone();
                if below(3) == 0 {
                    let unit = below(units.len());
                    let reach = units[unit].len().min(1 << below(12));
                    units[unit][below(reach)] = below(256).to_le_bytes()[0];
                }
                let _ = decode(&mut decoder, &units);
            }
        }
    }
    Ok(())
}

#[test]
fn damaged_files_never_panic() {
    let mut below = numbers();
    // the description and the first frames
    for start in [&CLIP[..CLIP.len() / 8], VP9] {
        for round in 0..400 {
            let mut file = start.to_vec();
            let reach = if round % 2 == 0 { 600 } else { start.len() };
            for _ in 0..=below(6) {
                file[below(reach)] = below(256).to_le_bytes()[0];
            }
            play(&file);
            play(&start[..below(start.len())]);
        }
    }
}
