//! What the values of a tile are read with (8.3 of the specification). Each list has, for every
//! value, the chance of it or a lower one, then how often one was read.

/// Statistics of modes.
#[derive(Clone)]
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
    pub(super) vector_joint: [u16; 5],
    /// Down, then across, as all of a vector.
    pub(super) vector_sign: [[u16; 3]; 2],
    pub(super) vector_class: [[u16; 12]; 2],
    pub(super) vector_unit: [[u16; 3]; 2],
    pub(super) vector_bits: [[[u16; 3]; 10]; 2],
}

/// Statistics of coefficients, most by the transform's size and whether it is of chroma.
#[derive(Clone)]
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
