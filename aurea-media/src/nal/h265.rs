//! The units of H.265.

use super::Unit;
use super::bits::Bits;

/// What the unit `unit` is.
pub(super) fn kind(unit: &[u8]) -> Unit {
    let [first, second, ..] = unit else {
        return Unit::Nothing;
    };
    // other layers are no part of the plain picture
    if (first & 1, second >> 3) != (0, 0) {
        return Unit::Nothing;
    }
    match first >> 1 {
        kind @ 0..=31 => Unit::Slice {
            is_first: unit.get(2).is_some_and(|byte| byte & 0x80 != 0),
            is_key: (16..=23).contains(&kind),
        },
        32 => Unit::Video,
        33 => Unit::Sequence,
        34 => Unit::Picture,
        35 => Unit::Mark,
        38 => Unit::Nothing,
        39 | 41..=44 | 48..=55 => Unit::Before,
        _ => Unit::After,
    }
}

impl Bits {
    /// Passes over the profile and the level, and those of up to 7 layers.
    fn skip_profiles(&mut self, layers: usize) {
        self.at += 96;
        if layers == 0 {
            return;
        }
        // whether each layer has them. There is room for 8
        let told = [(); 8].map(|()| [self.bit(), self.bit()]);
        for [has_profile, has_level] in told.into_iter().take(layers) {
            self.at += if has_profile { 88 } else { 0 };
            self.at += if has_level { 8 } else { 0 };
        }
    }
}

/// Width and height of the pictures of the sequence parameter set `set`.
pub(super) fn size(set: &[u8]) -> Option<(u32, u32)> {
    let mut bits = Bits::new(set.get(2..)?);
    bits.bits(4);
    let layers = bits.bits(3);
    bits.bit();
    bits.skip_profiles(layers as usize);
    bits.number();
    let chroma = bits.number();
    if chroma == 3 {
        bits.bit();
    }
    let size = (bits.number(), bits.number());
    let across = if matches!(chroma, 1 | 2) { 2 } else { 1 };
    let down = if chroma == 1 { 2 } else { 1 };
    bits.cut(size, (across, down))
}
