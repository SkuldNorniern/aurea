//! The music half: amplitudes of a transform, where the loudness of each band is always kept, and
//! its shape is as good as the bits allow.

mod allocation;
mod band;
mod bands;
mod change;
mod energy;
mod shape;
mod split;
mod synthesis;
mod tables;

use alloc::boxed::Box;
use core::ops::Range as Span;

use aurea_math::exp2;

use super::range::Range;
use crate::Error;
use allocation::Allocation;
use bands::{Kept, LONGEST, Shaping};
use energy::Loudness;
use synthesis::{Pitch, Synthesis};
pub(super) use synthesis::{Window, window};
use tables::{BANDS, EDGES, USUAL, width};

/// The samples of the shortest frame.
pub(super) const LEAST: usize = 120;

/// The loudness of nothing.
const SILENT: f32 = -28.0;

/// The loudness of the last frames when there were none.
const NONE: [Loudness; 3] = [
    [[0.0; BANDS]; 2],
    [[SILENT; BANDS]; 2],
    [[SILENT; BANDS]; 2],
];

/// What a frame is made of.
#[derive(Clone, Copy)]
pub(super) struct Frame {
    /// It has [`LEAST`] samples times two to this.
    pub(super) size: usize,
    /// The first band.
    pub(super) start: usize,
    /// Where the bands end.
    pub(super) end: usize,
    pub(super) channels: usize,
    /// Whether it is cut into the shortest blocks.
    pub(super) is_short: bool,
}

impl Frame {
    pub(super) fn len(&self) -> usize {
        LEAST << self.size
    }

    /// The amplitudes of a band.
    fn width(&self, band: usize) -> usize {
        width(band) << self.size
    }

    /// Where the amplitudes of a band are.
    fn span(&self, band: usize) -> Span<usize> {
        EDGES[band] << self.size..EDGES[band + 1] << self.size
    }

    fn blocks(&self) -> usize {
        if self.is_short { 1 << self.size } else { 1 }
    }
}

pub(super) struct Decoder {
    synthesis: Synthesis,
    channels: usize,
    /// The loudness of this frame, and of the two before that were not cut.
    loudness: [Loudness; 3],
    seed: u32,
    /// How many frames were lost.
    lost: u32,
    shapes: Box<Kept>,
    /// Shapes for higher bands to take over.
    kept: Box<Kept>,
}

/// Reads how each band changes its blocks.
fn read_changes(range: &mut Range<'_>, frame: &Frame) -> [i32; BANDS] {
    // by the size of the frame, whether it is cut, and the choice for all bands
    const CHANGES: [[[[i32; 2]; 2]; 2]; 4] = [
        [[[0, -1], [0, -1]], [[0, -1], [0, -1]]],
        [[[0, -1], [0, -2]], [[1, 0], [1, -1]]],
        [[[0, -2], [0, -3]], [[2, 0], [1, -1]]],
        [[[0, -2], [0, -3]], [[3, 0], [1, -1]]],
    ];
    let cut = u32::from(frame.is_short);
    let mut rarity = 4 - 2 * cut;
    let has_choice = frame.size > 0 && range.used() + rarity.cast_signed() < range.size();
    let size = range.size() - i32::from(has_choice);
    let (mut is_other, mut is_any) = (false, false);
    let mut others = [false; BANDS];
    for other in &mut others[frame.start..frame.end] {
        if range.used() + rarity.cast_signed() <= size {
            is_other ^= range.rare(rarity);
            is_any |= is_other;
        }
        *other = is_other;
        rarity = 5 - cut;
    }
    let [first, second] = CHANGES[frame.size][usize::from(frame.is_short)];
    let any = usize::from(is_any);
    let is_second = has_choice && first[any] != second[any] && range.rare(1);
    let changes = if is_second { second } else { first };
    others.map(|other| changes[usize::from(other)])
}

fn read_pitch(range: &mut Range<'_>) -> Pitch {
    if !range.rare(1) {
        return Pitch::NONE;
    }
    let octave = range.even(6);
    let period = (16 << octave) + range.plain(4 + octave) as usize - 1;
    let gain = f32::from(range.plain(3).to_le_bytes()[0] + 1) * 0.09375;
    let has_kind = range.used() + 2 <= range.size();
    let kind = if has_kind {
        range.symbol(&[2, 1, 1])
    } else {
        0
    };
    Pitch { period, gain, kind }
}

impl Decoder {
    pub(super) fn new(channels: usize) -> Self {
        Self {
            synthesis: Synthesis::new(channels),
            channels,
            loudness: NONE,
            seed: 0,
            lost: 0,
            shapes: Box::new([[0.0; LONGEST]; 2]),
            kept: Box::new([[0.0; LONGEST]; 2]),
        }
    }

    pub(super) fn reset(&mut self) {
        self.synthesis.reset();
        self.loudness = NONE;
        self.seed = 0;
        self.lost = 0;
    }

    /// Decodes a frame into `out`, one sample of each channel in turn.
    pub(super) fn decode(
        &mut self,
        range: &mut Range<'_>,
        mut frame: Frame,
        out: &mut [f32],
    ) -> Result<(), Error> {
        if frame.channels == 1 {
            let [left, right] = &mut self.loudness[0];
            for (left, right) in left.iter_mut().zip(right) {
                *left = left.max(*right);
            }
        }
        let used = range.used();
        let is_silent = used >= range.size() || used == 1 && range.rare(15);
        let mut pitch = Pitch::NONE;
        if is_silent {
            range.finish();
            self.loudness[0] = [[SILENT; BANDS]; 2];
        } else {
            if frame.start == 0 && range.used() + 16 <= range.size() {
                pitch = read_pitch(range);
            }
            self.read_shapes(range, &mut frame);
        }
        self.synthesize(&frame, is_silent);
        self.synthesis.filter(frame.len(), pitch);
        self.synthesis.finish(out);
        self.remember(&frame);
        self.seed = range.state();
        self.lost = 0;
        if range.is_over() {
            return Err(Error::Damaged);
        }
        Ok(())
    }

    fn read_shapes(&mut self, range: &mut Range<'_>, frame: &mut Frame) {
        let has = |range: &Range<'_>, bits: i32| range.used() + bits <= range.size();
        frame.is_short = frame.size > 0 && has(range, 3) && range.rare(3);
        let is_alone = has(range, 3) && range.rare(3);
        let [now, before, earlier] = &mut self.loudness;
        energy::read_coarse(range, frame, is_alone, now);
        let changes = read_changes(range, frame);
        let spread = if has(range, 4) {
            range.symbol(&[7, 2, 21, 2])
        } else {
            2
        };
        let shaping = Shaping { spread, changes };
        let allocation = Allocation::read(range, frame);
        energy::read_fine(range, frame, &allocation, now);
        let sounding = bands::read(
            range,
            frame,
            (&shaping, &allocation),
            &mut self.seed,
            &mut self.shapes,
            &mut self.kept,
        );
        let is_repaired = allocation.has_repair && range.plain(1) == 1;
        energy::read_rest(range, frame, &allocation, now);
        if is_repaired {
            let mut seed = self.seed;
            let loudness = [&*now, &*before, &*earlier];
            bands::repair(
                frame,
                &allocation,
                &sounding,
                loudness,
                &mut seed,
                &mut self.shapes,
            );
        }
    }

    /// Makes samples from the shapes, as loud as the bands are.
    fn synthesize(&mut self, frame: &Frame, is_silent: bool) {
        let mut amplitudes = [[0.0; LEAST << 3]; 2];
        if !is_silent {
            for (channel, amplitudes) in amplitudes.iter_mut().take(frame.channels).enumerate() {
                let usual = USUAL.iter().enumerate();
                for (band, usual) in usual.take(frame.end).skip(frame.start) {
                    let span = frame.span(band);
                    let loudness = self.loudness[0][channel][band] + usual;
                    let gain = exp2(loudness.min(32.0));
                    let shape = &self.shapes[channel][span.clone()];
                    for (amplitude, x) in amplitudes[span].iter_mut().zip(shape) {
                        *amplitude = x * gain;
                    }
                }
            }
        }
        let [left, right] = &mut amplitudes;
        if frame.channels == 2 && self.channels == 1 {
            for (left, right) in left.iter_mut().zip(&*right) {
                *left = (*left + right) / 2.0;
            }
        }
        for channel in 0..self.channels {
            let one = if channel < frame.channels { channel } else { 0 };
            let amplitudes = &amplitudes[one][..frame.len()];
            self.synthesis
                .transform(channel, amplitudes, frame.blocks());
        }
    }

    /// Keeps the loudness for the next frames.
    fn remember(&mut self, frame: &Frame) {
        let [now, before, earlier] = &mut self.loudness;
        if frame.channels == 1 {
            now[1] = now[0];
        }
        if frame.is_short {
            for (before, now) in before.iter_mut().flatten().zip(now.iter().flatten()) {
                *before = before.min(*now);
            }
        } else {
            *earlier = *before;
            *before = *now;
        }
        for band in (0..frame.start).chain(frame.end..BANDS) {
            for channel in 0..2 {
                now[channel][band] = 0.0;
                before[channel][band] = SILENT;
                earlier[channel][band] = SILENT;
            }
        }
    }

    /// Goes on with noise that gets quieter, in place of a frame that is lost.
    pub(super) fn conceal(&mut self, frame: &Frame, out: &mut [f32]) {
        let fall = if self.lost == 0 { 1.5 } else { 0.5 };
        self.lost += 1;
        let frame = Frame {
            channels: self.channels,
            is_short: false,
            ..*frame
        };
        for channel in 0..self.channels {
            for band in frame.start..frame.end {
                self.loudness[0][channel][band] -= fall;
                let span = frame.span(band);
                let shape = &mut self.shapes[channel][span];
                shape.fill_with(|| band::noise(&mut self.seed));
                shape::scale_to(shape, 1.0);
            }
        }
        self.synthesize(&frame, false);
        self.synthesis.finish(out);
    }

    /// Plays the end of the last frame out.
    pub(super) fn fade(&mut self, channels: usize, out: &mut [f32]) -> Result<(), Error> {
        let frame = Frame {
            size: 0,
            start: 0,
            end: BANDS,
            channels,
            is_short: false,
        };
        self.decode(&mut Range::new(&[255; 2]), frame, out)
    }
}
