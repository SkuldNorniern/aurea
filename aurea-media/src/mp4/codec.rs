//! What a track holds, from its `stsd`.

use super::Size;
use super::boxes::{Boxes, find, find_in, u16_at};
use super::seal::plain_name;
use crate::nal::Config;
use crate::subtitles::Format::{self, Mp4Text, Mp4WebVtt, Ttml};
use crate::{Codec, Error, Track, av1};

/// The codec and size of a track, `None` when it is not a `wanted` one in a codec read here.
pub(super) fn read(track: &[u8], wanted: Track) -> Result<Option<(Codec, Size)>, Error> {
    let Some(kinds) = find_in(track, &[b"mdia", b"minf", b"stbl", b"stsd"]) else {
        return Ok(None);
    };
    for (name, data) in Boxes(kinds.get(8..).unwrap_or(&[])) {
        match (wanted, &plain_name(name, data, wanted)) {
            (Track::Video, b"avc1" | b"avc3") => return read_h264(data).map(Some),
            (Track::Video, b"hvc1" | b"hev1") => return read_h265(data).map(Some),
            (Track::Video, b"vp09") => return Ok(Some((Codec::Vp9, picture_size(data)))),
            (Track::Video, b"av01") => return read_av1(data).map(Some),
            (Track::Sound, b"mp4a") => {
                // the same name holds other codecs too
                if let Some(config) = read_aac(data)? {
                    return Ok(Some((Codec::Aac(config.to_vec()), (0, 0))));
                }
            }
            (Track::Subtitles, b"tx3g") => return Ok(Some(text(Mp4Text))),
            (Track::Subtitles, b"wvtt") => return Ok(Some(text(Mp4WebVtt))),
            (Track::Subtitles, b"stpp") => return Ok(Some(text(Ttml))),
            (Track::Sound, b"Opus") => return Ok(Some((read_opus(data)?, (0, 0)))),
            _ => {}
        }
    }
    Ok(None)
}

/// The transfer that the description of a picture tells.
pub(super) fn read_transfer(track: &[u8]) -> Option<u8> {
    let kinds = find_in(track, &[b"mdia", b"minf", b"stbl", b"stsd"])?;
    let (_, data) = Boxes(kinds.get(8..)?).next()?;
    let inner = inner_boxes(data, Track::Video).ok()?;
    let told = find(inner, b"colr").filter(|colours| colours.starts_with(b"ncl"));
    let Some(colours) = told else {
        return find(inner, b"vpcC")?.get(8).copied();
    };
    u8::try_from(u16_at(colours, 6)?).ok()
}

const fn text(format: Format) -> (Codec, Size) {
    (Codec::Subtitles(format), (0, 0))
}

fn read_h264(data: &[u8]) -> Result<(Codec, Size), Error> {
    let inner = inner_boxes(data, Track::Video)?;
    let record = find(inner, b"avcC").ok_or(Error::Damaged)?;
    let codec = Codec::H264(Config::read_h264(record)?);
    Ok((codec, picture_size(data)))
}

fn read_h265(data: &[u8]) -> Result<(Codec, Size), Error> {
    let inner = inner_boxes(data, Track::Video)?;
    let record = find(inner, b"hvcC").ok_or(Error::Damaged)?;
    let codec = Codec::H265(Config::read_h265(record)?);
    Ok((codec, picture_size(data)))
}

fn read_av1(data: &[u8]) -> Result<(Codec, Size), Error> {
    let inner = inner_boxes(data, Track::Video)?;
    let units = find(inner, b"av1C").and_then(av1::header);
    Ok((Codec::Av1(units.ok_or(Error::Damaged)?), picture_size(data)))
}

/// The size in a picture's description.
fn picture_size(data: &[u8]) -> Size {
    let side = |at| u16_at(data, at).map_or(0, u32::from);
    (side(24), side(26))
}

/// The boxes in a description, after its fields.
pub(super) fn inner_boxes(data: &[u8], track: Track) -> Result<&[u8], Error> {
    // QuickTime has more fields in the later versions of sound
    let fields = match (track, u16_at(data, 8)) {
        (Track::Video, _) => 78,
        (_, Some(1)) => 44,
        (_, Some(2)) => 64,
        _ => 28,
    };
    data.get(fields..).ok_or(Error::Damaged)
}

/// The `AudioSpecificConfig` in an `mp4a`, `None` when it is another codec than AAC.
fn read_aac(data: &[u8]) -> Result<Option<&[u8]>, Error> {
    /// The kinds of descriptor on the way, each in the one before.
    const STREAM: u8 = 3;
    const DECODER: u8 = 4;
    const SPECIFIC: u8 = 5;
    /// The codec number of MPEG-4 sound.
    const MPEG4: u8 = 0x40;
    let inner = inner_boxes(data, Track::Sound)?;
    let esds = find(inner, b"esds").or_else(|| find_in(inner, &[b"wave", b"esds"]));
    let Some(esds) = esds else {
        return Ok(None);
    };
    let config = || {
        let stream = descriptor(esds.get(4..)?, STREAM)?;
        let flags = *stream.get(2)?;
        let mut at = 3 + usize::from(flags >> 7) * 2;
        if flags & 0x40 != 0 {
            at += 1 + usize::from(*stream.get(at)?);
        }
        at += usize::from(flags >> 5 & 1) * 2;
        let decoder = descriptor(stream.get(at..)?, DECODER)?;
        if *decoder.first()? != MPEG4 {
            return Some(None);
        }
        descriptor(decoder.get(13..)?, SPECIFIC).map(Some)
    };
    config().ok_or(Error::Damaged)
}

/// The data of the descriptor at the start of `data`, when it is of this `kind`.
fn descriptor(data: &[u8], kind: u8) -> Option<&[u8]> {
    let (&found, mut rest) = data.split_first()?;
    let mut len = 0;
    // seven bits a byte, at most four of them, the top bit set on all but the last
    for _ in 0..4 {
        let (&byte, after) = rest.split_first()?;
        rest = after;
        len = len << 7 | usize::from(byte & 0x7F);
        if byte & 0x80 == 0 {
            break;
        }
    }
    rest.get(..len).filter(|_| found == kind)
}

fn read_opus(data: &[u8]) -> Result<Codec, Error> {
    let head = find(inner_boxes(data, Track::Sound)?, b"dOps").ok_or(Error::Damaged)?;
    let head: &[u8; 11] = head.first_chunk().ok_or(Error::Damaged)?;
    // how the channels are laid out: 0 is mono or stereo in one stream
    if head[10] != 0 {
        return Err(Error::Unsupported);
    }
    Ok(Codec::Opus {
        channels: head[1],
        gain: i16::from_be_bytes([head[8], head[9]]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aac_config_is_found_in_its_descriptors_with_long_and_short_lengths() {
        let mut data = [0; 28].to_vec();
        let specific = [5, 0x80, 0x80, 0x80, 2, 0x12, 0x10];
        let mut decoder = [4, 20, 0x40, 0x15].to_vec();
        decoder.extend([0; 11]);
        decoder.extend(specific);
        let mut esds = [0, 0, 0, 0, 3, 25, 0, 1, 0].to_vec();
        esds.extend(&decoder);
        data.extend(u32::try_from(esds.len() + 8).expect("small").to_be_bytes());
        data.extend(b"esds");
        data.extend(&esds);
        assert_eq!(read_aac(&data), Ok(Some(&[0x12, 0x10][..])));
        // MP3 has the same box
        data[28 + 8 + 9 + 2] = 0x6B;
        assert_eq!(read_aac(&data), Ok(None));
        data.pop();
        assert_eq!(read_aac(&data), Ok(None));
    }
}
