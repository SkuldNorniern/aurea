//! Reads and decodes `clip.webm`: 45 frames of 178 by 130 at 30 a second.

use aurea_media::webm::Reader;
use aurea_media::{Codec, Track};
use aurea_video::vp8::{Decoder, is_key};
use aurea_video::{Error, Frame, vp9};
use std::error::Error as StdError;
use std::time::Duration;

const CLIP: &[u8] = include_bytes!("clip.webm");
const FRAMES: usize = 45;
/// FNV-1a of the luma of every frame, as libvpx decodes the clip.
const LUMA: u64 = 0x0092_779A_4B6D_BA34;
const VP9: &[u8] = include_bytes!("vp9.webm");
const VP9_FRAMES: usize = 30;
const VP9_LUMA: u64 = 0xA9F6_8E1E_23A7_6EF3;

fn luma(frame: &Frame) -> impl Iterator<Item = &[u8]> {
    let y = frame.y();
    let (width, height) = (frame.width() as usize, frame.height() as usize);
    y.data
        .chunks(y.stride)
        .take(height)
        .map(move |l| &l[..width])
}

/// How many frames a file shows, and the FNV-1a of their luma.
fn shown(
    file: &'static [u8],
    mut decode: impl FnMut(&[u8]) -> Result<Option<Frame>, Error>,
) -> Result<(usize, u64), Box<dyn StdError>> {
    let mut reader = Reader::new(file, Track::Video)?;
    let (mut packet, mut count) = (Vec::new(), 0);
    let mut sum = 0xCBF2_9CE4_8422_2325_u64;
    while reader.next_packet(&mut packet)?.is_some() {
        let Some(frame) = decode(&packet)? else {
            continue;
        };
        for byte in luma(&frame).flatten() {
            sum = (sum ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01B3);
        }
        count += 1;
    }
    Ok((count, sum))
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

#[test]
fn damaged_files_never_panic() {
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut below = |bound: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % bound as u64).unwrap_or(0)
    };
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
