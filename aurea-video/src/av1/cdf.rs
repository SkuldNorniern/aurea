//! What the values of a tile are read with (8.3 of the specification). Each list has, for every
//! value, the chance of it or a lower one, then how often one was read.

use alloc::boxed::Box;
use alloc::sync::Arc;

use super::tables::{COEFFICIENTS, MODES, MOVES};

/// Statistics of modes.
#[derive(Clone, Debug)]
pub(super) struct Modes {
    /// By the modes above and at the left.
    pub(super) luma_mode: [[[u16; 14]; 5]; 5],
    /// By the luma mode.
    pub(super) chroma_mode: [[u16; 15]; 13],
    /// Of blocks too large to follow luma.
    pub(super) chroma_mode_large: [[u16; 14]; 13],
    pub(super) angle: [[u16; 8]; 8],
    pub(super) copy: [u16; 3],
    pub(super) partition_8: [[u16; 5]; 4],
    /// Of blocks of 16, 32 and 64.
    pub(super) partition: [[[u16; 11]; 4]; 3],
    pub(super) partition_128: [[u16; 9]; 4],
    pub(super) transform_8: [[u16; 3]; 3],
    /// Of 16, 32 and 64.
    pub(super) transform: [[[u16; 4]; 3]; 3],
    pub(super) transform_split: [[u16; 3]; 21],
    pub(super) recursive_mode: [u16; 6],
    pub(super) recursive: [[u16; 3]; 22],
    pub(super) segment: [[u16; 9]; 3],
    pub(super) skip: [[u16; 3]; 3],
    pub(super) has_palette_luma: [[[u16; 3]; 3]; 7],
    pub(super) has_palette_chroma: [[u16; 3]; 2],
    pub(super) palette_size_luma: [[u16; 8]; 7],
    pub(super) palette_size_chroma: [[u16; 8]; 7],
    /// By how many colours there are, from 2 on. Fewer end earlier.
    pub(super) palette_luma: [[[u16; 9]; 5]; 7],
    pub(super) palette_chroma: [[[u16; 9]; 5]; 7],
    pub(super) delta_q: [u16; 5],
    pub(super) delta_filter: [u16; 5],
    /// When each direction and plane has its own.
    pub(super) delta_filters: [[u16; 5]; 4],
    /// Transform types of predicted blocks up to 8 across, then others.
    pub(super) intra_type_all: [[[u16; 8]; 13]; 2],
    pub(super) intra_type: [[[u16; 6]; 13]; 3],
    /// Transform types of copied blocks up to 8 across, of 16, then with the reduced set.
    pub(super) copy_type_all: [[u16; 17]; 2],
    pub(super) copy_type_16: [u16; 13],
    pub(super) copy_type: [[u16; 3]; 4],
    pub(super) cfl_signs: [u16; 9],
    pub(super) cfl_alpha: [[u16; 17]; 6],
    pub(super) wiener: [u16; 3],
    pub(super) self_guided: [u16; 3],
    pub(super) restoration: [u16; 4],
    /// Of blocks copied from the frame itself.
    pub(super) vectors: Vectors,
}

/// Statistics of how far blocks moved.
#[derive(Clone, Debug)]
pub(super) struct Vectors {
    pub(super) joint: [u16; 5],
    /// Down, then across.
    pub(super) ways: [VectorWay; 2],
}

/// Statistics of a vector in one direction.
#[derive(Clone, Debug)]
pub(super) struct VectorWay {
    pub(super) sign: [u16; 3],
    pub(super) class: [u16; 12],
    /// Of the lowest class: the samples, then the quarters by them, and the eighths.
    pub(super) low: [u16; 3],
    pub(super) low_quarters: [[u16; 5]; 2],
    pub(super) low_eighth: [u16; 3],
    /// Of the others.
    pub(super) bits: [[u16; 3]; 10],
    pub(super) quarters: [u16; 5],
    pub(super) eighth: [u16; 3],
}

/// Statistics of blocks in frames that are predicted from others.
#[derive(Clone, Debug)]
pub(super) struct Moves {
    /// How luma is predicted without another frame, by the size.
    pub(super) mode: [[u16; 14]; 4],
    pub(super) segment_predicted: [[u16; 3]; 3],
    pub(super) is_copied: [[u16; 3]; 4],
    pub(super) skip_mode: [[u16; 3]; 3],
    /// Whether the vector is another than those of blocks nearby, that of the frame, the likeliest
    /// or a further one. The first is true for no.
    pub(super) new: [[u16; 3]; 6],
    pub(super) global: [[u16; 3]; 2],
    pub(super) near: [[u16; 3]; 6],
    pub(super) further: [[u16; 3]; 3],
    /// The same of blocks with two references.
    pub(super) modes_two: [[u16; 9]; 8],
    /// Whether there are two references, and whether they are on both sides in time.
    pub(super) two: [[u16; 3]; 5],
    pub(super) both_ways: [[u16; 3]; 5],
    pub(super) one_way_reference: [[[u16; 3]; 3]; 3],
    pub(super) first: [[[u16; 3]; 3]; 3],
    pub(super) second: [[[u16; 3]; 2]; 3],
    pub(super) single: [[[u16; 3]; 6]; 3],
    pub(super) filter: [[u16; 4]; 16],
    /// The kind of motion, or only whether it overlaps, by the block's number.
    pub(super) motion: [[u16; 4]; 22],
    pub(super) overlapped: [[u16; 3]; 22],
    /// Blending with a prediction from the samples around.
    pub(super) blend_intra: [[u16; 3]; 3],
    pub(super) blend_intra_mode: [[u16; 5]; 3],
    pub(super) blend_intra_wedge: [[u16; 3]; 22],
    /// How two predictions are blended: with a mask or not, evenly or by time, and the mask.
    pub(super) masked: [[u16; 3]; 6],
    pub(super) even: [[u16; 3]; 6],
    pub(super) mask: [[u16; 3]; 22],
    pub(super) wedge: [[u16; 17]; 22],
    pub(super) vectors: Vectors,
}

/// Statistics of coefficients, most by the transform's size and whether it is of chroma.
#[derive(Clone, Debug)]
pub(super) struct Coefficients {
    pub(super) all_zero: [[[u16; 3]; 13]; 5],
    /// Where the coefficients end, by how many there may be.
    pub(super) end_16: [[[u16; 6]; 2]; 2],
    pub(super) end_32: [[[u16; 7]; 2]; 2],
    pub(super) end_64: [[[u16; 8]; 2]; 2],
    pub(super) end_128: [[[u16; 9]; 2]; 2],
    pub(super) end_256: [[[u16; 10]; 2]; 2],
    pub(super) end_512: [[u16; 11]; 2],
    pub(super) end_1024: [[u16; 12]; 2],
    pub(super) end_extra: [[[[u16; 3]; 9]; 2]; 5],
    pub(super) dc_sign: [[[u16; 3]; 3]; 2],
    /// Of the last coefficient, which is not 0.
    pub(super) last: [[[[u16; 4]; 4]; 2]; 5],
    pub(super) base: [[[[u16; 5]; 42]; 2]; 5],
    /// What is added to a high one.
    pub(super) range: [[[[u16; 5]; 21]; 2]; 5],
}

/// All that a frame's tiles start from.
#[derive(Clone, Debug)]
pub(super) struct Statistics {
    pub(super) modes: Box<Modes>,
    pub(super) moves: Box<Moves>,
    pub(super) coefficients: Box<Coefficients>,
}

impl Statistics {
    /// Those of a frame that starts without another, with the quantizer `base`.
    pub(super) fn first(base: u8) -> Arc<Self> {
        let level = usize::from(base > 20) + usize::from(base > 60) + usize::from(base > 120);
        Arc::new(Self {
            modes: Box::new(MODES),
            moves: Box::new(MOVES),
            coefficients: Box::new(COEFFICIENTS[level].clone()),
        })
    }

    /// Forgets how often values were read, as the next frame counts anew.
    pub(super) fn recount(&mut self) {
        self.modes.recount();
        // palettes of fewer colours end earlier
        for lists in [&mut self.modes.palette_luma, &mut self.modes.palette_chroma] {
            for (at, lists) in lists.iter_mut().enumerate() {
                lists.iter_mut().for_each(|list| list[at + 2] = 0);
            }
        }
        self.moves.recount();
        self.coefficients.recount();
    }
}

/// Lists that count how often they were read.
trait Recount {
    fn recount(&mut self);
}

impl<const N: usize> Recount for [u16; N] {
    fn recount(&mut self) {
        self[N - 1] = 0;
    }
}

impl<T: Recount, const N: usize> Recount for [T; N] {
    fn recount(&mut self) {
        self.iter_mut().for_each(T::recount);
    }
}

/// Recounts every field. One that is missing does not build.
macro_rules! recount {
    ($name:ident { $($field:ident),* $(,)? }) => {
        impl Recount for $name {
            fn recount(&mut self) {
                let Self { $($field),* } = self;
                $($field.recount();)*
            }
        }
    };
}

recount!(Modes {
    luma_mode,
    chroma_mode,
    chroma_mode_large,
    angle,
    copy,
    partition_8,
    partition,
    partition_128,
    transform_8,
    transform,
    transform_split,
    recursive_mode,
    recursive,
    segment,
    skip,
    has_palette_luma,
    has_palette_chroma,
    palette_size_luma,
    palette_size_chroma,
    palette_luma,
    palette_chroma,
    delta_q,
    delta_filter,
    delta_filters,
    intra_type_all,
    intra_type,
    copy_type_all,
    copy_type_16,
    copy_type,
    cfl_signs,
    cfl_alpha,
    wiener,
    self_guided,
    restoration,
    vectors,
});
recount!(Vectors { joint, ways });
recount!(VectorWay {
    sign,
    class,
    low,
    low_quarters,
    low_eighth,
    bits,
    quarters,
    eighth,
});
recount!(Moves {
    mode,
    segment_predicted,
    is_copied,
    skip_mode,
    new,
    global,
    near,
    further,
    modes_two,
    two,
    both_ways,
    one_way_reference,
    first,
    second,
    single,
    filter,
    motion,
    overlapped,
    blend_intra,
    blend_intra_mode,
    blend_intra_wedge,
    masked,
    even,
    mask,
    wedge,
    vectors,
});
recount!(Coefficients {
    all_zero,
    end_16,
    end_32,
    end_64,
    end_128,
    end_256,
    end_512,
    end_1024,
    end_extra,
    dc_sign,
    last,
    base,
    range,
});
