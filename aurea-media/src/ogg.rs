//! Ogg: the packets of a sound file and when each plays.

use alloc::vec;
use alloc::vec::Vec;
use core::array::from_fn;
use core::mem::take;
use core::time::Duration;

use crate::clock::{sample_at, time_of};
use crate::flac::{INFO, Info};
use crate::source::{MAX_PACKET, Source, len_of, load};
use crate::{Codec, Error};

/// The bytes of a page before the lengths of its parts.
const HEAD: usize = 27;
/// The most a page takes.
const MAX_PAGE: usize = HEAD + 255 + 255 * 255;
/// How much is read at a time to find a page.
const CHUNK: usize = 8 << 10;
/// How far the next page may be. Damaged parts are passed over.
const MAX_GAP: u64 = 1 << 20;

/// Opus always counts at this rate.
const OPUS_RATE: u32 = 48_000;

/// How long the packets of a stream are.
#[derive(Clone, Debug)]
enum Lengths {
    Opus,
    Vorbis {
        /// Half of a short and of a long block.
        halves: [u64; 2],
        /// The bits that hold the mode of a packet.
        width: u32,
        /// Whether each mode has long blocks.
        modes: Vec<bool>,
        /// Half of the last block.
        last: Option<u64>,
    },
    Flac(Info),
}

impl Lengths {
    /// The samples `packet` adds. Has to be asked for each packet in turn.
    fn of(&mut self, packet: &[u8]) -> u64 {
        match self {
            Self::Opus => opus_len(packet).unwrap_or(0),
            Self::Flac(info) => info
                .frame(packet)
                .map_or(0, |frame| frame.end - frame.start),
            Self::Vorbis {
                halves,
                width,
                modes,
                last,
            } => {
                let first = packet.first().copied().unwrap_or(1);
                let mode = usize::from(first >> 1) & ((1 << *width) - 1);
                let Some(is_long) = modes.get(mode).filter(|_| first & 1 == 0) else {
                    return 0;
                };
                let half = halves[usize::from(*is_long)];
                // from the middle of the last block to that of this one
                last.replace(half).map_or(0, |last| (last + half) / 2)
            }
        }
    }
}

fn opus_len(packet: &[u8]) -> Option<u64> {
    let first = *packet.first()?;
    let kind = first >> 3;
    // in samples at 48 kHz
    let frame = match kind {
        0..=11 => [480, 960, 1920, 2880][usize::from(kind & 3)],
        12..=15 => [480, 960][usize::from(kind & 1)],
        _ => 120 << (kind & 3),
    };
    let count = match first & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => packet.get(1)? & 63,
    };
    Some(frame * u64::from(count))
}

/// A page of the file.
#[derive(Debug, Default)]
struct Page {
    at: u64,
    bytes: Vec<u8>,
}

impl Page {
    fn has(&self, flag: u8) -> bool {
        self.bytes[5] & flag != 0
    }

    fn is_continued(&self) -> bool {
        self.has(1)
    }

    fn is_first(&self) -> bool {
        self.has(2)
    }

    fn is_last(&self) -> bool {
        self.has(4)
    }

    fn stream(&self) -> &[u8] {
        &self.bytes[14..18]
    }

    /// The samples up to the end of the last packet that ends in the page.
    fn end(&self) -> Option<i64> {
        let end = self.bytes[6..].first_chunk()?;
        Some(i64::from_le_bytes(*end)).filter(|end| *end != -1)
    }

    fn sizes(&self) -> &[u8] {
        &self.bytes[HEAD..][..usize::from(self.bytes[HEAD - 1])]
    }
}

/// The sum of a page, with zeros in the place of its own.
fn checksum(page: &[u8]) -> u32 {
    let (head, rest) = page.split_at(HEAD - 1);
    let mut head: [u8; HEAD - 1] = from_fn(|at| head[at]);
    head[22..].fill(0);
    add(add(0, &head), rest)
}

fn add(sum: u32, bytes: &[u8]) -> u32 {
    let (blocks, rest) = bytes.as_chunks::<8>();
    let sum = blocks.iter().fold(sum, |sum, block| {
        let mut block = *block;
        for (byte, sum) in block.iter_mut().zip(sum.to_be_bytes()) {
            *byte ^= sum;
        }
        let parts = block.iter().zip(SUMS.iter().rev());
        parts.fold(0, |sum, (byte, sums)| sum ^ sums[usize::from(*byte)])
    });
    rest.iter().fold(sum, |sum, byte| {
        let [top, ..] = sum.to_be_bytes();
        sum << 8 ^ SUMS[0][usize::from(top ^ byte)]
    })
}

/// For each byte and how many bytes come after it, up to 7, what it adds to the sum.
static SUMS: [[u32; 256]; 8] = sums();

const fn sums() -> [[u32; 256]; 8] {
    let mut sums = [[0; 256]; 8];
    let mut at = 0;
    while at < 256 {
        #[allow(clippy::cast_possible_truncation)]
        let mut sum = (at as u32) << 24;
        let mut after = 0;
        while after < 8 {
            let mut bit = 0;
            while bit < 8 {
                sum = if sum >> 31 == 0 {
                    sum << 1
                } else {
                    sum << 1 ^ 0x04C1_1DB7
                };
                bit += 1;
            }
            sums[after][at] = sum;
            after += 1;
        }
        at += 1;
    }
    sums
}

/// Reads the sound of an Ogg file: Vorbis, Opus or FLAC. Other streams are passed over, and so are
/// those that start later in the file.
///
/// ```no_run
/// use aurea_media::ogg::Reader;
///
/// # fn f(file: Vec<u8>) -> Result<(), aurea_media::Error> {
/// let mut reader = Reader::new(file)?;
/// let mut packet = Vec::new();
/// while let Some(time) = reader.next_packet(&mut packet)? {
///     println!("{time:?}: {} bytes of {:?}", packet.len(), reader.codec());
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct Reader<S> {
    source: S,
    codec: Codec,
    lengths: Lengths,
    rate: u32,
    stream: [u8; 4],
    /// What the stream starts with that is not played.
    delay: i64,
    duration: Option<Duration>,
    early: Duration,
    /// Where the sound starts, and what comes before the start of the file there.
    start: Place,
    now: Place,
    page: Page,
    /// The next part of the page, and where its bytes start.
    part: usize,
    offset: usize,
    /// The start of a packet that goes on in the next page.
    begun: Vec<u8>,
}

/// Where reading goes on.
#[derive(Clone, Copy, Debug, Default)]
struct Place {
    /// The next page.
    at: u64,
    /// The samples before the next packet.
    time: i64,
}

impl<S: Source> Reader<S> {
    /// Reads the file's headers. [`Error::Unsupported`] when none of its streams is known.
    pub fn new(source: S) -> Result<Self, Error> {
        let mut reader = Self {
            source,
            codec: Codec::Vp8,
            lengths: Lengths::Opus,
            rate: OPUS_RATE,
            stream: [0; 4],
            delay: 0,
            duration: None,
            early: Duration::ZERO,
            start: Place::default(),
            now: Place::default(),
            page: Page::default(),
            part: 0,
            offset: 0,
            begun: Vec::new(),
        };
        reader.find_stream()?;
        reader.read_headers()?;
        reader.find_start()?;
        reader.find_end()?;
        Ok(reader)
    }

    /// What the packets hold.
    pub fn codec(&self) -> &Codec {
        &self.codec
    }

    /// How long the file plays, when its end was found.
    pub fn duration(&self) -> Option<Duration> {
        self.duration
    }

    /// How much of the last packet comes before the start of the file. It is decoded for what
    /// follows, not played.
    pub fn early(&self) -> Duration {
        self.early
    }

    /// Reads the next packet into `packet`, and gives when it plays. `None` after the last one, or
    /// where the file is cut short.
    pub fn next_packet(&mut self, packet: &mut Vec<u8>) -> Result<Option<Duration>, Error> {
        if !self.packet(packet)? {
            return Ok(None);
        }
        let time = self.now.time.saturating_sub(self.delay);
        let len = self.lengths.of(packet);
        self.now.time = self.now.time.saturating_add_unsigned(len);
        self.early = time_of(time.min(0).unsigned_abs(), self.rate);
        Ok(Some(time_of(time.max(0).unsigned_abs(), self.rate)))
    }

    /// Goes to a packet that plays at `time` or shortly before.
    pub fn seek(&mut self, time: Duration) -> Result<(), Error> {
        let target = i64::try_from(sample_at(time, self.rate)).unwrap_or(i64::MAX);
        let target = target.saturating_add(self.delay);
        let (mut low, mut high) = (self.start.at, len_of(&mut self.source)?);
        let mut found = None;
        while high.saturating_sub(low) > CHUNK as u64 {
            let middle = low + (high - low) / 2;
            match self.page_with_end(middle)? {
                Some((page, end)) if end <= target => {
                    low = page.at + page.bytes.len() as u64;
                    found = Some((page, end));
                }
                _ => high = middle,
            }
        }
        while let Some((page, end)) = self.page_with_end(low)?
            && end <= target
        {
            low = page.at + page.bytes.len() as u64;
            found = Some((page, end));
        }
        self.begun.clear();
        let Some((page, end)) = found else {
            self.go(self.start);
            return Ok(());
        };
        self.skip_to_end_of(page);
        self.now.time = end;
        Ok(())
    }

    fn go(&mut self, place: Place) {
        self.now = place;
        self.page = Page::default();
        (self.part, self.offset) = (0, 0);
        self.begun.clear();
        if let Lengths::Vorbis { last, .. } = &mut self.lengths {
            *last = None;
        }
    }

    /// Goes on after the last packet that ends in `page`.
    fn skip_to_end_of(&mut self, page: Page) {
        self.go(Place {
            at: page.at + page.bytes.len() as u64,
            time: 0,
        });
        let sizes = page.sizes();
        let ended = sizes
            .iter()
            .rposition(|size| *size < 255)
            .map_or(0, |at| at + 1);
        self.offset = sizes[..ended].iter().map(|size| usize::from(*size)).sum();
        self.part = ended;
        if let Lengths::Vorbis { .. } = self.lengths {
            // the length of the next packet depends on that of the last
            let start = sizes[..ended.saturating_sub(1)]
                .iter()
                .rposition(|size| *size < 255)
                .map_or(0, |at| at + 1);
            let len: usize = sizes[start..ended]
                .iter()
                .map(|size| usize::from(*size))
                .sum();
            let data = &page.bytes[HEAD + sizes.len()..];
            if start > 0 || !page.is_continued() {
                self.lengths.of(&data[self.offset - len..self.offset]);
            }
        }
        self.page = page;
    }

    /// The first page at or after `at`, of any stream.
    fn page(&mut self, at: u64) -> Result<Option<Page>, Error> {
        let (mut from, mut chunk) = (at, Vec::new());
        while from - at <= MAX_GAP {
            let whole = load(&mut self.source, from, CHUNK as u64, u64::MAX, &mut chunk)?;
            let starts = chunk.windows(4).enumerate();
            for (place, _) in starts.filter(|(_, start)| *start == b"OggS") {
                if let Some(page) = self.read_page(from + place as u64)? {
                    return Ok(Some(page));
                }
            }
            if !whole {
                break;
            }
            from += CHUNK as u64 - 3;
        }
        Ok(None)
    }

    /// The page that starts at `at`, `None` when it is damaged.
    fn read_page(&mut self, at: u64) -> Result<Option<Page>, Error> {
        let mut bytes = vec![0; HEAD + 255];
        let read = self.source.read_at(at, &mut bytes)?;
        bytes.truncate(read);
        let sizes = bytes
            .get(HEAD - 1)
            .and_then(|count| bytes.get(HEAD..HEAD + usize::from(*count)));
        let Some(sizes) = sizes else {
            return Ok(None);
        };
        let len = HEAD + sizes.len() + sizes.iter().map(|size| usize::from(*size)).sum::<usize>();
        debug_assert!(len <= MAX_PAGE);
        let had = bytes.len().min(len);
        bytes.resize(len, 0);
        let read = self.source.read_at(at + had as u64, &mut bytes[had..])?;
        let sum = bytes[22..]
            .first_chunk()
            .map(|sum| u32::from_le_bytes(*sum));
        if read < len - had || bytes[4] != 0 || sum != Some(checksum(&bytes)) {
            return Ok(None);
        }
        Ok(Some(Page { at, bytes }))
    }

    /// The first page of the stream at or after `at`.
    fn page_of_stream(&mut self, mut at: u64) -> Result<Option<Page>, Error> {
        while let Some(page) = self.page(at)? {
            if page.stream() == self.stream {
                return Ok(Some(page));
            }
            at = page.at + page.bytes.len() as u64;
        }
        Ok(None)
    }

    /// The first page of the stream at or after `at` in which a packet ends, and its end.
    fn page_with_end(&mut self, mut at: u64) -> Result<Option<(Page, i64)>, Error> {
        while let Some(page) = self.page_of_stream(at)? {
            if let Some(end) = page.end() {
                return Ok(Some((page, end)));
            }
            at = page.at + page.bytes.len() as u64;
        }
        Ok(None)
    }

    /// Reads the next packet of the stream, or gives `false` after the last.
    fn packet(&mut self, packet: &mut Vec<u8>) -> Result<bool, Error> {
        packet.clear();
        packet.append(&mut self.begun);
        loop {
            if self.page.bytes.is_empty() || self.part == self.page.sizes().len() {
                if !self.turn_page(packet)? {
                    return Ok(false);
                }
                continue;
            }
            let rest = &self.page.sizes()[self.part..];
            let full = rest.iter().take_while(|size| **size == 255).count();
            let is_whole = full < rest.len();
            let parts = full + usize::from(is_whole);
            let len: usize = rest[..parts].iter().map(|size| usize::from(*size)).sum();
            let data = HEAD + self.page.sizes().len() + self.offset;
            packet.extend_from_slice(&self.page.bytes[data..data + len]);
            self.part += parts;
            self.offset += len;
            if packet.len() as u64 > MAX_PACKET {
                return Err(Error::TooLarge);
            }
            if is_whole {
                return Ok(true);
            }
        }
    }

    /// Goes to the next page, with `packet` read so far.
    fn turn_page(&mut self, packet: &mut Vec<u8>) -> Result<bool, Error> {
        let Some(page) = self.page_of_stream(self.now.at)? else {
            return Ok(false);
        };
        let is_next = page.at == self.now.at;
        self.now.at = page.at + page.bytes.len() as u64;
        (self.part, self.offset) = (0, 0);
        if !page.is_continued() || packet.is_empty() {
            packet.clear();
        }
        if page.is_continued() && packet.is_empty() {
            // the rest of a packet whose start is missing
            let sizes = page.sizes();
            let full = sizes.iter().take_while(|size| **size == 255).count();
            self.part = (full + 1).min(sizes.len());
            self.offset = sizes[..self.part]
                .iter()
                .map(|size| usize::from(*size))
                .sum();
        }
        self.page = page;
        if !is_next {
            self.sync();
        }
        Ok(true)
    }

    /// Takes the time from the page, after a part that is damaged or of other streams.
    fn sync(&mut self) {
        let Some(end) = self.page.end().filter(|_| !self.page.is_last()) else {
            return;
        };
        self.now.time = end.saturating_sub_unsigned(self.samples_of_page());
    }

    /// The samples of the packets that end in the page, from the next one on.
    fn samples_of_page(&self) -> u64 {
        let sizes = &self.page.sizes()[self.part..];
        let mut data = &self.page.bytes[HEAD + self.page.sizes().len() + self.offset..];
        let mut lengths = self.lengths.clone();
        let (mut sum, mut len) = (0, 0);
        for size in sizes {
            len += usize::from(*size);
            if *size < 255 {
                let (packet, rest) = data.split_at(take(&mut len));
                sum += lengths.of(packet);
                data = rest;
            }
        }
        sum
    }

    /// Looks for the first stream that is known. All start before any goes on.
    fn find_stream(&mut self) -> Result<(), Error> {
        let mut at = 0;
        while let Some(page) = self.page(at)?.filter(Page::is_first) {
            at = page.at + page.bytes.len() as u64;
            let packet = &page.bytes[HEAD + page.sizes().len()..];
            let is_known = packet.starts_with(b"\x01vorbis")
                || packet.starts_with(b"OpusHead")
                || packet.starts_with(b"\x7FFLAC");
            if is_known {
                self.stream.copy_from_slice(page.stream());
                self.now.at = page.at;
                return Ok(());
            }
        }
        Err(if at == 0 {
            Error::Damaged
        } else {
            Error::Unsupported
        })
    }

    fn header(&mut self) -> Result<Vec<u8>, Error> {
        let mut packet = Vec::new();
        if self.packet(&mut packet)? {
            Ok(packet)
        } else {
            Err(Error::Damaged)
        }
    }

    fn read_headers(&mut self) -> Result<(), Error> {
        let first = self.header()?;
        match first.first().ok_or(Error::Damaged)? {
            b'O' => {
                self.codec = read_opus(&first)?;
                self.delay = u16::from_le_bytes([first[10], first[11]]).into();
                self.header()?;
            }
            0x7F => {
                // a version, how many headers follow, and the start of a file with its first part
                let info = first.get(17..).and_then(|info| info.first_chunk::<INFO>());
                let info = *info.ok_or(Error::Damaged)?;
                let lengths = Info::read(&info)?;
                (self.codec, self.rate) = (Codec::Flac(info), lengths.rate);
                self.lengths = Lengths::Flac(lengths);
                for _ in 0..u16::from_be_bytes([first[7], first[8]]) {
                    self.header()?;
                }
            }
            _ => {
                self.header()?;
                let setup = self.header()?;
                self.lengths = read_modes(&first, &setup)?;
                let rate = first[12..].first_chunk().ok_or(Error::Damaged)?;
                self.rate = u32::from_le_bytes(*rate);
                self.codec = Codec::Vorbis { info: first, setup };
            }
        }
        if self.rate == 0 {
            return Err(Error::Damaged);
        }
        Ok(())
    }

    /// Finds when the first packet of sound plays. Sound starts on a page of its own.
    fn find_start(&mut self) -> Result<(), Error> {
        let at = self.now.at;
        self.go(Place { at, time: 0 });
        self.start = self.now;
        if let Some((page, end)) = self.page_with_end(at)?
            && page.at == at
            && !page.is_last()
        {
            self.page = page;
            // a file cut out of another starts late, and one with too much in it before zero
            self.start.time = end.saturating_sub_unsigned(self.samples_of_page());
        }
        self.go(self.start);
        Ok(())
    }

    fn find_end(&mut self) -> Result<(), Error> {
        let len = len_of(&mut self.source)?;
        let mut back = MAX_PAGE as u64;
        let mut last = None;
        // a page that ends nothing may be the last one
        while last.is_none() && back <= 4 * MAX_PAGE as u64 {
            let mut at = len.saturating_sub(back).max(self.start.at);
            while let Some((page, end)) = self.page_with_end(at)? {
                at = page.at + page.bytes.len() as u64;
                last = Some(end);
            }
            back *= 2;
        }
        self.duration = last
            .and_then(|end| u64::try_from(end.saturating_sub(self.delay)).ok())
            .map(|end| time_of(end, self.rate));
        Ok(())
    }
}

/// Reads an `OpusHead`.
pub(crate) fn read_opus(head: &[u8]) -> Result<Codec, Error> {
    let head: &[u8; 19] = head.first_chunk().ok_or(Error::Damaged)?;
    // the last byte is how the channels are laid out: 0 is mono or stereo in one stream
    if !head.starts_with(b"OpusHead") {
        return Err(Error::Damaged);
    }
    if head[18] != 0 {
        return Err(Error::Unsupported);
    }
    Ok(Codec::Opus {
        channels: head[9],
        gain: i16::from_le_bytes([head[16], head[17]]),
    })
}

/// Finds how long the blocks of each mode are. The modes are at the end of `setup`, and to get
/// there from the start takes all of a decoder, so they are read from the back.
fn read_modes(info: &[u8], setup: &[u8]) -> Result<Lengths, Error> {
    /// A mode: a bit for its size, 32 of zeros, and 8 for its mapping.
    const MODE: usize = 41;
    let sizes = *info.get(28).ok_or(Error::Damaged)?;
    let bit = |at: usize| {
        setup
            .get(at / 8)
            .is_some_and(|byte| byte >> (at % 8) & 1 == 1)
    };
    let number =
        |at: usize, len: usize| (0..len).rfold(0, |n, i| n << 1 | usize::from(bit(at + i)));
    // the last bit that is set ends the header
    let end = (0..setup.len() * 8)
        .rev()
        .find(|at| bit(*at))
        .ok_or(Error::Damaged)?;
    let mut found = None;
    for count in 1..=64 {
        let Some(start) = end.checked_sub(count * MODE) else {
            break;
        };
        if number(start + 1, 32) != 0 || number(start + 33, 8) >= 64 {
            break;
        }
        // the count comes before, and an earlier match is less likely by chance
        if start >= 6 && number(start - 6, 6) + 1 == count {
            found = Some((start, count));
        }
    }
    let (start, count) = found.ok_or(Error::Damaged)?;
    Ok(Lengths::Vorbis {
        halves: [1 << (sizes & 15) >> 1, 1 << (sizes >> 4) >> 1],
        width: usize::BITS - (count - 1).leading_zeros(),
        modes: (0..count).map(|mode| bit(start + mode * MODE)).collect(),
        last: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(flags: u8, end: i64, number: u32, sizes: &[u8], data: &[u8]) -> Vec<u8> {
        let mut page = [b"OggS\0", &[flags][..], &end.to_le_bytes()].concat();
        page.extend(1_u32.to_le_bytes());
        page.extend(number.to_le_bytes());
        page.extend([0; 4]);
        page.push(sizes.len().try_into().expect("a page"));
        page.extend_from_slice(sizes);
        page.extend_from_slice(data);
        let sum = checksum(&page);
        page[22..26].copy_from_slice(&sum.to_le_bytes());
        page
    }

    const HEAD: &[u8; 19] = b"OpusHead\x01\x02\x38\x01\x80\xBB\0\0\0\0\0";

    #[test]
    fn a_stream_that_starts_with_an_empty_packet_is_damaged() {
        let file = page(2, 0, 0, &[0, 19], HEAD);
        assert!(matches!(Reader::new(file), Err(Error::Damaged)));
    }

    #[test]
    fn a_page_far_before_the_start_has_no_time_there() -> Result<(), Error> {
        let sound = [8, 0, 0, 0];
        let file = |first: i64, last: i64| {
            [
                page(2, 0, 0, &[19], HEAD),
                page(0, 0, 1, &[16], b"OpusTags\0\0\0\0\0\0\0\0"),
                page(0, first, 2, &[4], &sound),
                page(4, last, 3, &[4], &sound),
            ]
            .concat()
        };
        let mut packet = Vec::new();
        let long = Duration::from_millis(40);
        assert_eq!(Reader::new(file(1272, 2232))?.duration(), Some(long));
        assert_eq!(Reader::new(file(1272, i64::MIN))?.duration(), None);
        let mut reader = Reader::new(file(i64::MIN, 2232))?;
        assert_eq!(reader.next_packet(&mut packet)?, Some(Duration::ZERO));
        Ok(())
    }
}
