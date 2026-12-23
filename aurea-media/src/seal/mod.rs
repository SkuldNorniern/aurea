//! Encrypted packets, as ISO/IEC 23001-7 (CENC) and WebM have them. Keys come from the app.

mod aes;

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt::{Debug, Formatter, Result as FmtResult};

pub(crate) use aes::Aes;

/// What names a key, and the key itself.
pub(crate) type KeyId = [u8; 16];
pub(crate) type Secret = [u8; 16];

/// How a packet is encrypted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Mixed with encrypted numbers that count up: `cenc`, and WebM.
    Counter,
    /// In blocks that each need the one before: `cbcs`. After `sealed` of them, `clear` are not.
    Chain { sealed: u8, clear: u8 },
}

/// What it takes to open a packet, except for the key.
#[derive(Clone, Debug)]
pub(crate) struct Seal {
    pub(crate) id: KeyId,
    pub(crate) mode: Mode,
    pub(crate) start: [u8; 16],
    /// The lengths of bytes that are clear and of those after them that are not. All of the packet
    /// is encrypted when there are none.
    pub(crate) parts: Vec<(u32, u32)>,
}

/// The keys there are, and those that packets need.
#[derive(Clone, Default)]
pub(crate) struct Keys {
    known: Vec<(KeyId, Aes)>,
    wanted: Vec<KeyId>,
}

impl Debug for Keys {
    /// Only the names.
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_list()
            .entries(self.known.iter().map(|(id, _)| id))
            .finish()
    }
}

impl Keys {
    pub(crate) fn add(&mut self, id: KeyId, secret: Secret) {
        self.known.retain(|(other, _)| *other != id);
        self.known.push((id, Aes::new(secret)));
    }

    pub(crate) fn want(&mut self, id: KeyId) {
        if !self.wanted.contains(&id) {
            self.wanted.push(id);
        }
    }

    pub(crate) fn missing(&self) -> impl Iterator<Item = KeyId> {
        let wanted = self.wanted.iter().copied();
        wanted.filter(|id| self.get(id).is_none())
    }

    fn get(&self, id: &KeyId) -> Option<&Aes> {
        let mut known = self.known.iter();
        known.find(|(other, _)| other == id).map(|(_, aes)| aes)
    }

    /// `data` without its `seal`. `None` when the key is not there.
    pub(crate) fn open(&self, seal: &Seal, data: &[u8]) -> Option<Arc<[u8]>> {
        let aes = self.get(&seal.id)?;
        let mut data = data.to_vec();
        seal.open(aes, &mut data);
        Some(data.into())
    }
}

impl Seal {
    fn open(&self, aes: &Aes, data: &mut [u8]) {
        let all = [(0, u32::try_from(data.len()).unwrap_or(u32::MAX))];
        let parts = if self.parts.is_empty() {
            &all
        } else {
            &self.parts[..]
        };
        let mut counter = aes.count_from(self.start);
        let mut rest = data;
        for &(clear, sealed) in parts {
            // what a damaged packet has too little of stays as it is
            let Some((_, after)) = rest.split_at_mut_checked(clear as usize) else {
                return;
            };
            let Some((part, after)) = after.split_at_mut_checked(sealed as usize) else {
                return;
            };
            match self.mode {
                Mode::Counter => counter.mix(part),
                Mode::Chain { sealed, clear } => {
                    aes.open_pattern(self.start, part, (sealed.into(), clear.into()));
                }
            }
            rest = after;
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::{Keys, Mode, Seal};

    /// The key and the first two blocks of the examples in NIST SP 800-38A.
    const KEY: u128 = 0x2b7e_1516_28ae_d2a6_abf7_1588_09cf_4f3c;
    const PLAIN: [u128; 2] = [
        0x6bc1_bee2_2e40_9f96_e93d_7e11_7393_172a,
        0xae2d_8a57_1e03_ac9c_9eb7_6fac_45af_8e51,
    ];

    fn bytes(blocks: [u128; 2]) -> Vec<u8> {
        blocks.into_iter().flat_map(u128::to_be_bytes).collect()
    }

    fn open(mode: Mode, start: u128, parts: &[(u32, u32)], data: &[u8]) -> Vec<u8> {
        let mut keys = Keys::default();
        keys.add([7; 16], KEY.to_be_bytes());
        let seal = Seal {
            id: [7; 16],
            mode,
            start: start.to_be_bytes(),
            parts: parts.to_vec(),
        };
        keys.open(&seal, data).expect("the key").to_vec()
    }

    #[test]
    fn a_counter_goes_on_from_part_to_part() {
        let sealed = bytes([
            0x874d_6191_b620_e326_1bef_6864_990d_b6ce,
            0x9806_f66b_7970_fdff_8617_187b_b9ff_fdff,
        ]);
        let start = 0xf0f1_f2f3_f4f5_f6f7_f8f9_fafb_fcfd_feff;
        assert_eq!(open(Mode::Counter, start, &[], &sealed), bytes(PLAIN));
        let mut cut = sealed;
        cut.splice(5..5, [1, 2, 3]);
        let mut plain = bytes(PLAIN);
        plain.splice(5..5, [1, 2, 3]);
        assert_eq!(open(Mode::Counter, start, &[(0, 5), (3, 27)], &cut), plain);
    }

    #[test]
    fn a_chain_starts_again_in_each_part_and_leaves_what_is_clear() {
        let start = 0x0001_0203_0405_0607_0809_0a0b_0c0d_0e0f;
        let sealed = bytes([
            0x7649_abac_8119_b246_cee9_8e9b_12e9_197d,
            0x5086_cb9b_5072_19ee_95db_113a_9176_78b2,
        ]);
        let all = Mode::Chain {
            sealed: 1,
            clear: 0,
        };
        assert_eq!(open(all, start, &[], &sealed), bytes(PLAIN));
        let some = Mode::Chain {
            sealed: 1,
            clear: 9,
        };
        let half = [&sealed[..16], &[9; 20]].concat();
        let plain = [&bytes(PLAIN)[..16], &[9; 20]].concat();
        assert_eq!(
            open(
                some,
                start,
                &[(0, 36), (0, 36)],
                &[&half[..], &half].concat()
            ),
            [&plain[..], &plain].concat()
        );
    }
}
