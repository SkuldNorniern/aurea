//! MP3.

mod bands;
mod book;
mod header;
mod hybrid;
mod stereo;
mod synthesis;
mod tables;

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::array::from_fn;
use core::fmt::{Debug, Formatter, Result as FmtResult};
use core::mem::take;

use crate::Error;
use crate::bits::Bits;
use bands::{Bands, Scales};
use book::Books;
use header::{Granule, Header, Window};
use hybrid::{BANDS, Hybrid, TIMES, Tail};
use synthesis::{History, Synthesis};

/// The amplitudes of a granule, and its samples.
const HALF: usize = 576;

/// How far back the sound of a packet can start.
const MAX_BACK: usize = 511;

/// Decodes the packets of one track, whole frames of the third layer.
///
/// ```no_run
/// use aurea_audio::mp3::Decoder;
///
/// # fn next_packet() -> Option<Vec<u8>> { None }
/// # fn f() -> Result<(), aurea_audio::Error> {
/// let mut decoder = Decoder::new(2)?;
/// let mut samples = Vec::new();
/// while let Some(packet) = next_packet() {
///     decoder.decode(&packet, &mut samples)?;
///     println!("{} samples", samples.len() / 2);
/// }
/// # Ok(())
/// # }
/// ```
pub struct Decoder {
    channels: usize,
    books: Books,
    hybrid: Hybrid,
    synthesis: Synthesis,
    spectra: Box<[[f32; HALF]; 2]>,
    tails: Box<[Tail; 2]>,
    histories: [History; 2],
    /// The scales of the granule before.
    scales: [Scales; 2],
    /// The end of the packets before, then the sound of this one.
    data: Vec<u8>,
}

impl Debug for Decoder {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Decoder").finish_non_exhaustive()
    }
}

impl Decoder {
    /// For a track of one or two channels.
    pub fn new(channels: u8) -> Result<Self, Error> {
        if !(1..=2).contains(&channels) {
            return Err(Error::Unsupported);
        }
        Ok(Self {
            channels: channels.into(),
            books: Books::new(),
            hybrid: Hybrid::new(),
            synthesis: Synthesis::new(),
            spectra: Box::new([[0.0; HALF]; 2]),
            tails: Box::new([[[0.0; TIMES]; BANDS]; 2]),
            histories: [History::new(), History::new()],
            scales: [Scales::NONE; 2],
            data: Vec::new(),
        })
    }

    /// Forgets the packets before, for a jump to another place.
    pub fn reset(&mut self) {
        self.data.clear();
        *self.tails = [[[0.0; TIMES]; BANDS]; 2];
        self.histories = [History::new(), History::new()];
    }

    /// Decodes a packet into `samples`, 1152 of each channel in turn, or 576 below 32 kHz. Empty
    /// after an error, and the next packet can still be decoded.
    ///
    /// The sound of a packet can start in the ones before, so the first ones after a jump may be
    /// silent.
    pub fn decode(&mut self, packet: &[u8], samples: &mut Vec<f32>) -> Result<(), Error> {
        samples.clear();
        let (header, side, start) = Header::read(packet)?;
        let had = self.data.len();
        self.data
            .extend_from_slice(packet.get(start..).unwrap_or(&[]));
        samples.resize(header.granules() * HALF * header.channels, 0.0);
        if let Some(from) = had.checked_sub(side.back) {
            let data = take(&mut self.data);
            let mut bits = Bits::new(&data[from..]);
            let parts = samples.chunks_exact_mut(HALF * header.channels);
            for (granule, out) in side.granules.iter().zip(parts) {
                self.read_granule(&mut bits, &header, granule);
                self.give(header.channels, out);
            }
            self.data = data;
        }
        let old = self.data.len().saturating_sub(MAX_BACK);
        self.data.drain(..old);
        self.fit(header.channels, samples);
        Ok(())
    }

    /// Turns the samples of a packet into as many channels as the track has.
    fn fit(&mut self, channels: usize, samples: &mut Vec<f32>) {
        match (channels, self.channels) {
            (1, 2) => {
                let [left, right] = &mut self.histories;
                right.clone_from(left);
                self.tails[1] = self.tails[0];
                *samples = samples.iter().flat_map(|x| [*x; 2]).collect();
            }
            (2, 1) => {
                let pairs = samples.as_chunks::<2>().0;
                *samples = pairs
                    .iter()
                    .map(|[left, right]| (left + right) / 2.0)
                    .collect();
            }
            _ => {}
        }
    }

    fn read_granule(&mut self, bits: &mut Bits<'_>, header: &Header, granule: &[Granule; 2]) {
        let mut ends = [0; 2];
        let mut start = bits.place();
        for (channel, granule) in granule[..header.channels].iter().enumerate() {
            let end = start + granule.len;
            let bands = Bands::of(header, granule);
            let scales = &mut self.scales[channel];
            let has_places = header.has_places && channel == 1;
            *scales = Scales::read(bits, header, granule, scales, has_places);
            let levels = scales.levels(header, granule, &bands);
            let spectrum = &mut self.spectra[channel];
            spectrum.fill(0.0);
            ends[channel] = self
                .books
                .read(bits, end, granule, &bands, &levels, spectrum);
            // the next starts there, whatever was read
            bits.go(end);
            start = end;
        }
        if header.channels == 2 {
            let bands = Bands::of(header, &granule[1]);
            let coarse = granule[1].scale_bits & 1 == 1;
            stereo::split(
                header,
                &bands,
                &self.scales[1],
                coarse,
                &mut self.spectra,
                &mut ends,
            );
        }
        for (channel, granule) in granule[..header.channels].iter().enumerate() {
            let spectrum = &mut self.spectra[channel];
            let mut end = ends[channel];
            if granule.window == Window::Short {
                let bands = Bands::of(header, granule);
                interleave(&bands, spectrum);
                // the windows end in different places
                end = HALF;
            }
            self.hybrid
                .run(granule, spectrum, end, &mut self.tails[channel]);
        }
    }

    fn give(&mut self, channels: usize, out: &mut [f32]) {
        for (channel, spectrum) in self.spectra[..channels].iter().enumerate() {
            let bands = spectrum.as_chunks::<TIMES>().0;
            let history = &mut self.histories[channel];
            for time in 0..TIMES {
                let row = from_fn(|band| bands[band][time]);
                let samples = self.synthesis.run(&row, history);
                let out = out[time * BANDS * channels + channel..].iter_mut();
                for (out, sample) in out.step_by(channels).zip(samples) {
                    *out = sample;
                }
            }
        }
    }
}

/// Puts the amplitudes of short blocks, one window after the other in each band, in turns.
fn interleave(bands: &Bands, spectrum: &mut [f32; HALF]) {
    let from = *spectrum;
    for band in (bands.long..bands.count).step_by(3) {
        let (start, width) = (bands.edges[band], bands.edges[band + 1] - bands.edges[band]);
        for at in 0..width {
            for window in 0..3 {
                spectrum[start + at * 3 + window] = from[start + window * width + at];
            }
        }
    }
}
