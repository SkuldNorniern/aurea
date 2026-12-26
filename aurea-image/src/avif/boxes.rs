//! The boxes an ISO media file is made of, and the numbers in them.

use crate::Error;

/// Reads big-endian numbers from the front of `bytes`.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Reader<'a>(pub(super) &'a [u8]);

impl<'a> Reader<'a> {
    pub(super) fn take(&mut self, len: usize) -> Result<&'a [u8], Error> {
        let (taken, rest) = self.0.split_at_checked(len).ok_or(Error::Damaged)?;
        self.0 = rest;
        Ok(taken)
    }

    /// A number of up to 8 bytes, 0 for none.
    pub(super) fn number(&mut self, bytes: usize) -> Result<u64, Error> {
        let bytes = self.take(bytes)?;
        Ok(bytes
            .iter()
            .fold(0, |number, &byte| number << 8 | u64::from(byte)))
    }

    pub(super) fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }

    pub(super) fn u16(&mut self) -> Result<u16, Error> {
        let &[high, low] = self.take(2)? else {
            return Err(Error::Damaged);
        };
        Ok(u16::from_be_bytes([high, low]))
    }

    pub(super) fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from(self.u16()?) << 16 | u32::from(self.u16()?))
    }

    /// A number of 2 bytes, or 4 if `wide`.
    pub(super) fn u16_or_u32(&mut self, wide: bool) -> Result<u32, Error> {
        if wide {
            self.u32()
        } else {
            self.u16().map(u32::from)
        }
    }

    /// The version and flags in front of many boxes.
    pub(super) fn version(&mut self) -> Result<(u8, u32), Error> {
        let both = self.u32()?;
        Ok((both.to_be_bytes()[0], both & 0xFF_FFFF))
    }

    /// The next box: its kind and what is in it.
    pub(super) fn next_box(&mut self) -> Result<Option<(&'a [u8], Reader<'a>)>, Error> {
        if self.0.is_empty() {
            return Ok(None);
        }
        let size = self.u32()?;
        let kind = self.take(4)?;
        let content = match size {
            // up to the end
            0 => self.0.len(),
            1 => {
                let size = usize::try_from(self.number(8)?).map_err(|_| Error::Damaged)?;
                size.checked_sub(16).ok_or(Error::Damaged)?
            }
            _ => (size as usize).checked_sub(8).ok_or(Error::Damaged)?,
        };
        Ok(Some((kind, Reader(self.take(content)?))))
    }
}
