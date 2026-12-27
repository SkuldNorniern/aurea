//! FLAC, which loses nothing.

mod predict;
mod residual;

use alloc::vec::Vec;
use core::array::from_fn;
use core::fmt::{Debug, Formatter, Result as FmtResult};

use crate::Error;
use crate::bits::Bits;

/// The bytes of a stream's description.
const INFO: usize = 34;

/// Decodes the frames of one track.
///
/// Up to 24 bits a sample, and up to eight channels.
///
/// ```no_run
/// use aurea_audio::flac::Decoder;
///
/// # fn next_packet() -> Option<Vec<u8>> { None }
/// # fn f(info: &[u8]) -> Result<(), aurea_audio::Error> {
/// let mut decoder = Decoder::new(info)?;
/// let mut samples = Vec::new();
/// while let Some(packet) = next_packet() {
///     decoder.decode(&packet, &mut samples)?;
///     println!("{} samples", samples.len() / usize::from(decoder.channels()));
/// }
/// # Ok(())
/// # }
/// ```
pub struct Decoder {
    rate: u32,
    channels: u8,
    bits: u32,
    /// The samples of each channel, one after the other.
    blocks: Vec<i32>,
}

/// What two channels hold.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Joined {
    None,
    LeftSide,
    SideRight,
    MidSide,
}

impl Debug for Decoder {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Decoder").finish_non_exhaustive()
    }
}

impl Decoder {
    /// `info` is the stream's description, the `STREAMINFO` of the file. [`Error::Unsupported`] for
    /// more than 24 bits.
    pub fn new(info: &[u8]) -> Result<Self, Error> {
        let info: &[u8; INFO] = info.first_chunk().ok_or(Error::Damaged)?;
        let mut fields = Bits::new(&info[10..]);
        let (rate, channels) = (fields.take(20), fields.byte(3) + 1);
        let bits = fields.take(5) + 1;
        if rate == 0 || bits < 4 {
            return Err(Error::Damaged);
        }
        if bits > 24 {
            return Err(Error::Unsupported);
        }
        Ok(Self {
            rate,
            channels,
            bits,
            blocks: Vec::new(),
        })
    }

    /// Samples in a second, of each channel.
    #[must_use]
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// How many channels there are, in the order of WAV files.
    #[must_use]
    pub fn channels(&self) -> u8 {
        self.channels
    }

    /// Decodes a frame into `samples`, one of each channel in turn. Empty after an error, and the
    /// next frame can still be decoded.
    pub fn decode(&mut self, packet: &[u8], samples: &mut Vec<f32>) -> Result<(), Error> {
        samples.clear();
        let bits = &mut Bits::new(packet);
        let (len, joined) = self.read_header(bits)?;
        self.blocks.clear();
        self.blocks.resize(len * usize::from(self.channels), 0);
        for (channel, block) in self.blocks.chunks_exact_mut(len).enumerate() {
            // a difference takes a bit more
            let wide = match joined {
                Joined::None => false,
                Joined::SideRight => channel == 0,
                Joined::LeftSide | Joined::MidSide => channel == 1,
            };
            read_block(bits, self.bits + u32::from(wide), block)?;
        }
        bits.align();
        let end = bits.place() / 8;
        bits.check()?;
        // the two bytes after make the sum 0
        if checksum(packet.get(..end + 2).ok_or(Error::Damaged)?) != 0 {
            return Err(Error::Damaged);
        }
        self.split(len, joined);
        self.give(len, samples);
        Ok(())
    }

    /// The samples of each channel, and what the channels hold.
    fn read_header(&self, bits: &mut Bits<'_>) -> Result<(usize, Joined), Error> {
        if bits.take(15) != 0b111_1111_1111_1100 {
            return Err(Error::Damaged);
        }
        bits.skip(1);
        let (size, rate) = (bits.index(4), bits.take(4));
        let layout = bits.byte(4);
        let depth = bits.index(3);
        bits.skip(1);
        // the number of the frame, whose first byte tells its length
        let len = (bits.peek().leading_ones() as usize).max(1);
        bits.skip(8 * len);
        let len = match size {
            0 => return Err(Error::Damaged),
            1 => 192,
            2..=5 => 144 << size,
            6 => bits.index(8) + 1,
            7 => bits.index(16) + 1,
            _ => 1 << size,
        };
        bits.skip(match rate {
            12 => 8,
            13 | 14 => 16,
            _ => 0,
        });
        bits.skip(8);
        let (channels, joined) = match layout {
            8 => (2, Joined::LeftSide),
            9 => (2, Joined::SideRight),
            10 => (2, Joined::MidSide),
            _ => (layout + 1, Joined::None),
        };
        let depth = [self.bits, 8, 12, 0, 16, 20, 24, 32][depth];
        if channels != self.channels || depth != self.bits {
            return Err(Error::Damaged);
        }
        Ok((len, joined))
    }

    /// Turns joined channels into left and right.
    fn split(&mut self, len: usize, joined: Joined) {
        let (first, second) = self.blocks.split_at_mut(len);
        let pairs = first.iter_mut().zip(second);
        match joined {
            Joined::None => {}
            Joined::LeftSide => pairs.for_each(|(left, side)| *side = left.wrapping_sub(*side)),
            Joined::SideRight => pairs.for_each(|(side, right)| *side = side.wrapping_add(*right)),
            Joined::MidSide => pairs.for_each(|(mid, side)| {
                // the middle lost its last bit, which is that of the difference
                let sum = mid.wrapping_mul(2) | (*side & 1);
                (*mid, *side) = (sum.wrapping_add(*side) >> 1, sum.wrapping_sub(*side) >> 1);
            }),
        }
    }

    fn give(&self, len: usize, samples: &mut Vec<f32>) {
        #[allow(clippy::cast_precision_loss)]
        let scale = 1.0 / (1 << (self.bits - 1)) as f32;
        // 24 bits fit a float
        #[allow(clippy::cast_precision_loss)]
        let sample = |x: i32| x as f32 * scale;
        if let 2 = self.channels {
            let (left, right) = self.blocks.split_at(len);
            let pairs = left.iter().zip(right);
            samples.extend(pairs.flat_map(|(left, right)| [sample(*left), sample(*right)]));
            return;
        }
        for at in 0..len {
            let row = self.blocks.iter().skip(at).step_by(len);
            samples.extend(row.map(|x| sample(*x)));
        }
    }
}

/// Reads the samples of a channel, of `width` bits each.
fn read_block(bits: &mut Bits<'_>, width: u32, block: &mut [i32]) -> Result<(), Error> {
    if bits.flag() {
        return Err(Error::Damaged);
    }
    let kind = bits.index(6);
    // low bits that are 0 in all samples
    let mut spare = 0;
    if bits.flag() {
        spare = bits.peek().leading_zeros() + 1;
        bits.skip(spare as usize);
    }
    let width = width.checked_sub(spare).filter(|width| *width > 0);
    let width = width.ok_or(Error::Damaged)?;
    match kind {
        0 => block.fill(signed(bits, width)),
        1 => {
            for sample in &mut *block {
                *sample = signed(bits, width);
            }
        }
        8..=12 => {
            let order = kind - 8;
            read_first(bits, width, order, block)?;
            residual::read(bits, order, block)?;
            predict::fixed(order, block);
        }
        32.. => {
            let order = kind - 31;
            read_first(bits, width, order, block)?;
            let precision = bits.take(4) + 1;
            let shift = bits.take(5);
            // 16 bits are not used, and no shift is to the left
            if precision == 16 || shift > 15 {
                return Err(Error::Damaged);
            }
            let factors: [i32; 32] = from_fn(|at| {
                if at < order {
                    signed(bits, precision)
                } else {
                    0
                }
            });
            residual::read(bits, order, block)?;
            predict::linear(&factors[..order], shift, width + precision, block);
        }
        _ => return Err(Error::Damaged),
    }
    if spare > 0 {
        for sample in block {
            *sample <<= spare;
        }
    }
    Ok(())
}

/// Reads the first samples, which are as they are.
fn read_first(
    bits: &mut Bits<'_>,
    width: u32,
    order: usize,
    block: &mut [i32],
) -> Result<(), Error> {
    for sample in block.get_mut(..order).ok_or(Error::Damaged)? {
        *sample = signed(bits, width);
    }
    Ok(())
}

/// A number of `width` bits with a sign, 1 to 32.
fn signed(bits: &mut Bits<'_>, width: u32) -> i32 {
    (bits.take(width) << (32 - width)).cast_signed() >> (32 - width)
}

/// For each byte and how many bytes come after it, up to 7, what it adds to the sum.
static SUMS: [[u16; 256]; 8] = sums();

const fn sums() -> [[u16; 256]; 8] {
    let mut sums = [[0; 256]; 8];
    let mut at = 0;
    while at < 256 {
        #[allow(clippy::cast_possible_truncation)]
        let mut sum = (at as u16) << 8;
        let mut after = 0;
        while after < 8 {
            let mut bit = 0;
            while bit < 8 {
                sum = if sum & 0x8000 == 0 {
                    sum << 1
                } else {
                    sum << 1 ^ 0x8005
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

fn checksum(bytes: &[u8]) -> u16 {
    let (blocks, rest) = bytes.as_chunks::<8>();
    let sum = blocks.iter().fold(0, |sum: u16, block| {
        let mut block = *block;
        let [high, low] = sum.to_be_bytes();
        block[0] ^= high;
        block[1] ^= low;
        let parts = block.iter().zip(SUMS.iter().rev());
        parts.fold(0, |sum, (byte, sums)| sum ^ sums[usize::from(*byte)])
    });
    rest.iter().fold(sum, |sum, byte| {
        let [high, low] = sum.to_be_bytes();
        u16::from_be_bytes([low, 0]) ^ SUMS[0][usize::from(high ^ byte)]
    })
}
