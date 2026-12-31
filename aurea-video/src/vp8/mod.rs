//! VP8: intra and motion-predicted macroblocks with DCT residuals and a loop filter (RFC 6386).
//! Its key frames are also WebP's lossy images.

mod filter;
mod header;
mod inter;
mod intra;
mod modes;
// rows as RFC 6386 lays them out
#[rustfmt::skip]
mod tables;
mod tokens;
mod transform;

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::{Debug, Formatter, Result as FmtResult};
use core::mem::replace;

use self::header::{Carried, Header, Refresh, Tag};
use self::inter::Filters;
use self::modes::{Modes, Motion};
use self::tokens::{Coeffs, Context, Factors, Y2_BLOCK};
use crate::frame::Planes;
use crate::{Error, Frame, YuvColors};

/// Whether `packet` is a key frame, which decodes without the frames before it.
#[must_use]
pub fn is_key(packet: &[u8]) -> bool {
    packet.first().is_some_and(|first| first & 1 == 0)
}

/// The pictures later frames are predicted from.
struct References {
    last: Arc<Planes>,
    golden: Arc<Planes>,
    altref: Arc<Planes>,
}

/// Decodes a VP8 stream one frame at a time, in the order they are stored.
pub struct Decoder {
    max_pixels: u64,
    size: (u32, u32),
    carried: Box<Carried>,
    references: Option<References>,
    modes: Modes,
    above: Vec<Context>,
    coeffs: Box<Coeffs>,
    /// Pictures to reuse once no frame or reference holds them.
    spare: Vec<Arc<Planes>>,
}

impl Debug for Decoder {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Decoder")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl Decoder {
    /// A decoder that refuses frames of more than `max_pixels`.
    #[must_use]
    pub fn new(max_pixels: u64) -> Self {
        Self {
            max_pixels,
            size: (0, 0),
            carried: Box::new(Carried::NEW),
            references: None,
            modes: Modes::new(0, 0),
            above: Vec::new(),
            coeffs: Box::new(Coeffs::EMPTY),
            spare: Vec::new(),
        }
    }

    /// Decodes one packet. `None` for a frame that is not to be shown, only predicted from.
    ///
    /// A stream starts at a key frame. After an error the frames up to the next key frame are
    /// [`Error::Damaged`] too.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Option<Frame>, Error> {
        let references = self.references.take();
        let (tag, data) = Tag::read(packet)?;
        if tag.key {
            self.resize(tag)?;
        } else if references.is_none() {
            return Err(Error::Damaged);
        }
        let mut header = Header::read(tag, data, &mut self.carried)?;
        let mut planes = self.blank()?;
        self.reconstruct(&mut planes, &mut header, references.as_ref(), tag);
        filter::apply(&mut planes, &self.modes, &self.carried, tag.key);
        self.carried.end_frame();
        let planes = Arc::new(planes);
        self.references = Some(match references {
            Some(references) => self.refreshed(references, header.references, &planes),
            None => References {
                last: Arc::clone(&planes),
                golden: Arc::clone(&planes),
                altref: Arc::clone(&planes),
            },
        });
        self.spare.push(Arc::clone(&planes));
        let (width, height) = self.size;
        Ok(tag.shown.then_some(Frame {
            planes,
            width,
            height,
            colors: YuvColors::default(),
        }))
    }

    fn resize(&mut self, tag: Tag) -> Result<(), Error> {
        let size = tag.size.ok_or(Error::Damaged)?;
        if u64::from(size.0) * u64::from(size.1) > self.max_pixels {
            return Err(Error::TooLarge);
        }
        let mbs = |side: u32| side.div_ceil(16) as usize;
        let (cols, rows) = (mbs(size.0), mbs(size.1));
        if (cols, rows) != (self.modes.cols, self.modes.rows) {
            self.modes = Modes::new(cols, rows);
            self.above = vec![Context::default(); cols];
            self.spare.clear();
        }
        self.size = size;
        Ok(())
    }

    /// A picture to draw on, whatever it holds: every macroblock is written.
    fn blank(&mut self) -> Result<Planes, Error> {
        let mut free = None;
        // the ones still in use stay for later
        for planes in replace(&mut self.spare, Vec::with_capacity(8)) {
            match Arc::try_unwrap(planes) {
                Ok(planes) => free = Some(planes),
                Err(planes) => self.spare.push(planes),
            }
        }
        match free {
            Some(planes) => Ok(planes),
            None => Planes::new(self.modes.cols, self.modes.rows),
        }
    }

    fn reconstruct(
        &mut self,
        planes: &mut Planes,
        header: &mut Header<'_>,
        references: Option<&References>,
        tag: Tag,
    ) {
        let factors = tokens::factors(&header.quant, &self.carried.segmentation);
        let filters = Filters::new(tag.version);
        self.above.fill(Context::default());
        for row in 0..self.modes.rows {
            let mut left = Context::default();
            for col in 0..self.modes.cols {
                self.modes.read(header, &self.carried, col, row);
                self.read_tokens(header, &factors, (col, row), &mut left);
                let info = self.modes.at(col, row);
                let reference = references.map(|references| match info.reference {
                    2 => &references.golden,
                    3 => &references.altref,
                    _ => &references.last,
                });
                match reference {
                    Some(from) if info.motion != Motion::Intra => {
                        inter::macroblock(planes, from, (col, row), info, filters);
                    }
                    _ => intra::macroblock(planes, (col, row), info, &self.coeffs),
                }
                let subblocks = info.motion == Motion::Intra && !info.has_y2();
                add_residual(planes, (col, row), &self.coeffs, subblocks);
                self.coeffs.clear();
            }
        }
    }

    fn read_tokens(
        &mut self,
        header: &mut Header<'_>,
        factors: &[Factors; 4],
        (col, row): (usize, usize),
        left: &mut Context,
    ) {
        let info = self.modes.at(col, row);
        let above = &mut self.above[col];
        let has_y2 = info.has_y2();
        if info.skip {
            // the Y2 context stays when the macroblock has no Y2
            let kept = if has_y2 { 9 } else { 8 };
            left[..kept].fill(0);
            above[..kept].fill(0);
            return;
        }
        let partitions = header.tokens.len();
        info.has_coeffs = tokens::read(
            &mut header.tokens[row % partitions],
            &self.carried.probs.coeff,
            &factors[usize::from(info.segment)],
            has_y2,
            (left, above),
            &mut self.coeffs,
        );
        if has_y2 && self.coeffs.ends[Y2_BLOCK] > 0 {
            let dc = transform::walsh(&self.coeffs.blocks[Y2_BLOCK]);
            for (block, dc) in dc.into_iter().enumerate() {
                self.coeffs.blocks[block][0] = dc;
                let end = &mut self.coeffs.ends[block];
                *end = (*end).max(u8::from(dc != 0));
            }
        }
    }

    /// The references after frame `new`, changed by `by` (section 9.7).
    fn refreshed(
        &mut self,
        old: References,
        by: header::References,
        new: &Arc<Planes>,
    ) -> References {
        let pick = |by: Refresh, own: &Arc<Planes>, other: &Arc<Planes>| {
            Arc::clone(match by {
                Refresh::Keep => own,
                Refresh::New => new,
                Refresh::Last => &old.last,
                Refresh::Other => other,
            })
        };
        References {
            golden: pick(by.golden, &old.golden, &old.altref),
            altref: pick(by.altref, &old.altref, &old.golden),
            last: if by.last { Arc::clone(new) } else { old.last },
        }
    }
}

/// Adds the residuals to the predicted macroblock. `luma_done` when its subblocks have theirs.
fn add_residual(planes: &mut Planes, (col, row): (usize, usize), coeffs: &Coeffs, luma_done: bool) {
    // two blocks beside each other at once
    let blocks = coeffs.blocks.as_chunks::<2>().0;
    let blocks = blocks.iter().zip(coeffs.ends.as_chunks().0);
    if !luma_done {
        let stride = planes.y_stride;
        let start = (row * stride + col) * 16;
        for (pair, (blocks, ends)) in blocks.clone().take(8).enumerate() {
            let at = start + pair / 2 * 4 * stride + pair % 2 * 8;
            transform::add(&mut planes.y, stride, at, blocks, *ends);
        }
    }
    let stride = planes.uv_stride;
    let start = (row * stride + col) * 8;
    for (pair, (blocks, ends)) in blocks.skip(8).enumerate() {
        let plane = if pair < 2 {
            &mut planes.u
        } else {
            &mut planes.v
        };
        let at = start + pair % 2 * 4 * stride;
        transform::add(plane, stride, at, blocks, *ends);
    }
}
