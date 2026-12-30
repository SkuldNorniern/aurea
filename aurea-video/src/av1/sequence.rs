//! The sequence header (5.5 of the specification).

use alloc::vec::Vec;

use super::header::Clock;
use super::obu::Layer;
use super::{Color, Layout};
use crate::Error;
use crate::common::bits::Bits;

/// A choice made for the whole stream, or left to each frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Choice {
    #[default]
    PerFrame,
    Always(bool),
}

impl Choice {
    fn read(bits: &mut Bits<'_>) -> Result<Self, Error> {
        Ok(if bits.flag()? {
            Self::PerFrame
        } else {
            Self::Always(bits.flag()?)
        })
    }

    pub(super) fn make(self, bits: &mut Bits<'_>) -> Result<bool, Error> {
        match self {
            Self::PerFrame => bits.flag(),
            Self::Always(on) => Ok(on),
        }
    }
}

/// Lengths of the times a buffer model adds to each frame.
#[derive(Clone, Copy, Debug)]
struct Model {
    delay_bits: u8,
    removal_bits: u8,
    presentation_bits: u8,
}

/// Which layers an operating point has, and whether the buffer model is told for it.
#[derive(Clone, Copy, Debug)]
struct Point {
    layers: u16,
    modelled: bool,
}

/// What holds for all frames until the next sequence header.
#[derive(Clone, Debug, Default)]
pub(super) struct Sequence {
    /// One picture with a short header.
    pub(super) reduced: bool,
    /// Bits of a frame's width and height.
    pub(super) size_bits: (u8, u8),
    pub(super) max_size: (u32, u32),
    /// Bits of the number frames have, 0 without.
    pub(super) frame_id_bits: u32,
    /// Bits of the difference to the number of a reference.
    pub(super) id_delta_bits: u32,
    /// Superblocks of 128 pixels instead of 64.
    pub(super) large_blocks: bool,
    pub(super) recursive_intra: bool,
    pub(super) edge_filter: bool,
    /// Whether a predicted block may be blended with one that needs no reference.
    pub(super) blended_intra: bool,
    /// Whether two predictions may be blended by a mask.
    pub(super) masks: bool,
    pub(super) warped_motion: bool,
    /// Whether samples are made in another way across than down.
    pub(super) dual_filter: bool,
    /// Whether two predictions may be weighed by how far away their frames are.
    pub(super) distance_weights: bool,
    pub(super) reference_motion: bool,
    pub(super) clock: Clock,
    pub(super) screen_content: Choice,
    pub(super) integer_motion: Choice,
    pub(super) superres: bool,
    pub(super) cdef: bool,
    pub(super) restoration: bool,
    /// Bits of a sample.
    pub(super) depth: u8,
    pub(super) layout: Layout,
    pub(super) color: Color,
    /// Whether Cb and Cr have quantizers of their own.
    pub(super) separate_chroma_q: bool,
    pub(super) grain: bool,
    equal_intervals: bool,
    model: Option<Model>,
    points: Vec<Point>,
}

impl Sequence {
    pub(super) fn read(data: &[u8]) -> Result<Self, Error> {
        let bits = &mut Bits::new(data);
        let profile = bits.byte(3)?;
        bits.skip(1);
        let mut sequence = Self {
            reduced: bits.flag()?,
            ..Self::default()
        };
        if sequence.reduced {
            bits.skip(5);
        } else {
            sequence.read_points(bits)?;
        }
        sequence.read_size(bits)?;
        sequence.large_blocks = bits.flag()?;
        sequence.recursive_intra = bits.flag()?;
        sequence.edge_filter = bits.flag()?;
        if !sequence.reduced {
            sequence.read_motion(bits)?;
        }
        sequence.superres = bits.flag()?;
        sequence.cdef = bits.flag()?;
        sequence.restoration = bits.flag()?;
        sequence.read_colors(bits, profile)?;
        sequence.grain = bits.flag()?;
        Ok(sequence)
    }

    /// Timing and the operating points.
    fn read_points(&mut self, bits: &mut Bits<'_>) -> Result<(), Error> {
        if bits.flag()? {
            // ticks and how many make a second
            bits.skip(64);
            self.equal_intervals = bits.flag()?;
            if self.equal_intervals {
                bits.skip_long()?;
            }
            if bits.flag()? {
                self.model = Some(model(bits)?);
            }
        }
        let delays = bits.flag()?;
        for _ in 0..=bits.byte(5)? {
            let [low, high, ..] = bits.bits(12)?.to_le_bytes();
            let layers = u16::from_le_bytes([low, high]);
            // the lower levels have no tier
            if bits.byte(5)? > 7 {
                bits.skip(1);
            }
            let modelled = self.model.is_some() && bits.flag()?;
            if let Some(model) = self.model.filter(|_| modelled) {
                bits.skip(2 * usize::from(model.delay_bits) + 1);
            }
            if delays && bits.flag()? {
                bits.skip(4);
            }
            self.points.push(Point { layers, modelled });
        }
        Ok(())
    }

    fn read_size(&mut self, bits: &mut Bits<'_>) -> Result<(), Error> {
        self.size_bits = (bits.byte(4)? + 1, bits.byte(4)? + 1);
        let (width, height) = self.size_bits;
        self.max_size = (bits.bits(width.into())? + 1, bits.bits(height.into())? + 1);
        if !self.reduced && bits.flag()? {
            self.id_delta_bits = bits.bits(4)? + 2;
            self.frame_id_bits = self.id_delta_bits + bits.bits(3)? + 1;
        }
        Ok(())
    }

    /// The tools for frames predicted from others.
    fn read_motion(&mut self, bits: &mut Bits<'_>) -> Result<(), Error> {
        self.blended_intra = bits.flag()?;
        self.masks = bits.flag()?;
        self.warped_motion = bits.flag()?;
        self.dual_filter = bits.flag()?;
        let ordered = bits.flag()?;
        if ordered {
            self.distance_weights = bits.flag()?;
            self.reference_motion = bits.flag()?;
        }
        self.screen_content = Choice::read(bits)?;
        if self.screen_content != Choice::Always(false) {
            self.integer_motion = Choice::read(bits)?;
        }
        if ordered {
            self.clock.bits = bits.byte(3)? + 1;
        }
        Ok(())
    }

    fn read_colors(&mut self, bits: &mut Bits<'_>, profile: u8) -> Result<(), Error> {
        /// BT.709 primaries, sRGB transfer, no matrix.
        const RGB: (u8, u8, u8) = (1, 13, 0);
        let high = bits.flag()?;
        let most = high && profile == 2 && bits.flag()?;
        self.depth = match (high, most) {
            (false, _) => 8,
            (_, false) => 10,
            _ => 12,
        };
        let mono = profile != 1 && bits.flag()?;
        if bits.flag()? {
            self.color.primaries = bits.byte(8)?;
            self.color.transfer = bits.byte(8)?;
            self.color.matrix = bits.byte(8)?;
        }
        let Color {
            primaries,
            transfer,
            matrix,
            ..
        } = self.color;
        if !mono && (primaries, transfer, matrix) == RGB {
            self.color.full_range = true;
            self.layout = Layout::Yuv444;
            self.separate_chroma_q = bits.flag()?;
            return Ok(());
        }
        self.color.full_range = bits.flag()?;
        if mono {
            self.layout = Layout::Mono;
            return Ok(());
        }
        self.layout = match profile {
            0 => Layout::Yuv420,
            1 => Layout::Yuv444,
            2 if self.depth < 12 => Layout::Yuv422,
            2 if !bits.flag()? => Layout::Yuv444,
            2 if bits.flag()? => Layout::Yuv420,
            2 => Layout::Yuv422,
            _ => return Err(Error::Unsupported),
        };
        if self.layout == Layout::Yuv420 {
            // where the chroma samples are
            bits.skip(2);
        }
        self.separate_chroma_q = bits.flag()?;
        Ok(())
    }

    /// The layers shown at an operating point, the first one when there is no such.
    pub(super) fn layers(&self, point: u8) -> u16 {
        let point = self.points.get(usize::from(point));
        point
            .or(self.points.first())
            .map_or(0, |point| point.layers)
    }

    /// Bits of the time a shown frame carries.
    pub(super) fn presentation_bits(&self) -> usize {
        let model = self.model.filter(|_| !self.equal_intervals);
        model.map_or(0, |model| model.presentation_bits.into())
    }

    /// Bits of the times at which a frame of `layer` leaves the buffer. `None` without a model.
    pub(super) fn removal_bits(&self, layer: Layer) -> Option<usize> {
        let model = self.model?;
        let points = self.points.iter();
        let told = points.filter(|point| point.modelled && layer.is_in(point.layers));
        Some(told.count() * usize::from(model.removal_bits))
    }
}

fn model(bits: &mut Bits<'_>) -> Result<Model, Error> {
    let delay_bits = bits.byte(5)? + 1;
    bits.skip(32);
    Ok(Model {
        delay_bits,
        removal_bits: bits.byte(5)? + 1,
        presentation_bits: bits.byte(5)? + 1,
    })
}
