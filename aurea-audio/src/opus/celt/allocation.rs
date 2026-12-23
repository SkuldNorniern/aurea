//! How many bits each band gets, which both sides work out alike from the bits there are. All in
//! eighths of a bit.

use core::array::from_fn;

use super::Frame;
use super::tables::{BANDS, CAPS, EDGES, QUALITIES, WIDTH_LOGS, width};
use crate::opus::range::Range;

/// One bit.
pub(super) const BIT: i32 = 8;

/// The most fine bits for the loudness of a band.
pub(super) const MOST_FINE: u32 = 8;

/// How many bits a number up to each needs, in eighths and rounded up.
const LOGS: [i32; 24] = [
    0, 8, 13, 16, 19, 21, 23, 24, 26, 27, 28, 29, 30, 31, 32, 32, 33, 34, 34, 35, 36, 36, 37, 37,
];

pub(super) struct Allocation {
    /// For the shape of each band.
    pub(super) shape: [i32; BANDS],
    /// Whole bits for the loudness of each band.
    pub(super) fine: [u32; BANDS],
    /// Whether a band comes last when bits are left.
    pub(super) late: [bool; BANDS],
    /// Where the bands with a shape end.
    pub(super) coded: usize,
    /// Bits that are over.
    pub(super) balance: i32,
    /// From which band on both channels have one shape.
    pub(super) joined: usize,
    /// Whether the channels before that are coded apart.
    pub(super) apart: bool,
    /// Whether a bit is put aside for [`repair`](super::bands::repair).
    pub(super) has_repair: bool,
}

pub(super) fn int(x: usize) -> i32 {
    i32::try_from(x).unwrap_or(i32::MAX)
}

/// The most each band can use.
fn caps(frame: &Frame) -> [i32; BANDS] {
    let caps = &CAPS[frame.size][frame.channels - 1];
    from_fn(|band| ((i32::from(caps[band]) + 64) * int(frame.channels * frame.width(band))) >> 2)
}

/// Reads what single bands get on top. Gives it with the bits left in all.
fn read_boosts(range: &mut Range<'_>, frame: &Frame, caps: &[i32; BANDS]) -> ([i32; BANDS], i32) {
    let mut boosts = [0; BANDS];
    let mut total = range.size() * BIT;
    let mut first_cost = 6_u32;
    for band in frame.start..frame.end {
        let width = int(frame.channels * frame.width(band));
        let step = (width * BIT).min(width.max(6 * BIT));
        let mut cost = first_cost;
        let boost = &mut boosts[band];
        while range.used_eighths() + cost.cast_signed() * BIT < total && *boost < caps[band] {
            if !range.rare(cost) {
                break;
            }
            *boost += step;
            total -= step;
            cost = 1;
        }
        if *boost > 0 {
            first_cost = (first_cost - 1).max(2);
        }
    }
    (boosts, total)
}

/// Bits put aside for choices that are read after the bands to skip.
struct Aside {
    skip: i32,
    joined: i32,
    apart: i32,
}

impl Aside {
    fn take(total: &mut i32, frame: &Frame) -> Self {
        let one = |total: &mut i32| {
            let bit = if *total >= BIT { BIT } else { 0 };
            *total -= bit;
            bit
        };
        let skip = one(total);
        let (mut joined, mut apart) = (0, 0);
        if frame.channels == 2 {
            joined = LOGS[frame.end - frame.start];
            if joined > *total {
                joined = 0;
            } else {
                *total -= joined;
                apart = one(total);
            }
        }
        Self {
            skip,
            joined,
            apart,
        }
    }
}

/// The bands of a frame being given their bits.
struct Bands<'a> {
    frame: &'a Frame,
    caps: [i32; BANDS],
    /// Below these a band gets no shape.
    floors: [i32; BANDS],
    /// One bit for each channel.
    least: i32,
    total: i32,
}

impl Bands<'_> {
    /// Gives the bands `wanted` bits. Those at the end that want too little get only their least,
    /// or nothing.
    fn fit(&self, wanted: &[i32; BANDS]) -> ([i32; BANDS], i32) {
        let mut given = [0; BANDS];
        let mut sum = 0;
        let mut is_enough = false;
        for band in (self.frame.start..self.frame.end).rev() {
            is_enough |= wanted[band] >= self.floors[band];
            let bits = if is_enough {
                wanted[band]
            } else if wanted[band] >= self.least {
                self.least
            } else {
                0
            };
            given[band] = bits.min(self.caps[band]);
            sum += given[band];
        }
        (given, sum)
    }

    /// The most that fits, between two of the qualities.
    fn share(&self, boosts: &[i32; BANDS], tilts: &[i32; BANDS]) -> ([i32; BANDS], i32) {
        let frame = self.frame;
        let plain = |quality: usize, band: usize| -> i32 {
            let per = i32::from(QUALITIES[quality][band]);
            let bits = (int(frame.channels * width(band)) * per) << frame.size >> 2;
            if bits > 0 {
                (bits + tilts[band]).max(0)
            } else {
                0
            }
        };
        let (mut low, mut high) = (1, QUALITIES.len() - 1);
        while low <= high {
            let middle = usize::midpoint(low, high);
            let wanted = from_fn(|band| plain(middle, band) + boosts[band]);
            if self.fit(&wanted).1 > self.total {
                high = middle - 1;
            } else {
                low = middle + 1;
            }
        }
        // `high` is the last that fits
        let from: [i32; BANDS] =
            from_fn(|band| plain(high, band) + if high > 0 { boosts[band] } else { 0 });
        let more: [i32; BANDS] = from_fn(|band| {
            let next = if low < QUALITIES.len() {
                plain(low, band)
            } else {
                (self.caps[band] + tilts[band]).max(0)
            };
            (next + boosts[band] - from[band]).max(0)
        });
        let between = |part: i32| from_fn(|band| from[band] + ((part * more[band]) >> 6));
        let (mut low, mut high) = (0, 64);
        for _ in 0..6 {
            let middle = i32::midpoint(low, high);
            if self.fit(&between(middle)).1 > self.total {
                high = middle;
            } else {
                low = middle;
            }
        }
        self.fit(&between(low))
    }

    /// Reads which bands at the end are left out, and gives where the others end. What those out
    /// had goes to the others.
    fn read_skips(
        &mut self,
        range: &mut Range<'_>,
        aside: &mut Aside,
        given: &mut [i32; BANDS],
        sum: &mut i32,
        keep: usize,
    ) -> usize {
        let start = self.frame.start;
        let mut end = self.frame.end;
        loop {
            let band = end - 1;
            if band <= keep {
                self.total += aside.skip;
                return end;
            }
            let spread = int(EDGES[end] - EDGES[start]);
            let left = self.total - *sum;
            let each = left / spread;
            let rest = left - each * spread;
            let over = (rest - int(EDGES[band] - EDGES[start])).max(0);
            let mut bits = given[band] + each * int(width(band)) + over;
            if bits >= self.floors[band].max(self.least + BIT) {
                if range.rare(1) {
                    return end;
                }
                *sum += BIT;
                bits -= BIT;
            }
            *sum -= given[band] + aside.joined;
            if aside.joined > 0 {
                aside.joined = LOGS[band - start];
            }
            *sum += aside.joined;
            given[band] = if bits >= self.least { self.least } else { 0 };
            *sum += given[band];
            end = band;
        }
    }
}

impl Allocation {
    /// Reads the choices and shares the bits left.
    pub(super) fn read(range: &mut Range<'_>, frame: &Frame) -> Self {
        let caps = caps(frame);
        let (boosts, left) = read_boosts(range, frame, &caps);
        let tilt = if range.used_eighths() + 6 * BIT <= left {
            int(range.symbol(&[2, 2, 5, 10, 22, 46, 22, 10, 5, 2, 2]))
        } else {
            5
        };
        let left = range.size() * BIT - range.used_eighths() - 1;
        let has_repair = frame.is_short && frame.size >= 2 && left >= int(frame.size + 2) * BIT;
        let mut total = (left - if has_repair { BIT } else { 0 }).max(0);
        let mut aside = Aside::take(&mut total, frame);
        let least = int(frame.channels) * BIT;
        let floors = from_fn(|band| ((3 * int(frame.width(band)) * BIT) >> 4).max(least));
        let tilts = from_fn(|band| {
            let after = int(frame.end.saturating_sub(band + 1));
            let bits = int(frame.channels * width(band)) * (tilt - 5 - int(frame.size)) * after;
            let single = if frame.width(band) == 1 { least } else { 0 };
            (((bits << frame.size) * BIT) >> 6) - single
        });
        let mut bands = Bands {
            frame,
            caps,
            floors,
            least,
            total,
        };
        let (mut given, mut sum) = bands.share(&boosts, &tilts);
        let boosted = (frame.start..frame.end)
            .rev()
            .find(|band| boosts[*band] > 0);
        let keep = boosted.unwrap_or(frame.start);
        let coded = bands.read_skips(range, &mut aside, &mut given, &mut sum, keep);

        let mut joined = 0;
        if aside.joined > 0 {
            let choices = coded + 1 - frame.start;
            joined = frame.start + range.even(u32::try_from(choices).unwrap_or(1)) as usize;
        }
        let mut apart = false;
        if joined <= frame.start {
            bands.total += aside.apart;
        } else if aside.apart > 0 {
            apart = range.rare(1);
        }
        let mut allocation = Self {
            shape: given,
            fine: [0; BANDS],
            late: [false; BANDS],
            coded,
            balance: 0,
            joined,
            apart,
            has_repair,
        };
        allocation.spread(frame, bands.total - sum);
        allocation.split(frame, &caps);
        allocation
    }

    /// Spreads what is left over the bands.
    fn spread(&mut self, frame: &Frame, left: i32) {
        let amplitudes = int(EDGES[self.coded] - EDGES[frame.start]);
        let each = left / amplitudes;
        let mut rest = left - each * amplitudes;
        for band in frame.start..self.coded {
            let more = rest.min(int(width(band)));
            self.shape[band] += each * int(width(band)) + more;
            rest -= more;
        }
    }

    /// Splits the bits of each band between its loudness and its shape.
    fn split(&mut self, frame: &Frame, caps: &[i32; BANDS]) {
        let channels = int(frame.channels);
        let mut balance = 0;
        let caps = caps.iter().enumerate();
        for (band, cap) in caps.take(self.coded).skip(frame.start) {
            let bits = self.shape[band] + balance;
            let mut over;
            let mut fine = 0;
            if frame.width(band) > 1 {
                over = (bits - cap).max(0);
                let bits = bits - over;
                (fine, self.late[band]) = self.fine_of(frame, band, bits);
                self.shape[band] = bits - channels * fine * BIT;
            } else {
                // only the sign
                over = (bits - channels * BIT).max(0);
                self.shape[band] = bits - over;
                self.late[band] = true;
            }
            if over > 0 {
                let more = (over / (channels * BIT)).min(MOST_FINE.cast_signed() - fine);
                fine += more;
                let more = more * channels * BIT;
                self.late[band] = more >= over - balance;
                over -= more;
            }
            self.fine[band] = fine.unsigned_abs();
            balance = over;
        }
        self.balance = balance;
        for band in self.coded..frame.end {
            self.fine[band] = (self.shape[band] / (channels * BIT)).unsigned_abs();
            self.shape[band] = 0;
            self.late[band] = self.fine[band] == 0;
        }
    }

    /// The fine bits of a band for each channel, and whether they are fewer than would be right.
    fn fine_of(&self, frame: &Frame, band: usize, bits: i32) -> (i32, bool) {
        let (channels, width) = (int(frame.channels), int(frame.width(band)));
        let is_joint = channels == 2 && width > 2 && !self.apart && band < self.joined;
        let parts = channels * width + i32::from(is_joint);
        let log = parts * (WIDTH_LOGS[band] + int(frame.size) * BIT);
        let mut offset = (log >> 1) - parts * 21;
        if width == 2 {
            offset += (parts * BIT) >> 2;
        }
        if bits + offset < parts * 2 * BIT {
            offset += log >> 2;
        } else if bits + offset < parts * 3 * BIT {
            offset += log >> 3;
        }
        let mut fine = ((bits + offset + parts * BIT / 2) / (parts * BIT)).max(0);
        if channels * fine > bits / BIT {
            fine = bits / (channels * BIT);
        }
        let fine = fine.min(MOST_FINE.cast_signed());
        (fine, fine * parts * BIT >= bits + offset)
    }
}
