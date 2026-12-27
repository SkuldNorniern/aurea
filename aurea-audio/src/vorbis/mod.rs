//! Vorbis.

mod bits;
mod book;
mod floor;
mod residue;
mod setup;

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::f64::consts::PI;
use core::fmt::{Debug, Formatter, Result as FmtResult};

use aurea_math::double::sin;

use crate::Error;
use crate::mdct::Mdct;
use bits::Bits;
use book::width;
use floor::{Heights, loudness};
use residue::Spectra;
use setup::{Info, Mapping, Setup};

/// The most channels.
const MOST: usize = 8;

/// Decodes the packets of one track, as Ogg and WebM files hold them.
///
/// ```no_run
/// use aurea_audio::vorbis::Decoder;
///
/// # fn next_packet() -> Option<Vec<u8>> { None }
/// # fn f(info: &[u8], setup: &[u8]) -> Result<(), aurea_audio::Error> {
/// let mut decoder = Decoder::new(info, setup)?;
/// let mut samples = Vec::new();
/// while let Some(packet) = next_packet() {
///     decoder.decode(&packet, &mut samples)?;
///     println!("{} samples", samples.len() / usize::from(decoder.channels()));
/// }
/// # Ok(())
/// # }
/// ```
pub struct Decoder {
    channels: u8,
    rate: u32,
    setup: Setup,
    /// For short and long blocks.
    blocks: [Block; 2],
    loudness: Box<[f32; 256]>,
    /// The spectra of all channels, then their samples, each as long as half a long block.
    data: Vec<f32>,
    /// The spectra of a group, side by side.
    group: Vec<f32>,
    kinds: Vec<usize>,
    /// The later halves of the last block, as long.
    tails: Vec<f32>,
    /// The kind of the last block, `None` before the first.
    last: Option<usize>,
}

struct Block {
    half: usize,
    mdct: Mdct,
    /// How a block fades in after one of this size, or into one.
    fade: Vec<f32>,
}

impl Block {
    fn new(size: u32) -> Self {
        let half = 1 << (size - 1);
        let fade = (0..half).map(|at| {
            #[allow(clippy::cast_precision_loss)]
            let part = (2 * at + 1) as f64 / (4 * half) as f64;
            let sine = sin(PI * part);
            #[allow(clippy::cast_possible_truncation)]
            let narrow = sin(PI / 2.0 * sine * sine) as f32;
            narrow
        });
        Self {
            half,
            mdct: Mdct::new(half),
            fade: fade.collect(),
        }
    }
}

/// Where each channel of a packet goes, by how many there are.
fn places(channels: u8) -> &'static [usize] {
    match channels {
        1 => &[0],
        2 => &[0, 1],
        3 => &[0, 2, 1],
        4 => &[0, 1, 2, 3],
        5 => &[0, 2, 1, 3, 4],
        6 => &[0, 2, 1, 4, 5, 3],
        7 => &[0, 2, 1, 5, 6, 4, 3],
        _ => &[0, 2, 1, 6, 7, 4, 5, 3],
    }
}

impl Debug for Decoder {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Decoder").finish_non_exhaustive()
    }
}

impl Decoder {
    /// `info` and `setup` are the first and the third header of the stream. [`Error::Unsupported`]
    /// for more than eight channels, and for streams from before the first release of Vorbis.
    pub fn new(info: &[u8], setup: &[u8]) -> Result<Self, Error> {
        let info = Info::read(info)?;
        let channels = usize::from(info.channels);
        if channels > MOST {
            return Err(Error::Unsupported);
        }
        let setup = Setup::read(setup, channels)?;
        let blocks = info.sizes.map(Block::new);
        let total = channels * blocks[1].half;
        Ok(Self {
            channels: info.channels,
            rate: info.rate,
            setup,
            loudness: Box::new(loudness()),
            data: vec![0.0; total],
            group: vec![0.0; total],
            kinds: Vec::new(),
            tails: vec![0.0; total],
            last: None,
            blocks,
        })
    }

    /// Samples in a second, of each channel.
    #[must_use]
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// How many channels there are: front left, front right, centre, low, back left, back right,
    /// side left and side right. Four have no centre and no low one, five no low one, and seven one
    /// behind before the sides.
    #[must_use]
    pub fn channels(&self) -> u8 {
        self.channels
    }

    /// Forgets the packets before, for a jump to another place.
    pub fn reset(&mut self) {
        self.last = None;
    }

    /// Decodes a packet into `samples`, one of each channel in turn: those between the middle of
    /// the last packet and that of this one, so none for the first. Empty after an error, and the
    /// next packet can still be decoded.
    pub fn decode(&mut self, packet: &[u8], samples: &mut Vec<f32>) -> Result<(), Error> {
        samples.clear();
        let bits = &mut Bits::new(packet);
        // the first bit is set in headers
        if bits.flag() {
            return Err(Error::Damaged);
        }
        let mode = bits.index(width(self.setup.modes.len() - 1));
        let mode = self.setup.modes.get(mode).ok_or(Error::Damaged)?;
        let (kind, mapping) = (usize::from(mode.is_long), mode.mapping);
        if mode.is_long {
            // the sizes of the blocks around, which those tell as well
            bits.skip(2);
        }
        bits.check()?;
        self.read_spectra(bits, kind, mapping);
        self.join(kind, samples);
        Ok(())
    }

    fn read_spectra(&mut self, bits: &mut Bits<'_>, kind: usize, mapping: usize) {
        let Setup {
            books,
            floors,
            residues,
            mappings,
            ..
        } = &self.setup;
        let mapping = &mappings[mapping];
        let stride = self.blocks[1].half;
        let half = self.blocks[kind].half;
        let floor_of = |channel: usize| &floors[mapping.groups[mapping.groups_of[channel]].floor];
        let mut heights: [Option<Heights>; MOST] = [None; MOST];
        let mut is_used = [false; MOST];
        let channels = usize::from(self.channels);
        for channel in 0..channels {
            heights[channel] = floor_of(channel).heights(bits, books);
            is_used[channel] = heights[channel].is_some();
        }
        // cut short in there, all is silent
        if bits.is_past_end() {
            heights = [None; MOST];
            is_used = [false; MOST];
        }
        for (size, angle) in &mapping.couples {
            let any = is_used[*size] || is_used[*angle];
            (is_used[*size], is_used[*angle]) = (any, any);
        }
        self.data.fill(0.0);
        for (at, group) in mapping.groups.iter().enumerate() {
            let residue = &residues[group.residue];
            let mut spectra = Spectra {
                data: &mut self.data,
                stride,
                half,
                is_used: &is_used[..channels],
            };
            if mapping.groups.len() == 1 {
                residue.add(bits, books, &mut spectra, &mut self.kinds);
                continue;
            }
            let of_group = || (0..channels).filter(|channel| mapping.groups_of[*channel] == at);
            let mut used = [false; MOST];
            let mut count = 0;
            for channel in of_group() {
                used[count] = is_used[channel];
                count += 1;
            }
            self.group.fill(0.0);
            spectra.data = &mut self.group;
            spectra.is_used = &used[..count];
            residue.add(bits, books, &mut spectra, &mut self.kinds);
            for (from, channel) in of_group().enumerate() {
                self.data[channel * stride..][..half]
                    .copy_from_slice(&self.group[from * stride..][..half]);
            }
        }
        split(mapping, &mut self.data, stride, half);
        for channel in 0..channels {
            let spectrum = &mut self.data[channel * stride..][..half];
            if let Some(heights) = &heights[channel] {
                floor_of(channel).apply(heights, &self.loudness, spectrum);
                self.blocks[kind].mdct.run(spectrum, 1.0);
            } else {
                spectrum.fill(0.0);
            }
        }
    }

    /// Fades the last block into this one, and keeps the later half of this.
    fn join(&mut self, kind: usize, samples: &mut Vec<f32>) {
        let stride = self.blocks[1].half;
        let half = self.blocks[kind].half;
        let channels = usize::from(self.channels);
        let lanes = self
            .data
            .chunks_exact(stride)
            .zip(self.tails.chunks_exact_mut(stride));
        if let Some(last) = self.last {
            let before = self.blocks[last].half;
            let fade = &self.blocks[last.min(kind)].fade;
            samples.resize((before + half) / 2 * channels, 0.0);
            for ((data, tail), place) in lanes.zip(places(self.channels)) {
                let out = samples[*place..].iter_mut().step_by(channels);
                blend(&tail[..before], &data[..half], fade, out);
                tail[..half].copy_from_slice(&data[..half]);
            }
        } else {
            for (data, tail) in lanes {
                tail[..half].copy_from_slice(&data[..half]);
            }
        }
        self.last = Some(kind);
    }
}

/// Turns pairs of a size and an angle into two channels.
fn split(mapping: &Mapping, data: &mut [f32], stride: usize, half: usize) {
    for (size, angle) in mapping.couples.iter().rev() {
        let (low, high) = (*size.min(angle), *size.max(angle));
        let (first, second) = data.split_at_mut(high * stride);
        let (first, second) = (&mut first[low * stride..][..half], &mut second[..half]);
        let (sizes, angles) = if size < angle {
            (first, second)
        } else {
            (second, first)
        };
        for (size, angle) in sizes.iter_mut().zip(angles) {
            let turned = if *size > 0.0 { *angle } else { -*angle };
            (*size, *angle) = if *angle > 0.0 {
                (*size, *size - turned)
            } else {
                (*size + turned, *size)
            };
        }
    }
}

/// The samples from the middle of one block to that of the next. Both are as the transform leaves
/// them, half as long as the block.
fn blend<'a>(
    before: &[f32],
    after: &[f32],
    fade: &[f32],
    mut out: impl Iterator<Item = &'a mut f32>,
) {
    // the later half of a block: the start mirrored, then as it is, both negated
    let (start, _) = before.split_at(before.len() / 2);
    let mut old = start.iter().rev().chain(start).map(|x| -x);
    // the first half: the end, then that mirrored and negated
    let (_, end) = after.split_at(after.len() / 2);
    let mut new = end.iter().copied().chain(end.iter().rev().map(|x| -x));
    let len = fade.len();
    // blocks of two sizes only meet in the middle
    let alone = old.by_ref().take((before.len() - len) / 2);
    for (x, out) in alone.zip(out.by_ref()) {
        *out = x;
    }
    let mut new = new.by_ref().skip((after.len() - len) / 2);
    let fades = fade.iter().zip(fade.iter().rev());
    for (((rise, fall), old), out) in fades.zip(old).zip(out.by_ref()) {
        *out = old * fall + new.next().unwrap_or(0.0) * rise;
    }
    for (x, out) in new.zip(out) {
        *out = x;
    }
}
