//! Variable-width LZW as GIF uses it: codes start at `min_code + 1` bits and the table resets on
//! the clear code, with entries built from the previous code and the first byte of the current one.

use crate::Error;
use alloc::vec::Vec;

pub(super) fn decode(data: &[u8], min_code: u32, limit: usize) -> Result<Vec<u8>, Error> {
    let clear = 1u32 << min_code;
    let end = clear + 1;
    let mut table: Vec<(u32, u8, u32)> = Vec::with_capacity(4096);
    let reset = |table: &mut Vec<(u32, u8, u32)>| {
        table.clear();
        for i in 0..clear {
            table.push((u32::MAX, i as u8, 1));
        }
        table.push((u32::MAX, 0, 0));
        table.push((u32::MAX, 0, 0));
    };
    reset(&mut table);
    let mut out: Vec<u8> = Vec::new();
    out.try_reserve_exact(limit).map_err(|_| Error::TooLarge)?;
    let mut size = min_code + 1;
    let mut previous: Option<u32> = None;
    let (mut buffer, mut bits, mut at) = (0u32, 0u32, 0usize);
    let mut scratch = Vec::new();
    while out.len() < limit {
        while bits < size {
            let Some(&byte) = data.get(at) else {
                return Ok(out);
            };
            buffer |= u32::from(byte) << bits;
            bits += 8;
            at += 1;
        }
        let code = buffer & ((1 << size) - 1);
        buffer >>= size;
        bits -= size;
        if code == clear {
            reset(&mut table);
            size = min_code + 1;
            previous = None;
            continue;
        }
        if code == end {
            break;
        }
        let first_of = |table: &Vec<(u32, u8, u32)>, mut c: u32| {
            while table[c as usize].0 != u32::MAX {
                c = table[c as usize].0;
            }
            table[c as usize].1
        };
        let known = (code as usize) < table.len();
        let emit = if known {
            code
        } else if let Some(p) = previous {
            if code as usize != table.len() {
                return Err(Error::Damaged);
            }
            let first = first_of(&table, p);
            let length = table[p as usize].2 + 1;
            table.push((p, first, length));
            code
        } else {
            return Err(Error::Damaged);
        };
        if known
            && let Some(p) = previous
            && table.len() < 4096
        {
            let first = first_of(&table, code);
            let length = table[p as usize].2 + 1;
            table.push((p, first, length));
        }
        scratch.clear();
        let mut c = emit;
        loop {
            let (prefix, byte, _) = table[c as usize];
            scratch.push(byte);
            if prefix == u32::MAX {
                break;
            }
            c = prefix;
        }
        for &byte in scratch.iter().rev() {
            if out.len() < limit {
                out.push(byte);
            }
        }
        previous = Some(code);
        if table.len() as u32 == 1 << size && size < 12 {
            size += 1;
        }
    }
    Ok(out)
}
