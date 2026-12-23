//! How a band is halved, in time or into both channels: an angle says how loud each half is, and
//! from it follows how many bits each gets. Both sides count these alike, so all is in integers.

use super::allocation::BIT;
use super::tables::WIDTH_LOGS;
use crate::opus::range::{Range, bits_of};

/// The angle of a second half with all the sound.
const FULL: i32 = 16384;

/// Two halves of a band.
pub(super) struct Halves {
    angle: i32,
    /// How loud each half is.
    pub(super) gains: [f32; 2],
    /// Whether the second channel is turned over.
    pub(super) is_turned: bool,
    /// How many bits more the first half gets than the second, negated.
    lean: i32,
}

/// What is halved.
#[derive(Clone, Copy)]
pub(super) struct Whole {
    pub(super) band: usize,
    /// Two to this times the shortest frame is the length the halves are of.
    pub(super) size: i32,
    /// The amplitudes in each half.
    pub(super) len: i32,
    pub(super) bits: i32,
    pub(super) kind: Kind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// Halves that are not blocks of their own.
    Even,
    /// Blocks one after the other.
    Blocks,
    /// Both channels.
    Channels,
    /// Both channels, with one shape.
    Joined,
}

/// `a * b` in 32768ths, rounded.
fn mul(a: i32, b: i32) -> i32 {
    (a * b + 16384) >> 15
}

/// The cosine of an angle, in 32768ths.
fn cos(angle: i32) -> i32 {
    let x = (angle * angle + 4096) >> 13;
    32768 - x + mul(x, mul(x, mul(-626, x) + 8277) - 7651)
}

/// The logarithm of the tangent of an angle, in 2048ths, from its sine and cosine.
fn log_tan(sin: i32, cos: i32) -> i32 {
    let split = |x: i32| {
        let bits = bits_of(x.unsigned_abs()).cast_signed();
        let x = x << (15 - bits);
        (bits, mul(x, mul(x, -2597) + 7932))
    };
    let ((sin_bits, sin), (cos_bits, cos)) = (split(sin), split(cos));
    (sin_bits - cos_bits) * 2048 + sin - cos
}

impl Whole {
    /// How many steps the angle has.
    fn steps(&self) -> i32 {
        const PARTS: [i32; 8] = [16384, 17866, 19483, 21247, 23170, 25267, 27554, 30048];
        let log = WIDTH_LOGS[self.band] + self.size * BIT;
        let is_two = self.kind == Kind::Channels && self.len == 2;
        let offset = (log >> 1) - if is_two { 16 } else { 4 };
        let places = 2 * self.len - 1 - i32::from(is_two);
        let bits = (self.bits + places * offset) / places;
        let bits = bits.min(self.bits - log - 4 * BIT).min(8 * BIT);
        if self.kind == Kind::Joined || bits < BIT / 2 {
            1
        } else {
            let steps = PARTS[(bits & 7).unsigned_abs() as usize] >> (14 - (bits >> 3));
            (steps + 1) >> 1 << 1
        }
    }

    fn read_step(&self, range: &mut Range<'_>, steps: i32) -> i32 {
        let steps = steps.unsigned_abs();
        let middle = steps / 2;
        let step = match self.kind {
            // up to the middle three times as likely
            Kind::Channels if self.len > 2 => {
                let near = 3 * (middle + 1);
                range.find(near + middle, |place| {
                    if place < near {
                        (place / 3 * 3, place / 3 * 3 + 3, place / 3)
                    } else {
                        (place, place + 1, place - near + middle + 1)
                    }
                })
            }
            // likelier the nearer to the middle
            Kind::Even => {
                let total = (middle + 1) * (middle + 1);
                range.find(total, |place| {
                    if place < middle * (middle + 1) / 2 {
                        let step = ((8 * place + 1).isqrt() - 1) / 2;
                        let low = step * (step + 1) / 2;
                        (low, low + step + 1, step)
                    } else {
                        let root = (8 * (total - place - 1) + 1).isqrt();
                        let step = (2 * (steps + 1) - root) / 2;
                        let share = steps + 1 - step;
                        let low = total - share * (share + 1) / 2;
                        (low, low + share, step)
                    }
                })
            }
            _ => range.even(steps + 1),
        };
        step.cast_signed()
    }

    /// Reads the angle. `left` are the bits left for the frame.
    pub(super) fn read(&self, range: &mut Range<'_>, left: i32) -> Halves {
        let steps = self.steps();
        let (mut angle, mut is_turned) = (0, false);
        if steps > 1 {
            angle = self.read_step(range, steps) * FULL / steps;
        } else if matches!(self.kind, Kind::Channels | Kind::Joined) {
            is_turned = self.bits > 2 * BIT && left > 2 * BIT && range.rare(2);
        }
        let (gains, lean) = match angle {
            0 => ([32767, 0], -FULL),
            FULL => ([0, 32767], FULL),
            _ => {
                let [first, second] = [cos(angle), cos(FULL - angle)];
                let lean = mul((self.len - 1) << 7, log_tan(second, first));
                ([first, second], lean)
            }
        };
        #[allow(clippy::cast_precision_loss)]
        let gains = gains.map(|gain| gain as f32 / 32768.0);
        Halves {
            angle,
            gains,
            is_turned,
            lean,
        }
    }
}

impl Halves {
    /// Which half has sound, or both.
    pub(super) fn sounding(&self) -> [bool; 2] {
        [self.angle != FULL, self.angle != 0]
    }

    /// Whether the second half is the louder one.
    pub(super) fn is_second_louder(&self) -> bool {
        self.angle > FULL / 2
    }

    /// Gives the quieter of two blocks more, as `whole` has them.
    pub(super) fn favour_quiet(&mut self, whole: &Whole) {
        if self.angle % FULL == 0 {
            return;
        }
        self.lean = if self.is_second_louder() {
            // what comes before a loud part is not heard as well
            self.lean - (self.lean >> (4 - whole.size))
        } else {
            (self.lean + ((whole.len * BIT) >> (5 - whole.size))).min(0)
        };
    }

    /// Shares `bits` between the halves.
    pub(super) fn share(&self, bits: i32) -> [i32; 2] {
        let first = ((bits - self.lean) / 2).min(bits).max(0);
        [first, bits - first]
    }

    /// How many bits go on to the other half when one was given `given` and used `used`. `to` is
    /// the other.
    pub(super) fn carry(&self, given: i32, used: i32, to: usize) -> i32 {
        let over = given - used;
        if over > 3 * BIT && self.sounding()[to] {
            over - 3 * BIT
        } else {
            0
        }
    }
}
