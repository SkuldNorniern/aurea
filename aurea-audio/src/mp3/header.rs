//! What comes before the sound in a packet.

use super::HALF;
use crate::Error;
use crate::bits::Bits;

/// The bytes of a header.
const LEN: usize = 4;

pub(super) struct Header {
    /// Whether it has two granules, as the first version, and not one.
    pub(super) is_full: bool,
    /// Which of the rates it has, from 11025 Hz on.
    pub(super) rate: usize,
    pub(super) channels: usize,
    /// Whether two channels are a sum and a difference.
    pub(super) is_joined: bool,
    /// Whether the high part of two channels is one with a direction.
    pub(super) has_places: bool,
}

/// How a channel is coded in a granule.
#[derive(Clone, Copy, Default)]
pub(super) struct Granule {
    /// The bits of its scales and its amplitudes.
    pub(super) len: usize,
    /// How many pairs come before the amplitudes that are 1 at most.
    pub(super) pairs: usize,
    pub(super) gain: i32,
    /// How many bits its scales take, in one number.
    pub(super) scale_bits: u32,
    pub(super) window: Window,
    /// Whether the lowest bands are as in long blocks.
    pub(super) is_mixed: bool,
    /// The books of three parts, and the first two in bands.
    pub(super) books: [usize; 3],
    pub(super) parts: [usize; 2],
    pub(super) short_gains: [i32; 3],
    pub(super) is_steep: bool,
    pub(super) has_coarse_scales: bool,
    pub(super) fours: usize,
    /// Which groups of scales are those of the granule before.
    pub(super) kept: u32,
}

/// How a block fades in and out.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Window {
    #[default]
    Long,
    /// Before short ones.
    Start,
    Short,
    /// After short ones.
    Stop,
}

pub(super) struct Side {
    /// How many bytes before this packet the sound starts.
    pub(super) back: usize,
    pub(super) granules: [[Granule; 2]; 2],
}

impl Header {
    /// Reads a header with what follows it, and gives the bytes both took.
    pub(super) fn read(packet: &[u8]) -> Result<(Self, Side, usize), Error> {
        let bits = &mut Bits::new(packet);
        let is_start = bits.take(11) == 0x7FF;
        let version = bits.index(2);
        let layer = bits.take(2);
        let has_sum = !bits.flag();
        bits.skip(4);
        let rate = bits.index(2);
        bits.skip(2);
        let (mode, places) = (bits.take(2), bits.take(2));
        bits.skip(4);
        if !is_start || version == 1 || layer != 1 || rate == 3 {
            return Err(Error::Damaged);
        }
        if has_sum {
            bits.skip(16);
        }
        let header = Self {
            is_full: version == 3,
            rate: rate + [0, 0, 3, 6][version],
            channels: if mode == 3 { 1 } else { 2 },
            is_joined: mode == 1 && places & 2 != 0,
            has_places: mode == 1 && places & 1 != 0,
        };
        let side = header.read_side(bits)?;
        bits.check()?;
        let len = LEN + if has_sum { 2 } else { 0 } + header.side_len();
        Ok((header, side, len))
    }

    fn side_len(&self) -> usize {
        match (self.is_full, self.channels) {
            (true, 1) | (false, 2) => 17,
            (true, _) => 32,
            (false, _) => 9,
        }
    }

    pub(super) fn granules(&self) -> usize {
        if self.is_full { 2 } else { 1 }
    }

    fn read_side(&self, bits: &mut Bits<'_>) -> Result<Side, Error> {
        let mut side = Side {
            back: bits.index(if self.is_full { 9 } else { 8 }),
            granules: [[Granule::default(); 2]; 2],
        };
        // left for the use of others
        bits.skip(match (self.is_full, self.channels) {
            (true, 1) => 5,
            (true, _) => 3,
            (false, channels) => channels,
        });
        if self.is_full {
            for channel in &mut side.granules[1][..self.channels] {
                channel.kept = bits.take(4);
            }
        }
        for granule in &mut side.granules[..self.granules()] {
            for channel in &mut granule[..self.channels] {
                self.read_granule(bits, channel)?;
            }
        }
        Ok(side)
    }

    fn read_granule(&self, bits: &mut Bits<'_>, granule: &mut Granule) -> Result<(), Error> {
        granule.len = bits.index(12);
        granule.pairs = bits.index(9);
        granule.gain = i32::from(bits.byte(8)) - 210;
        granule.scale_bits = bits.take(if self.is_full { 4 } else { 9 });
        if bits.flag() {
            let kind = bits.take(2);
            granule.is_mixed = bits.flag();
            granule.window = match kind {
                // long ones do not say so
                0 => return Err(Error::Damaged),
                1 => Window::Start,
                2 => Window::Short,
                _ => Window::Stop,
            };
            granule.books = [bits.index(5), bits.index(5), 0];
            granule.short_gains = [0; 3].map(|_| i32::from(bits.byte(3)));
            granule.parts = [8, usize::MAX];
        } else {
            granule.books = [0; 3].map(|_| bits.index(5));
            let first = bits.index(4) + 1;
            granule.parts = [first, first + bits.index(3) + 1];
        }
        granule.is_steep = self.is_full && bits.flag();
        granule.has_coarse_scales = bits.flag();
        granule.fours = bits.index(1);
        if granule.pairs * 2 > HALF {
            return Err(Error::Damaged);
        }
        Ok(())
    }
}
