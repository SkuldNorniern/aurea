//! The low bits of a wider integer, as a plain cast takes them: for values known to fit, or that
//! wrap on purpose as the reference decoder's do.

pub(crate) trait Low: Copy {
    /// The value's bytes, least significant first, padded to eight.
    fn bytes(self) -> [u8; 8];

    fn low_u8(self) -> u8 {
        self.bytes()[0]
    }

    fn low_i8(self) -> i8 {
        self.bytes()[0].cast_signed()
    }

    fn low_u16(self) -> u16 {
        let [a, b, ..] = self.bytes();
        u16::from_le_bytes([a, b])
    }

    fn low_i16(self) -> i16 {
        let [a, b, ..] = self.bytes();
        i16::from_le_bytes([a, b])
    }

    fn low_u32(self) -> u32 {
        let [a, b, c, d, ..] = self.bytes();
        u32::from_le_bytes([a, b, c, d])
    }
}

macro_rules! low {
    ($($t:ty),*) => {$(
        impl Low for $t {
            #[inline]
            fn bytes(self) -> [u8; 8] {
                let bytes = self.to_le_bytes();
                let mut out = [0; 8];
                out[..bytes.len()].copy_from_slice(&bytes);
                out
            }
        }
    )*};
}

low!(u16, i32, u32, i64, u64, usize);
