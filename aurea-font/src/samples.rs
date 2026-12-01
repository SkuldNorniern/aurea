//! Fonts the parity tests read: the embedded Tuffy, and installed fonts where present. Together
//! they cover TrueType and CFF outlines, collections, symbol maps, variable and monospace faces.

use std::fs::read;
use std::vec::Vec;

pub(crate) const TUFFY: &[u8] = include_bytes!("../../aurea-render/fonts/Tuffy.ttf");

const INSTALLED: [(&str, u32); 14] = [
    ("C:/Windows/Fonts/malgun.ttf", 1),
    ("C:/Windows/Fonts/arial.ttf", 1),
    ("C:/Windows/Fonts/ariali.ttf", 1),
    ("C:/Windows/Fonts/consola.ttf", 1),
    ("C:/Windows/Fonts/seguiemj.ttf", 1),
    ("C:/Windows/Fonts/simsun.ttc", 2),
    ("C:/Windows/Fonts/symbol.ttf", 1),
    ("C:/Windows/Fonts/bahnschrift.ttf", 1),
    ("C:/Windows/Fonts/SegUIVar.ttf", 1),
    ("C:/Windows/Fonts/DavidCLM-Bold.otf", 1),
    ("C:/Windows/Fonts/FrankRuhlHofshi-Regular.otf", 1),
    ("/System/Library/Fonts/Helvetica.ttc", 2),
    ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 1),
    ("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", 1),
];

/// Each sample's name, bytes and face count.
pub(crate) fn all() -> Vec<(&'static str, Vec<u8>, u32)> {
    let mut out = Vec::from([("Tuffy", TUFFY.to_vec(), 1)]);
    out.extend(
        INSTALLED
            .iter()
            .filter_map(|&(path, faces)| Some((path, read(path).ok()?, faces))),
    );
    out
}

/// Runs `check` on every face of every sample.
pub(crate) fn each_face(mut check: impl FnMut(&str, &[u8], u32)) {
    for (name, bytes, faces) in all() {
        (0..faces).for_each(|index| check(name, &bytes, index));
    }
}
