//! Upright bars side by side, one colour: a waveform's min and max per column.

use alloc::vec::Vec;

use crate::clip::ClipBox;
use crate::geometry::rect::Rect;
use crate::math::{ceil, floor, round};
use crate::numeric::f32_to_u32_clamped;
use crate::paint::BlendMode;
use crate::paint::Paint;
use crate::paint::color::Color;
use crate::raster::band::Band;
use crate::raster::blend::ConstSrc;
use crate::raster::pixel;
use crate::raster::rect;

/// Fills one bar `wide` wide per entry of `spans`, left to right from `x`; a span is
/// `(top, bottom)`. Bars that share a pixel column are blended once, with what they cover of it
/// together, so bars side by side show no seams.
///
/// ```
/// use aurea_raster::clip::ClipBox;
/// use aurea_raster::paint::BlendMode;
/// use aurea_raster::paint::color::Color;
/// use aurea_raster::raster::band::Band;
/// use aurea_raster::raster::columns;
///
/// let mut buf = [0u32; 16];
/// let spans = [(0.0, 4.0), (1.0, 3.0)];
/// let red = Color::rgb(255, 0, 0);
/// columns::draw(
///     1.0,
///     1.0,
///     &spans,
///     red,
///     BlendMode::Normal,
///     &mut Band::whole(&mut buf),
///     4,
///     ClipBox::surface(4, 4),
/// );
/// assert_eq!(buf[1], 0xffff_0000);
/// assert_eq!(buf[4], 0);
/// ```
#[allow(clippy::too_many_arguments)]
pub fn draw(
    x: f32,
    wide: f32,
    spans: &[(f32, f32)],
    color: Color,
    mode: BlendMode,
    buf: &mut Band<'_>,
    bw: u32,
    clip: ClipBox,
) {
    if wide <= 0.0 || wide.is_nan() {
        return;
    }
    let src =
        (mode == BlendMode::Normal).then(|| ConstSrc::new(pixel::color_to_u32(color), buf.space()));
    let within = (clip.left(), clip.right());
    split(x, wide, spans, within, &mut |piece, cover| match src {
        Some(src) if piece.width <= 1.0 => {
            let alpha = f32_to_u32_clamped(round(f32::from(color.a) * cover));
            upright(&piece, src, alpha, buf, bw, clip);
        }
        _ => {
            let paint = Paint::new().color(pixel::fade_color(color, cover));
            rect::draw(&piece, &paint, mode, buf, bw, clip);
        }
    });
}

/// The rects of whole pixels that [`draw`] fills for these bars, none over another, each with how
/// much of its pixels the bars cover. For a renderer that draws them elsewhere.
///
/// ```
/// use aurea_raster::raster::columns;
///
/// // two half-pixel bars fill one pixel column
/// let pieces = columns::pieces(3.0, 0.5, &[(0.0, 4.0), (0.0, 4.0)]);
/// assert_eq!(pieces.len(), 1);
/// assert_eq!(pieces[0].1, 1.0);
/// ```
pub fn pieces(x: f32, wide: f32, spans: &[(f32, f32)]) -> Vec<(Rect, f32)> {
    let mut out = Vec::with_capacity(spans.len());
    split(x, wide, spans, (f32::MIN, f32::MAX), &mut |piece, cover| {
        out.push((piece, cover));
    });
    out
}

/// Rows past this are off any surface.
const FAR: f32 = 1e6;
/// Less cover than this changes no 8-bit channel.
const FAINT: f32 = 1.0 / 512.0;

/// Hands `put` each piece of [`pieces`] that may reach `within`, by x.
fn split(
    x: f32,
    wide: f32,
    spans: &[(f32, f32)],
    within: (f32, f32),
    put: &mut impl FnMut(Rect, f32),
) {
    if !(wide > 0.0 && wide.is_finite() && x.is_finite()) {
        return;
    }
    // a bar early, as the division rounds
    let first = (floor((within.0 - x) / wide) - 1.0).max(0.0);
    let mut stack = Stack::default();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    for (i, &span) in spans.iter().enumerate().skip(first as usize) {
        // the next bar starts on the very same number
        let (left, right) = (x + i as f32 * wide, x + (i + 1) as f32 * wide);
        if left >= within.1 {
            break;
        }
        let (start, end) = (floor(left), floor(right));
        if start == end {
            stack.add(start, right - left, span, put);
            continue;
        }
        let whole = ceil(left);
        if left > start {
            stack.add(start, whole - left, span, put);
        }
        if end > whole {
            stack.add(whole, 1.0, span, put);
            stack.wide = end - whole;
            stack.flush(put);
        }
        if right > end {
            stack.add(end, right - end, span, put);
        }
    }
    stack.flush(put);
}

/// The bars met so far in one pixel column, as steps in how much of a row they cover.
struct Stack {
    x: f32,
    wide: f32,
    /// A row, and what the cover changes by from there down.
    steps: Vec<(f32, f32)>,
}

impl Default for Stack {
    fn default() -> Self {
        Self {
            x: 0.0,
            wide: 1.0,
            steps: Vec::new(),
        }
    }
}

impl Stack {
    /// Adds a bar over `across` of the pixel column at `x`, which ends the one before.
    fn add(
        &mut self,
        x: f32,
        across: f32,
        (top, bottom): (f32, f32),
        put: &mut impl FnMut(Rect, f32),
    ) {
        if x != self.x {
            self.flush(put);
            self.x = x;
        }
        let (top, bottom) = (top.max(-FAR), bottom.min(FAR));
        if top >= bottom {
            return;
        }
        let (first, last) = (floor(top), floor(bottom));
        if first == last {
            let cover = across * (bottom - top);
            self.steps.extend([(first, cover), (first + 1.0, -cover)]);
            return;
        }
        let (above, below) = (top - first, bottom - last);
        self.steps.extend([
            (first, across * (1.0 - above)),
            (first + 1.0, across * above),
            (last, across * (below - 1.0)),
            (last + 1.0, -across * below),
        ]);
    }

    /// Hands out the column's pieces from the top down, and empties it.
    fn flush(&mut self, put: &mut impl FnMut(Rect, f32)) {
        self.steps.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let (mut row, mut cover) = (0.0, 0.0);
        for &(at, change) in self.steps.iter().filter(|(_, change)| *change != 0.0) {
            if at > row && cover > FAINT {
                put(Rect::new(self.x, row, self.wide, at - row), cover.min(1.0));
            }
            row = at;
            cover += change;
        }
        self.steps.clear();
        self.wide = 1.0;
    }
}

/// `piece`, one pixel wide, blended at `alpha`.
fn upright(piece: &Rect, src: ConstSrc, alpha: u32, buf: &mut Band<'_>, bw: u32, clip: ClipBox) {
    if piece.x < clip.left() || piece.x >= clip.right() {
        return;
    }
    let x = f32_to_u32_clamped(piece.x);
    let rows = f32_to_u32_clamped(piece.y.max(clip.top()))
        ..f32_to_u32_clamped(piece.bottom().min(clip.bottom()));
    let mut last = None;
    for y in rows {
        if let Some(px) = buf.get_mut((y * bw + x) as usize) {
            let out = match last {
                Some((dst, out)) if dst == *px => out,
                _ => src.over_at_alpha(*px, alpha),
            };
            last = Some((*px, out));
            *px = out;
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::{draw, pieces};
    use crate::clip::ClipBox;
    use crate::geometry::rect::Rect;
    use crate::paint::color::Color;
    use crate::paint::{BlendMode, Paint};
    use crate::raster::band::Band;
    use crate::raster::blend::BlendSpace;
    use crate::raster::rect;

    const W: u32 = 40;
    const H: u32 = 30;

    #[test]
    fn bars_of_one_height_side_by_side_look_like_one_rect() {
        let color = Color::rgba(250, 120, 10, 140);
        let clip = ClipBox::surface(W, H);
        for space in [BlendSpace::Srgb, BlendSpace::Linear] {
            for (x, wide, n) in [
                (0.0, 0.43, 50),
                (2.3, 0.9, 30),
                (0.4, 2.6, 9),
                (3.0, 0.01, 999),
            ] {
                let mut bars = [0xff10_1820_u32; (W * H) as usize];
                let mut one = bars;
                let spans: Vec<_> = (0..n).map(|_| (3.25, 21.5)).collect();
                let mut band = Band::whole(&mut bars).in_space(space);
                draw(
                    x,
                    wide,
                    &spans,
                    color,
                    BlendMode::Normal,
                    &mut band,
                    W,
                    clip,
                );
                let whole = Rect::new(x, 3.25, wide * n as f32, 18.25);
                let mut band = Band::whole(&mut one).in_space(space);
                let paint = Paint::new().color(color);
                rect::draw(&whole, &paint, BlendMode::Normal, &mut band, W, clip);
                for (a, b) in bars.iter().zip(&one) {
                    let off = |shift: u32| ((a >> shift) & 0xFF).abs_diff((b >> shift) & 0xFF);
                    assert!(
                        [0, 8, 16].iter().all(|s| off(*s) <= 2),
                        "{x} {wide}: {a:x} {b:x}"
                    );
                }
            }
        }
    }

    #[test]
    fn pieces_hold_the_area_of_the_bars_and_never_overlap() {
        let spans: Vec<_> = (0..90)
            .map(|i| {
                let a = (i * 37 % 23) as f32 * 0.43;
                (a + 0.2, a + 4.0 + (i % 7) as f32 * 2.1)
            })
            .collect();
        for (x, wide) in [
            (-3.7, 0.43),
            (2.3, 0.9),
            (1.5, 1.0),
            (0.4, 2.6),
            (3.0, 0.25),
        ] {
            let pieces = pieces(x, wide, &spans);
            let area: f32 = pieces.iter().map(|(r, c)| r.width * r.height * c).sum();
            let want: f32 = spans.iter().map(|(t, b)| (b - t) * wide).sum();
            assert!(
                (area - want).abs() < want * 0.001,
                "{x} {wide}: {area} for {want}"
            );
            for (i, (a, _)) in pieces.iter().enumerate() {
                assert!(pieces[..i].iter().all(|(b, _)| {
                    a.x >= b.right() || b.x >= a.right() || a.y >= b.bottom() || b.y >= a.bottom()
                }));
            }
        }
    }
}
