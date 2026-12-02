//! Big-endian reads from a byte slice. Every read is bounds checked and gives `None` past the end.

/// A view of font bytes. Offsets count from the start of the view.
///
/// Reads are big-endian and checked: past the end they give `None`.
///
/// ```
/// use aurea_font::Data;
///
/// let data = Data::new(&[0x00, 0x01, 0x00, 0x02]);
/// assert_eq!(data.u16(0), Some(1));
/// assert_eq!(data.u16(2), Some(2));
/// assert_eq!(data.u16(4), None);
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct Data<'a>(&'a [u8]);

impl<'a> Data<'a> {
    /// A view of `bytes`.
    pub const fn new(bytes: &'a [u8]) -> Self {
        Self(bytes)
    }

    /// The bytes in view.
    pub const fn bytes(self) -> &'a [u8] {
        self.0
    }

    /// How many bytes are in view.
    pub const fn len(self) -> usize {
        self.0.len()
    }

    /// Whether the view is empty.
    pub const fn is_empty(self) -> bool {
        self.0.is_empty()
    }

    /// `len` bytes from `offset`, or `None` when they run past the end.
    pub fn slice(self, offset: usize, len: usize) -> Option<Self> {
        self.0.get(offset..offset.checked_add(len)?).map(Self)
    }

    /// Everything from `offset` on, or `None` when `offset` is past the end.
    pub fn from(self, offset: usize) -> Option<Self> {
        self.0.get(offset..).map(Self)
    }

    fn array<const N: usize>(self, offset: usize) -> Option<[u8; N]> {
        self.0.get(offset..offset.checked_add(N)?)?.try_into().ok()
    }

    /// The byte at `offset`.
    pub fn u8(self, offset: usize) -> Option<u8> {
        self.0.get(offset).copied()
    }

    /// The `uint16` at `offset`.
    pub fn u16(self, offset: usize) -> Option<u16> {
        self.array(offset).map(u16::from_be_bytes)
    }

    /// The `int16` at `offset`.
    pub fn i16(self, offset: usize) -> Option<i16> {
        self.array(offset).map(i16::from_be_bytes)
    }

    /// The `uint32` at `offset`.
    pub fn u32(self, offset: usize) -> Option<u32> {
        self.array(offset).map(u32::from_be_bytes)
    }

    /// The `Fixed` 16.16 number at `offset`, as `f32`.
    pub fn fixed(self, offset: usize) -> Option<f32> {
        let bits = i32::from_be_bytes(self.array(offset)?);
        // f32 keeps 24 of the 32 bits, enough for axis values and angles
        #[allow(clippy::cast_precision_loss)]
        let value = bits as f32;
        Some(value / 65536.0)
    }

    /// The four bytes at `offset`, as a tag.
    pub fn tag(self, offset: usize) -> Option<[u8; 4]> {
        self.array(offset)
    }

    /// The `Offset32` at `offset`, as a byte offset.
    pub fn offset32(self, offset: usize) -> Option<usize> {
        self.u32(offset).and_then(|v| usize::try_from(v).ok())
    }

    /// The `Offset16` or count at `offset`, as a `usize`.
    pub fn u16_usize(self, offset: usize) -> Option<usize> {
        self.u16(offset).map(usize::from)
    }
}

#[cfg(test)]
mod tests {
    use super::Data;

    #[test]
    fn reads_are_big_endian_and_bounded() {
        let d = Data::new(&[0x12, 0x34, 0x56, 0x78, 0xff]);
        assert_eq!(d.u16(0), Some(0x1234));
        assert_eq!(d.u32(0), Some(0x1234_5678));
        assert_eq!(d.i16(3), Some(0x78ff));
        assert_eq!(d.u16(4), None);
        assert_eq!(d.u32(usize::MAX), None);
        assert_eq!(d.slice(2, 3).map(Data::len), Some(3));
        assert!(d.slice(2, 4).is_none());
    }
}
