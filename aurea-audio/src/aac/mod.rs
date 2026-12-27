//! AAC, the low complexity kind.

mod bands;
mod blocks;
mod books;
mod channel;
mod config;
mod huffman;
mod pair;
mod shaping;

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt::{Debug, Formatter, Result as FmtResult};

use crate::Error;
use crate::bits::Bits;
use bands::Bands;
use blocks::{Synthesis, Tail};
use channel::{Channel, FRAME};
use config::Config;
use pair::{Noise, Shared};

/// Decodes the packets of one track, as MP4 files hold them.
///
/// Of HE-AAC it decodes the low complexity part, which has the lower half of the sound at half the
/// rate. Up to eight channels.
///
/// ```no_run
/// use aurea_audio::aac::Decoder;
///
/// # fn next_packet() -> Option<Vec<u8>> { None }
/// # fn f(config: &[u8]) -> Result<(), aurea_audio::Error> {
/// let mut decoder = Decoder::new(config)?;
/// let mut samples = Vec::new();
/// while let Some(packet) = next_packet() {
///     decoder.decode(&packet, &mut samples)?;
///     println!("{} samples", samples.len() / usize::from(decoder.channels()));
/// }
/// # Ok(())
/// # }
/// ```
pub struct Decoder {
    config: Config,
    synthesis: Synthesis,
    /// The channel or the pair being read.
    read: Box<[Channel; 2]>,
    tails: Vec<Tail>,
    noise: Noise,
}

/// Where each channel of a packet goes, by how many there are.
fn places(channels: u8) -> &'static [usize] {
    match channels {
        1 => &[0],
        2 => &[0, 1],
        3 => &[2, 0, 1],
        4 => &[2, 0, 1, 3],
        5 => &[2, 0, 1, 3, 4],
        6 => &[2, 0, 1, 4, 5, 3],
        _ => &[2, 0, 1, 6, 7, 4, 5, 3],
    }
}

impl Debug for Decoder {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Decoder").finish_non_exhaustive()
    }
}

impl Decoder {
    /// `config` is the `AudioSpecificConfig` of the track. [`Error::Unsupported`] for other kinds
    /// of AAC, and for channels laid out in a way of their own.
    pub fn new(config: &[u8]) -> Result<Self, Error> {
        let config = Config::read(config)?;
        Ok(Self {
            config,
            synthesis: Synthesis::new(),
            read: Box::new([const { Channel::new() }; 2]),
            tails: (0..config.channels).map(|_| Tail::new()).collect(),
            noise: Noise::new(),
        })
    }

    /// Samples in a second, of each channel.
    #[must_use]
    pub fn rate(&self) -> u32 {
        self.config.rate
    }

    /// How many channels there are: front left, front right, centre, low, back left, back right,
    /// side left and side right. Five have no low one, and in four the last is behind.
    #[must_use]
    pub fn channels(&self) -> u8 {
        self.config.channels
    }

    /// Forgets the packets before, for a jump to another place.
    pub fn reset(&mut self) {
        self.tails.fill_with(Tail::new);
    }

    /// Decodes a packet into `samples`, 1024 of each channel in turn. Empty after an error, and the
    /// next packet can still be decoded.
    pub fn decode(&mut self, packet: &[u8], samples: &mut Vec<f32>) -> Result<(), Error> {
        samples.clear();
        samples.resize(self.tails.len() * FRAME, 0.0);
        let decoded = self.read_elements(&mut Bits::new(packet), samples);
        if decoded.is_err() {
            samples.clear();
        }
        decoded
    }

    fn read_elements(&mut self, bits: &mut Bits<'_>, samples: &mut [f32]) -> Result<(), Error> {
        let mut channel = 0;
        loop {
            bits.check()?;
            let kind = bits.take(3);
            if kind == 7 {
                return Ok(());
            }
            // 6 has no number, and in its place a length
            if kind == 6 {
                skip_fill(bits);
                continue;
            }
            bits.skip(4);
            match kind {
                // one channel, or the low one
                0 | 3 => {
                    self.read_one(bits)?;
                    self.give(&mut channel, 1, samples)?;
                }
                1 => {
                    self.read_pair(bits)?;
                    self.give(&mut channel, 2, samples)?;
                }
                4 => skip_data(bits),
                // 2 changes other channels, 5 lays the channels out
                _ => return Err(Error::Unsupported),
            }
        }
    }

    fn read_one(&mut self, bits: &mut Bits<'_>) -> Result<(), Error> {
        let bands = Bands::of(self.config.bands);
        let [channel, _] = &mut *self.read;
        channel.read(bits, bands, None)?;
        self.noise.fill(channel, bands)
    }

    fn read_pair(&mut self, bits: &mut Bits<'_>) -> Result<(), Error> {
        let bands = Bands::of(self.config.bands);
        let shared = if bits.flag() {
            Some(Shared::read(bits, bands)?)
        } else {
            None
        };
        let layout = shared.as_ref().map(|shared| shared.layout);
        for channel in &mut *self.read {
            channel.read(bits, bands, layout)?;
            self.noise.fill(channel, bands)?;
        }
        match shared {
            Some(shared) => shared.join(&mut self.read, bands),
            None => Ok(()),
        }
    }

    /// Puts what was read into `samples`, as the next `count` channels.
    fn give(&mut self, next: &mut usize, count: usize, samples: &mut [f32]) -> Result<(), Error> {
        for channel in &mut self.read[..count] {
            let place = *places(self.config.channels)
                .get(*next)
                .ok_or(Error::Damaged)?;
            channel.shaping.apply(&mut channel.spectrum);
            let tail = &mut self.tails[place];
            self.synthesis
                .run(&channel.layout, &mut channel.spectrum, tail);
            let out = samples[place..]
                .iter_mut()
                .step_by(self.config.channels.into());
            for (out, sample) in out.zip(self.synthesis.samples()) {
                *out = *sample;
            }
            *next += 1;
        }
        Ok(())
    }
}

/// Passes over filling, which may hold the high bands of HE-AAC.
fn skip_fill(bits: &mut Bits<'_>) {
    let mut len = bits.index(4);
    if len == 15 {
        len += bits.index(8).saturating_sub(1);
    }
    bits.skip(len * 8);
}

/// Passes over data that is not sound.
fn skip_data(bits: &mut Bits<'_>) {
    let aligned = bits.flag();
    let mut len = bits.index(8);
    if len == 255 {
        len += bits.index(8);
    }
    if aligned {
        bits.align();
    }
    bits.skip(len * 8);
}
