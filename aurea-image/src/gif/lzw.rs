//! GIF's variable-width LZW, decoded to palette indices. Stops at the pixel limit or at the end
//! of the data.

use crate::{Error, filled};
use alloc::vec::Vec;

/// Codes have 12 bits at most.
const MOST: usize = 1 << 12;

/// The strings codes stand for, from the first one after the single indices. Each is one string
/// put out before and the index after it, so it lies in the output already.
struct Strings {
    /// Where each starts in the output, and how long it is.
    places: [(u32, u32); MOST],
    count: usize,
}

pub(super) fn decode(data: &[u8], min_code: u32, limit: usize) -> Result<Vec<u8>, Error> {
    let clear = 1usize << min_code;
    let end = clear + 1;
    let mut strings = Strings {
        places: [(0, 0); MOST],
        count: end + 1,
    };
    // both sides of an image have 16 bits
    let limit = u32::try_from(limit).map_err(|_| Error::TooLarge)?;
    let mut out = filled(limit as usize, 0)?;
    let mut at = 0;
    let mut size = min_code + 1;
    let mut previous: Option<(u32, u32)> = None;
    let (mut buffer, mut bits, mut input) = (0u32, 0u32, data.iter());
    while at < limit {
        while bits < size {
            let Some(&byte) = input.next() else {
                out.truncate(at as usize);
                return Ok(out);
            };
            buffer |= u32::from(byte) << bits;
            bits += 8;
        }
        let code = (buffer & ((1 << size) - 1)) as usize;
        buffer >>= size;
        bits -= size;
        if code == clear {
            strings.count = end + 1;
            size = min_code + 1;
            previous = None;
            continue;
        }
        if code == end {
            break;
        }
        // the index after the last string is the first of this one, wherever it is put
        if let Some((start, len)) = previous
            && strings.count < MOST
        {
            strings.places[strings.count] = (start, len + 1);
            strings.count += 1;
        }
        let len = if code < clear {
            out[at as usize] = code as u8;
            1
        } else if code < strings.count {
            let (start, len) = strings.places[code];
            let len = len.min(limit - at);
            copy(&mut out, start as usize, at as usize, len as usize);
            len
        } else {
            return Err(Error::Damaged);
        };
        previous = Some((at, len));
        at += len;
        if strings.count == 1 << size && size < 12 {
            size += 1;
        }
    }
    out.truncate(at as usize);
    Ok(out)
}

/// Copies `len` indices to `to`. The last can be the first of those written.
#[inline(always)]
fn copy(out: &mut [u8], from: usize, to: usize, len: usize) {
    let (before, after) = out.split_at_mut(to);
    let whole = before[from..].len().min(len);
    // most are short, and are done without a call
    for (to, from) in after[..whole].iter_mut().zip(&before[from..]) {
        *to = *from;
    }
    if whole < len {
        after[whole] = after[0];
    }
}
