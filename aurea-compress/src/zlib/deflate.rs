//! Compresses into zlib streams. Matches come from hash chains with one step of lazy matching, and
//! each block goes out in the smallest of its own Huffman codes, the fixed codes, or stored.

use super::{DISTANCE_BASE, DISTANCE_EXTRA, LENGTH_BASE, LENGTH_EXTRA, ORDER};
use crate::adler::Adler;
use alloc::vec;
use alloc::vec::Vec;
use core::iter::repeat_n;

const WINDOW: usize = 1 << 15;
const HASH_BITS: u32 = 16;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
/// Bytes a position's hash covers.
const HASHED: usize = 4;
/// Candidates looked at per position.
const CHAIN: usize = 48;
/// A match this long is taken without looking further.
const NICE: usize = 128;
/// A match this long skips the lazy look one byte on.
const LAZY: usize = 16;
/// Past a match this long the lazy look walks a quarter of the chain.
const GOOD: usize = 8;
/// Past a copy this long that overlaps itself, only its last period goes in the chains.
const LONG: usize = 64;
/// Symbols per block. Each block gets its own codes.
const BLOCK: usize = 1 << 15;
/// Positions go in `u32`, so longer input starts a fresh window every this many bytes.
const SEGMENT: usize = 1 << 31;
const END_OF_BLOCK: usize = 256;

/// Appends `data` to `out` as a zlib stream (RFC 1950) that [`inflate`](super::inflate) reads.
///
/// ```
/// use aurea_compress::zlib;
///
/// let text = b"hello hello hello hello".repeat(20);
/// let mut packed = Vec::new();
/// zlib::deflate(&text, &mut packed);
/// assert!(packed.len() < text.len() / 4);
/// let mut back = Vec::new();
/// zlib::inflate(&packed, text.len(), &mut back).unwrap();
/// assert_eq!(back, text);
/// ```
pub fn deflate(data: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(&[0x78, 0x9c]);
    let mut bits = Bits {
        out,
        buf: 0,
        count: 0,
    };
    let mut matcher = Matcher::new();
    let mut tokens = Tokens::new();
    let segments = data.chunks(SEGMENT);
    let last_segment = segments.len().saturating_sub(1);
    for (index, segment) in segments.enumerate() {
        matcher.reset();
        matcher.run(segment, &mut tokens, &mut bits, index == last_segment);
    }
    if data.is_empty() {
        tokens.flush(&[], &mut bits, true);
    }
    bits.align();
    let mut adler = Adler::default();
    adler.update(data);
    bits.out.extend_from_slice(&adler.value().to_be_bytes());
}

/// Bits packed low bit first.
struct Bits<'a> {
    out: &'a mut Vec<u8>,
    buf: u64,
    count: u32,
}

impl Bits<'_> {
    /// Puts the low `count` bits of `value`, `count` at most 32.
    fn put(&mut self, value: u32, count: u32) {
        self.buf |= u64::from(value) << self.count;
        self.count += count;
        if self.count >= 32 {
            self.out.extend_from_slice(&(self.buf as u32).to_le_bytes());
            self.buf >>= 32;
            self.count -= 32;
        }
    }

    /// Fills the last byte with zeros.
    fn align(&mut self) {
        while self.count > 0 {
            self.out.push(self.buf as u8);
            self.buf >>= 8;
            self.count = self.count.saturating_sub(8);
        }
        self.buf = 0;
    }
}

/// Finds earlier copies of the bytes ahead.
struct Matcher {
    /// Newest position plus one with each hash, zero for none.
    head: Vec<u32>,
    /// How far back the position before each with its hash is, by position in the window:
    /// zero for none. Half the size of positions, so more of it stays in cache.
    prev: Vec<u16>,
    /// Next position to put in the chains.
    inserted: usize,
    /// The distance of the last copy made, zero before any.
    last: usize,
}

#[derive(Clone, Copy)]
struct Match {
    len: usize,
    distance: usize,
}

const NONE: Match = Match {
    len: 0,
    distance: 0,
};

impl Matcher {
    fn new() -> Self {
        Self {
            head: vec![0; 1 << HASH_BITS],
            prev: vec![0; WINDOW],
            inserted: 0,
            last: 0,
        }
    }

    fn reset(&mut self) {
        self.head.fill(0);
        self.prev.fill(0);
        self.inserted = 0;
        self.last = 0;
    }

    /// Four bytes go in, so a chain holds few positions that can't make a match.
    fn hash(data: &[u8], at: usize) -> usize {
        let word = u32::from_le_bytes(*data[at..].first_chunk().unwrap_or(&[0; HASHED]));
        (word.wrapping_mul(0x9e37_79b1) >> (32 - HASH_BITS)) as usize
    }

    /// Chains every position before `end`.
    fn insert_until(&mut self, data: &[u8], end: usize) {
        let end = end.min(data.len().saturating_sub(HASHED - 1));
        let start = self.inserted;
        if start >= end {
            return;
        }
        // each window of four bytes is one position's hash input
        for (at, word) in (start..end).zip(data[start..end + HASHED - 1].windows(HASHED)) {
            let word = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
            let hash = (word.wrapping_mul(0x9e37_79b1) >> (32 - HASH_BITS)) as usize;
            self.prev[at % WINDOW] = link(at, self.head[hash]);
            self.head[hash] = at as u32 + 1;
        }
        self.inserted = self.inserted.max(end);
    }

    /// The longest earlier copy of the bytes at `at` longer than `beat`, then chains `at`.
    fn search(&mut self, data: &[u8], at: usize, beat: usize) -> Match {
        self.insert_until(data, at);
        let limit = data.len().saturating_sub(at).min(MAX_MATCH);
        if limit < HASHED || beat >= limit {
            self.insert_until(data, at + 1);
            return NONE;
        }
        let hash = Self::hash(data, at);
        // a far last copy's distance first: text repeating a block keeps it, past near likenesses
        // that fill the chain, and a whole copy there skips the chain
        let mut seed = NONE;
        if (MAX_MATCH + 1..=at.min(WINDOW)).contains(&self.last)
            && word(data, at - self.last) == word(data, at)
        {
            let from = at - self.last;
            let len = common(&data[from..from + limit], &data[at..at + limit]);
            if len > beat {
                seed = Match {
                    len,
                    distance: self.last,
                };
            }
        }
        // a run of a short pattern has the same copy much nearer, which the walk finds
        let run = at >= HASHED && word(data, at) == word(data, at - HASHED);
        let best = if seed.len >= limit && !run {
            seed
        } else {
            // walked as if there were none, so a short seed doesn't shorten the walk
            let walked = self.walk(data, at, limit, self.head[hash] as usize, beat);
            // on a tie the nearer: cheaper to send, and a copy of itself chains less
            let nearer = walked.len == seed.len && walked.distance < seed.distance;
            if walked.len > seed.len || nearer {
                walked
            } else {
                seed
            }
        };
        self.prev[at % WINDOW] = link(at, self.head[hash]);
        self.head[hash] = at as u32 + 1;
        self.inserted = at + 1;
        if best.distance == 0 || best.len < MIN_MATCH {
            return NONE;
        }
        // A 3 byte match far back costs more than its literals.
        if best.len == MIN_MATCH && best.distance > 4096 {
            return NONE;
        }
        best
    }

    /// Follows the chain from `candidate` for a copy of the `limit` bytes at `at` longer than
    /// `beat`. Its distance is zero when there is none.
    fn walk(
        &self,
        data: &[u8],
        at: usize,
        limit: usize,
        mut candidate: usize,
        beat: usize,
    ) -> Match {
        let ahead = &data[at..at + limit];
        let mut best = Match {
            len: beat,
            distance: 0,
        };
        let chain = if beat >= GOOD { CHAIN / 4 } else { CHAIN };
        // what a longer match must share: they only change with the best
        let start = word(ahead, 0);
        let mut end = best.len.max(3) - 3;
        let mut tail = word(ahead, end);
        for _ in 0..chain {
            if candidate == 0 {
                break;
            }
            let from = candidate - 1;
            let distance = at - from;
            if distance > WINDOW {
                break;
            }
            let earlier = &data[from..from + limit];
            // best.len < limit holds: a match as long as limit ends the walk. A longer match
            // shares the four bytes ending one past the best, and the first four turn away other
            // hashes.
            if word(earlier, end) == tail && word(earlier, 0) == start {
                let len = common(earlier, ahead);
                if len > best.len {
                    best = Match { len, distance };
                    if len >= NICE.min(limit) {
                        break;
                    }
                    end = len - 3;
                    tail = word(ahead, end);
                }
            }
            // a link inside the window is never written over before the walk gets to it
            match self.prev[from % WINDOW] {
                0 => break,
                back => candidate -= usize::from(back),
            }
        }
        best
    }

    /// Turns `data` into symbols, sending a block whenever enough have gathered.
    fn run(&mut self, data: &[u8], tokens: &mut Tokens, bits: &mut Bits, last: bool) {
        let mut at = 0;
        let mut current = self.search(data, 0, 0);
        while at < data.len() {
            if current.len == 0 {
                tokens.literal(data[at]);
                at += 1;
                current = self.search(data, at, 0);
            } else {
                if current.len < LAZY && at + 1 < data.len() {
                    let next = self.search(data, at + 1, current.len);
                    if next.len > current.len {
                        tokens.literal(data[at]);
                        at += 1;
                        current = next;
                        tokens.flush_if_full(data, at, bits);
                        continue;
                    }
                }
                tokens.copy(current);
                self.last = current.distance;
                at += current.len;
                // A long copy of itself repeats every `distance` bytes: its last `distance`
                // positions hold every phase of it, so only those go in the chains. Any other
                // copy goes in whole, as later text may match its middle.
                if current.len >= LONG && current.distance < current.len {
                    self.inserted = self.inserted.max(at - current.distance - HASHED);
                }
                self.insert_until(data, at);
                current = self.search(data, at, 0);
            }
            tokens.flush_if_full(data, at, bits);
        }
        tokens.flush(data, bits, last);
    }
}

/// How far back from `at` the position plus one `newest` is, zero for none or past the window.
fn link(at: usize, newest: u32) -> u16 {
    let back = (at + 1).wrapping_sub(newest as usize);
    if newest != 0 && back <= WINDOW {
        back as u16
    } else {
        0
    }
}

/// The four bytes of `bytes` from `at`, which has them.
#[inline]
fn word(bytes: &[u8], at: usize) -> u32 {
    bytes[at..]
        .first_chunk()
        .map_or(0, |&chunk| u32::from_le_bytes(chunk))
}

/// Bytes the two slices share from the start.
fn common(a: &[u8], b: &[u8]) -> usize {
    let (a8, _) = a.as_chunks::<8>();
    let (b8, _) = b.as_chunks::<8>();
    let mut len = 0;
    for (x, y) in a8.iter().zip(b8) {
        let diff = u64::from_le_bytes(*x) ^ u64::from_le_bytes(*y);
        if diff != 0 {
            return len + (diff.trailing_zeros() / 8) as usize;
        }
        len += 8;
    }
    len + a[len..]
        .iter()
        .zip(&b[len..])
        .take_while(|(x, y)| x == y)
        .count()
}

/// Symbols of the block being gathered: a byte, or a copy as `len << 16 | distance`.
struct Tokens {
    symbols: Vec<u32>,
    literals: [u32; 286],
    distances: [u32; 30],
    /// Where in the input the block starts, for a stored block.
    start: usize,
}

impl Tokens {
    fn new() -> Self {
        Self {
            symbols: Vec::with_capacity(BLOCK),
            literals: [0; 286],
            distances: [0; 30],
            start: 0,
        }
    }

    fn literal(&mut self, byte: u8) {
        self.symbols.push(u32::from(byte));
        self.literals[usize::from(byte)] += 1;
    }

    fn copy(&mut self, found: Match) {
        self.symbols
            .push((found.len as u32) << 16 | found.distance as u32);
        self.literals[257 + length_code(found.len)] += 1;
        self.distances[distance_code(found.distance)] += 1;
    }

    fn flush_if_full(&mut self, data: &[u8], at: usize, bits: &mut Bits) {
        if self.symbols.len() >= BLOCK {
            self.send(&data[self.start..at], bits, false);
            self.start = at;
        }
    }

    fn flush(&mut self, data: &[u8], bits: &mut Bits, last: bool) {
        self.send(&data[self.start..], bits, last);
        self.start = 0;
    }

    /// Sends the gathered symbols, which spell `raw`, as one block.
    fn send(&mut self, raw: &[u8], bits: &mut Bits, last: bool) {
        self.literals[END_OF_BLOCK] += 1;
        let own = Codes::fit(&self.literals, &self.distances);
        let fixed = Codes::fixed();
        let extra: u64 = self.literals[257..]
            .iter()
            .zip(LENGTH_EXTRA)
            .chain(self.distances.iter().zip(DISTANCE_EXTRA))
            .map(|(&count, extra)| u64::from(count) * u64::from(extra))
            .sum();
        let own_bits = own.cost(&self.literals, &self.distances) + own.header_bits() + extra;
        let fixed_bits = fixed.cost(&self.literals, &self.distances) + extra;
        // past the 3 header bits: up to 7 to the byte, then 4 bytes a stored block
        let stored_bits = (raw.len() as u64 + 4 * raw.len().div_ceil(0xffff).max(1) as u64) * 8 + 7;
        if stored_bits <= own_bits.min(fixed_bits) {
            stored(raw, bits, last);
        } else if fixed_bits <= own_bits {
            bits.put(u32::from(last) | 1 << 1, 3);
            fixed.write_symbols(&self.symbols, bits);
        } else {
            bits.put(u32::from(last) | 2 << 1, 3);
            own.write_header(bits);
            own.write_symbols(&self.symbols, bits);
        }
        self.symbols.clear();
        self.literals = [0; 286];
        self.distances = [0; 30];
    }
}

fn stored(raw: &[u8], bits: &mut Bits, last: bool) {
    let mut blocks = raw.chunks(0xffff).peekable();
    if raw.is_empty() {
        bits.put(u32::from(last), 3);
        bits.align();
        bits.out.extend_from_slice(&[0, 0, 0xff, 0xff]);
    }
    while let Some(block) = blocks.next() {
        bits.put(u32::from(last && blocks.peek().is_none()), 3);
        bits.align();
        let len = block.len() as u16;
        bits.out.extend_from_slice(&len.to_le_bytes());
        bits.out.extend_from_slice(&(!len).to_le_bytes());
        bits.out.extend_from_slice(block);
    }
}

fn length_code(len: usize) -> usize {
    let n = len - MIN_MATCH;
    if n < 8 {
        n
    } else if len == MAX_MATCH {
        28
    } else {
        let top = n.ilog2() as usize;
        4 * (top - 1) + (n >> (top - 2) & 3)
    }
}

fn distance_code(distance: usize) -> usize {
    let n = distance - 1;
    if n < 4 {
        n
    } else {
        let top = n.ilog2() as usize;
        2 * top + (n >> (top - 1) & 1)
    }
}

/// Huffman codes for one block, bit reversed, ready to write.
struct Codes {
    /// All 288, as the fixed code counts the two that never appear.
    literal_lens: [u8; 288],
    literal_codes: [u16; 288],
    distance_lens: [u8; 30],
    distance_codes: [u16; 30],
}

impl Codes {
    fn fixed() -> Self {
        let mut literal_lens = [0; 288];
        for (symbol, len) in literal_lens.iter_mut().enumerate() {
            *len = match symbol {
                0..=143 => 8,
                144..=255 => 9,
                256..=279 => 7,
                _ => 8,
            };
        }
        Self::from_lens(literal_lens, [5; 30])
    }

    fn fit(literals: &[u32; 286], distances: &[u32; 30]) -> Self {
        let mut literal_lens = [0; 288];
        let mut distance_lens = [0; 30];
        lengths(literals, 15, &mut literal_lens[..286]);
        lengths(distances, 15, &mut distance_lens);
        Self::from_lens(literal_lens, distance_lens)
    }

    fn from_lens(literal_lens: [u8; 288], distance_lens: [u8; 30]) -> Self {
        let mut literal_codes = [0; 288];
        let mut distance_codes = [0; 30];
        canonical(&literal_lens, &mut literal_codes);
        canonical(&distance_lens, &mut distance_codes);
        Self {
            literal_lens,
            literal_codes,
            distance_lens,
            distance_codes,
        }
    }

    /// Bits the symbols take, without extra bits.
    fn cost(&self, literals: &[u32; 286], distances: &[u32; 30]) -> u64 {
        let sum = |counts: &[u32], lens: &[u8]| -> u64 {
            counts
                .iter()
                .zip(lens)
                .map(|(&count, &len)| u64::from(count) * u64::from(len))
                .sum()
        };
        sum(literals, &self.literal_lens) + sum(distances, &self.distance_lens)
    }

    /// Both code length lists run-length coded, and the code that writes them.
    fn header(&self) -> Header {
        let literal_count = 257
            + self.literal_lens[257..]
                .iter()
                .rposition(|&l| l != 0)
                .map_or(0, |i| i + 1);
        let distance_count = self
            .distance_lens
            .iter()
            .rposition(|&l| l != 0)
            .map_or(1, |i| i + 1);
        let mut all = Vec::with_capacity(literal_count + distance_count);
        all.extend_from_slice(&self.literal_lens[..literal_count]);
        all.extend_from_slice(&self.distance_lens[..distance_count]);
        let runs = runs(&all);
        let mut counts = [0u32; 19];
        for &(symbol, _) in &runs {
            counts[usize::from(symbol)] += 1;
        }
        let mut lens = [0u8; 19];
        lengths(&counts, 7, &mut lens);
        let mut codes = [0u16; 19];
        canonical(&lens, &mut codes);
        let code_count = 4.max(
            ORDER
                .iter()
                .rposition(|&s| lens[s] != 0)
                .map_or(0, |i| i + 1),
        );
        Header {
            literal_count,
            distance_count,
            code_count,
            runs,
            lens,
            codes,
        }
    }

    fn header_bits(&self) -> u64 {
        let header = self.header();
        let runs: u64 = header
            .runs
            .iter()
            .map(|&(symbol, _)| u64::from(header.lens[usize::from(symbol)]) + run_extra(symbol))
            .sum();
        14 + 3 * header.code_count as u64 + runs
    }

    fn write_header(&self, bits: &mut Bits) {
        let header = self.header();
        bits.put(header.literal_count as u32 - 257, 5);
        bits.put(header.distance_count as u32 - 1, 5);
        bits.put(header.code_count as u32 - 4, 4);
        for &symbol in &ORDER[..header.code_count] {
            bits.put(u32::from(header.lens[symbol]), 3);
        }
        for &(symbol, extra) in &header.runs {
            let symbol = usize::from(symbol);
            bits.put(
                u32::from(header.codes[symbol]),
                u32::from(header.lens[symbol]),
            );
            match symbol {
                16 => bits.put(u32::from(extra), 2),
                17 => bits.put(u32::from(extra), 3),
                18 => bits.put(u32::from(extra), 7),
                _ => {}
            }
        }
    }

    fn write_symbols(&self, symbols: &[u32], bits: &mut Bits) {
        for &symbol in symbols {
            if symbol < 256 {
                let s = symbol as usize;
                bits.put(
                    u32::from(self.literal_codes[s]),
                    u32::from(self.literal_lens[s]),
                );
                continue;
            }
            let (len, distance) = ((symbol >> 16) as usize, (symbol & 0xffff) as usize);
            // each code goes out with its extra bits: at most 15 and 13, so one put each
            let code = length_code(len);
            let size = u32::from(self.literal_lens[257 + code]);
            let extra = (len - usize::from(LENGTH_BASE[code])) as u32;
            bits.put(
                u32::from(self.literal_codes[257 + code]) | extra << size,
                size + u32::from(LENGTH_EXTRA[code]),
            );
            let code = distance_code(distance);
            let size = u32::from(self.distance_lens[code]);
            let extra = (distance - usize::from(DISTANCE_BASE[code])) as u32;
            bits.put(
                u32::from(self.distance_codes[code]) | extra << size,
                size + u32::from(DISTANCE_EXTRA[code]),
            );
        }
        bits.put(
            u32::from(self.literal_codes[END_OF_BLOCK]),
            u32::from(self.literal_lens[END_OF_BLOCK]),
        );
    }
}

struct Header {
    literal_count: usize,
    distance_count: usize,
    code_count: usize,
    /// Code length symbols with their extra bits.
    runs: Vec<(u8, u8)>,
    lens: [u8; 19],
    codes: [u16; 19],
}

fn run_extra(symbol: u8) -> u64 {
    match symbol {
        16 => 2,
        17 => 3,
        18 => 7,
        _ => 0,
    }
}

/// Code lengths as code length symbols: 16 repeats the last 3 to 6 times, 17 and 18 are 3 to 10
/// and 11 to 138 zeros.
fn runs(lens: &[u8]) -> Vec<(u8, u8)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < lens.len() {
        let len = lens[at];
        let mut run = lens[at..].iter().take_while(|&&l| l == len).count();
        at += run;
        if len == 0 {
            while run >= 11 {
                let take = run.min(138);
                out.push((18, (take - 11) as u8));
                run -= take;
            }
            if run >= 3 {
                out.push((17, (run - 3) as u8));
                run = 0;
            }
        } else {
            out.push((len, 0));
            run -= 1;
            while run >= 3 {
                let take = run.min(6);
                out.push((16, (take - 3) as u8));
                run -= take;
            }
        }
        out.extend(repeat_n((len, 0), run));
    }
    out
}

/// Code lengths for `counts`, none past `limit`. Every code is complete: a lone used symbol gets a
/// partner, so a reader that wants full codes takes it.
fn lengths(counts: &[u32], limit: u8, lens: &mut [u8]) {
    lens.fill(0);
    let mut used: Vec<usize> = (0..counts.len()).filter(|&s| counts[s] > 0).collect();
    match used.len() {
        0 => {
            lens[0] = 1;
            lens[1] = 1;
            return;
        }
        1 => {
            let other = usize::from(used[0] == 0);
            lens[used[0]] = 1;
            lens[other] = 1;
            return;
        }
        _ => {}
    }
    // least used first
    used.sort_by_key(|&s| (counts[s], s));
    let leaves = used.len();
    // Two queues: leaves in order, and merged nodes, which come out in order too.
    let mut weight: Vec<u64> = used.iter().map(|&s| u64::from(counts[s])).collect();
    let mut parent = vec![0usize; 2 * leaves - 1];
    let (mut leaf, mut node) = (0, leaves);
    weight.reserve(leaves - 1);
    for _ in 0..leaves - 1 {
        let mut pick = || {
            if leaf < leaves && (node >= weight.len() || weight[leaf] <= weight[node]) {
                leaf += 1;
                leaf - 1
            } else {
                node += 1;
                node - 1
            }
        };
        let (a, b) = (pick(), pick());
        let merged = weight.len();
        weight.push(weight[a] + weight[b]);
        parent[a] = merged;
        parent[b] = merged;
    }
    // depth from the root down, root last
    let mut depth = vec![0u8; 2 * leaves - 1];
    for index in (0..2 * leaves - 2).rev() {
        depth[index] = depth[parent[index]].saturating_add(1);
    }
    let mut per_len = [0u32; 256];
    for &d in &depth[..leaves] {
        per_len[usize::from(d.min(limit))] += 1;
    }
    // Clamping overfilled the tree. A leaf above the limit drops a level and takes a clamped
    // leaf as its sibling: one step less each time, so the code ends exactly full.
    let limit = usize::from(limit);
    let full = 1u64 << limit;
    let mut kraft: u64 = (1..=limit)
        .map(|l| u64::from(per_len[l]) << (limit - l))
        .sum();
    while kraft > full {
        let mut l = limit - 1;
        while per_len[l] == 0 {
            l -= 1;
        }
        per_len[l] -= 1;
        per_len[l + 1] += 2;
        per_len[limit] -= 1;
        kraft -= 1;
    }
    // the shortest lengths to the most used
    let mut l = 1;
    for &symbol in used.iter().rev() {
        while per_len[l] == 0 {
            l += 1;
        }
        per_len[l] -= 1;
        lens[symbol] = l as u8;
    }
}

/// Canonical codes for `lens`, bit reversed for writing low bit first.
fn canonical(lens: &[u8], codes: &mut [u16]) {
    let mut per_len = [0u16; 16];
    for &len in lens {
        per_len[usize::from(len)] += 1;
    }
    per_len[0] = 0;
    let mut next = [0u16; 16];
    let mut code = 0u16;
    for len in 1..16 {
        code = (code + per_len[len - 1]) << 1;
        next[len] = code;
    }
    for (symbol, &len) in lens.iter().enumerate() {
        if len > 0 {
            let len = usize::from(len);
            codes[symbol] = next[len].reverse_bits() >> (16 - len);
            next[len] += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{distance_code, length_code, lengths};
    use crate::zlib::{DISTANCE_BASE, LENGTH_BASE, deflate, inflate};
    use alloc::format;
    use alloc::string::String;
    use alloc::vec::Vec;
    use core::iter::repeat_n;

    #[test]
    fn length_and_distance_codes_match_their_bases() {
        for len in 3..=258 {
            let code = length_code(len);
            assert!(usize::from(LENGTH_BASE[code]) <= len, "{len}");
            assert!(
                code == 28 || len < usize::from(LENGTH_BASE[code + 1]),
                "{len}"
            );
        }
        for distance in 1..=32768 {
            let code = distance_code(distance);
            assert!(usize::from(DISTANCE_BASE[code]) <= distance, "{distance}");
            assert!(
                code == 29 || distance < usize::from(DISTANCE_BASE[code + 1]),
                "{distance}"
            );
        }
    }

    #[test]
    fn limited_lengths_stay_a_full_prefix_code() {
        // Fibonacci counts want a 30 deep tree.
        let mut counts = [0u32; 30];
        let (mut a, mut b) = (1u32, 1u32);
        for count in &mut counts {
            *count = a;
            (a, b) = (b, a + b);
        }
        let mut lens = [0u8; 30];
        lengths(&counts, 15, &mut lens);
        assert!(lens.iter().all(|&l| (1..=15).contains(&l)));
        let kraft: u64 = lens.iter().map(|&l| 1u64 << (15 - l)).sum();
        assert_eq!(kraft, 1 << 15);
    }

    fn round_trip(data: &[u8]) -> usize {
        let mut packed = Vec::new();
        deflate(data, &mut packed);
        let mut back = Vec::new();
        inflate(&packed, data.len(), &mut back).unwrap();
        assert_eq!(back, data);
        packed.len()
    }

    #[test]
    fn copies_of_a_block_past_the_window_stay_cheap() {
        // real text, so copies don't fall on the same offsets in each block, and alike lines,
        // whose near likenesses fill the chains before the copy a block back
        let alike: String = (0..600)
            .map(|i| {
                format!(
                    "    let value_{} = compute(&items[{}], {});
",
                    i % 97,
                    i % 13,
                    i % 7
                )
            })
            .collect();
        for block in [&include_bytes!("../zlib.rs")[..], alike.as_bytes()] {
            // from the third copy on the first is out of the window: only the copy before can
            // match
            let two = round_trip(&block.repeat(2));
            let six = round_trip(&block.repeat(6));
            assert!(
                (six - two) / 4 < block.len() / 50,
                "each further copy of {} bytes costs {} bytes",
                block.len(),
                (six - two) / 4
            );
        }
    }

    #[test]
    fn every_block_kind_reads_back() {
        assert!(round_trip(&[]) <= 8);
        round_trip(b"a");
        // fixed codes, with a 9 bit literal
        round_trip(&[0, 10, 20, 30, 255]);
        // stored: nothing repeats or skews
        let mut seed = 7u32;
        let noise: Vec<u8> = (0..200_000)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            })
            .collect();
        assert!(round_trip(&noise) < noise.len() + 64);
        // long runs and far copies across blocks and the window
        let mut mixed = Vec::new();
        for n in 0..40_000u32 {
            mixed.extend_from_slice(&n.to_le_bytes()[..2]);
            mixed.extend_from_slice(b"abcabcabc");
        }
        mixed.extend_from_slice(&noise[..50_000]);
        mixed.extend_from_slice(&noise[..50_000]);
        mixed.extend(repeat_n(0, 100_000));
        assert!(round_trip(&mixed) < mixed.len() / 3);
    }
}
