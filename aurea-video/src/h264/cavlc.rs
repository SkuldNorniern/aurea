//! Macroblocks in codes of different lengths (9.1 and 9.2 of the specification).

use super::coder::{Beside, Block, Coded, Coder, Of};
use super::levels::Levels;
use super::slice::Kind;
use super::tables::codes::{
    CODED, Codes, DC_ZEROS, LUMA_CODED, RUNS, TALL_DC_ZEROS, TOKENS, ZEROS,
};
use crate::Error;
use crate::common::nal::Bits;

pub(super) struct Cavlc<'a> {
    bits: Bits<'a>,
    /// How many macroblocks are skipped, when that was read and the next one that is not was not.
    skipped: Option<u32>,
}

impl<'a> Cavlc<'a> {
    pub(super) const fn new(bits: Bits<'a>) -> Self {
        Self {
            bits,
            skipped: None,
        }
    }

    #[inline(always)]
    fn code<const N: usize, const LEN: usize>(
        &mut self,
        codes: &Codes<N, LEN>,
        set: usize,
    ) -> usize {
        let (from, longest) = codes.places[set];
        let next = self.bits.peek() >> (32 - u32::from(longest));
        let code = codes.codes[usize::from(from) + next as usize];
        self.bits.skip(u32::from(code & 15));
        usize::from(code >> 4)
    }

    /// How many coefficients a block has, and how many of them are 1 at the end.
    #[inline(always)]
    fn token(&mut self, block: Block) -> Result<(usize, usize), Error> {
        let next = self.bits.peek();
        let set = match (block.of, block.beside) {
            (Of::ChromaFlat, _) => 3 + usize::from(block.most > 4),
            (_, 0..2) => 0,
            (_, 2..4) => 1,
            (_, 4..8) => 2,
            _ => {
                self.bits.skip(6);
                let code = next as usize >> 26;
                return match (code / 4 + 1, code % 4) {
                    (1, 3) => Ok((0, 0)),
                    (count, ones) if ones > count => Err(Error::Damaged),
                    token => Ok(token),
                };
            }
        };
        let zeros = (next | 1 << 16).leading_zeros();
        let code = TOKENS[set][8 * zeros as usize + (next << (zeros + 1) >> 29) as usize];
        if code == 0 {
            return Err(Error::Damaged);
        }
        self.bits.skip(u32::from(code >> 8));
        Ok((usize::from(code >> 2 & 31), usize::from(code & 3)))
    }

    /// The values of `count` coefficients, the highest first.
    #[inline(always)]
    fn values(&mut self, count: usize, ones: usize) -> Result<[i32; 16], Error> {
        let mut values = [0; 16];
        for value in &mut values[..ones] {
            *value = if self.bits.flag() { -1 } else { 1 };
        }
        let mut width = u32::from(count > 10 && ones < 3);
        // a first one that is not among those ones can't be one
        let mut more = if ones < 3 { 2 } else { 0 };
        for value in &mut values[ones..count] {
            let code = self.level(width)? + more;
            more = 0;
            let size = (code + 2) >> 1;
            *value = if code % 2 == 0 { size } else { -size };
            width = width.max(1);
            if size > 3 << (width - 1) && width < 6 {
                width += 1;
            }
        }
        Ok(values)
    }

    /// The code of a level with so many bits behind the zeros.
    #[inline(always)]
    fn level(&mut self, width: u32) -> Result<i32, Error> {
        let zeros = self.bits.peek().leading_zeros();
        if zeros > 25 {
            return Err(Error::Damaged);
        }
        self.bits.skip(zeros + 1);
        let bits = match (zeros, width) {
            (14, 0) => 4,
            (15.., _) => zeros - 3,
            _ => width,
        };
        let mut code = (zeros.min(15) << width) as i32;
        if bits > 0 {
            code += self.bits.bits(bits) as i32;
        }
        if zeros >= 15 && width == 0 {
            code += 15;
        }
        if zeros >= 16 {
            code += (1 << (zeros - 3)) - 4096;
        }
        Ok(code)
    }

    /// How many zeros there are before the next coefficient when so many are left.
    #[inline(always)]
    fn run(&mut self, left: usize) -> usize {
        if left <= 6 {
            return self.code(&RUNS, left - 1);
        }
        let next = self.bits.peek();
        if next >> 29 > 0 {
            self.bits.skip(3);
            return 7 - (next >> 29) as usize;
        }
        let zeros = next.leading_zeros();
        self.bits.skip(zeros + 1);
        zeros as usize + 4
    }
}

impl Coder for Cavlc<'_> {
    const IS_ARITHMETIC: bool = false;

    fn is_skipped(&mut self, _: Kind, _: Beside) -> bool {
        let left = self.skipped.take().unwrap_or_else(|| self.bits.long());
        self.skipped = left.checked_sub(1);
        left > 0
    }

    fn is_field(&mut self, _: Beside) -> bool {
        self.bits.flag()
    }

    fn is_end(&mut self) -> Result<bool, Error> {
        self.bits.check()?;
        Ok(self.skipped.unwrap_or(0) == 0 && !self.bits.is_more())
    }

    fn kind(&mut self, kind: Kind, _: Beside) -> Result<u32, Error> {
        self.bits.up_to(match kind {
            Kind::Intra => 25,
            Kind::One => 30,
            Kind::Two => 48,
        })
    }

    fn part(&mut self, kind: Kind) -> Result<u32, Error> {
        self.bits.up_to(if kind == Kind::One { 3 } else { 12 })
    }

    fn is_large(&mut self, _: Beside) -> bool {
        self.bits.flag()
    }

    fn mode(&mut self) -> Option<u8> {
        let is_expected = self.bits.flag();
        (!is_expected).then(|| self.bits.bits(3) as u8)
    }

    fn chroma_mode(&mut self, _: Beside) -> Result<u8, Error> {
        Ok(self.bits.up_to(3)? as u8)
    }

    fn reference(&mut self, count: usize, _: Beside) -> Result<i8, Error> {
        if count == 2 {
            return Ok(i8::from(!self.bits.flag()));
        }
        Ok(self.bits.up_to(count as u32 - 1)? as i8)
    }

    fn step(&mut self, _: bool, _: usize) -> Result<i32, Error> {
        Ok(self.bits.signed())
    }

    fn coded(&mut self, is_intra: bool, has_chroma: bool, _: Coded) -> Result<u8, Error> {
        let (intra, inter) = if has_chroma {
            CODED[self.bits.up_to(47)? as usize]
        } else {
            LUMA_CODED[self.bits.up_to(15)? as usize]
        };
        Ok(if is_intra { intra } else { inter })
    }

    fn quantizer_step(&mut self, _: bool) -> Result<i32, Error> {
        self.bits.within(100)
    }

    fn levels(&mut self, block: Block, out: &mut Levels) -> Result<(), Error> {
        out.clear();
        let (count, ones) = self.token(block)?;
        if count == 0 {
            return Ok(());
        }
        if count > block.most {
            return Err(Error::Damaged);
        }
        let values = self.values(count, ones)?;
        let mut left = if count == block.most {
            0
        } else {
            match (block.of, block.most) {
                (Of::ChromaFlat, 4) => self.code(&DC_ZEROS, count - 1),
                (Of::ChromaFlat, _) => self.code(&TALL_DC_ZEROS, count - 1),
                _ => self.code(&ZEROS, count - 1),
            }
        };
        let mut place = left + count - 1;
        if place >= block.most {
            return Err(Error::Damaged);
        }
        for (at, &value) in values[..count].iter().enumerate() {
            out.push(place, value);
            if at + 1 == count {
                break;
            }
            let run = if left > 0 { self.run(left) } else { 0 };
            left = left.checked_sub(run).ok_or(Error::Damaged)?;
            place = place.checked_sub(run + 1).ok_or(Error::Damaged)?;
        }
        Ok(())
    }

    fn samples(
        &mut self,
        counts: [(usize, u32); 2],
        put: &mut dyn FnMut(u32),
    ) -> Result<(), Error> {
        self.bits.align();
        for (count, bits) in counts {
            for _ in 0..count {
                put(self.bits.bits(bits));
            }
        }
        self.bits.check()
    }
}
