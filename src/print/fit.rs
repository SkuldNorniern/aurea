//! Where a page image lands on the paper, and which pages a range asks for.

/// A rectangle in the job's device units, top-left origin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// The largest rectangle with the image's proportions that fits `area`, centred in it. An empty
/// image or area gives an empty rectangle.
pub(super) fn fit(width: u32, height: u32, area: Rect) -> Rect {
    let (iw, ih) = (f64::from(width), f64::from(height));
    if iw <= 0.0 || ih <= 0.0 || area.w <= 0.0 || area.h <= 0.0 {
        return Rect {
            x: area.x,
            y: area.y,
            w: 0.0,
            h: 0.0,
        };
    }
    let scale = (area.w / iw).min(area.h / ih);
    let (w, h) = (iw * scale, ih * scale);
    Rect {
        x: area.x + (area.w - w) / 2.0,
        y: area.y + (area.h - h) / 2.0,
        w,
        h,
    }
}

/// `range` as 1-based first and last pages inside `1..=total`, or `None` when nothing is left.
/// No range means every page; a backwards one is turned round.
pub(super) fn clamp_range(range: Option<(u32, u32)>, total: u32) -> Option<(u32, u32)> {
    let (first, last) = match range {
        None => (1, total),
        Some((a, b)) => (a.min(b).max(1), a.max(b).min(total)),
    };
    (first <= last).then_some((first, last))
}

/// Millimetres at `dpi` as whole pixels.
pub(super) fn pixels(mm: f64, dpi: u32) -> u32 {
    let px = (mm * f64::from(dpi) / 25.4).round();
    // Clamped into u32 first; NaN becomes 0.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let whole = px.clamp(0.0, f64::from(u32::MAX)) as u32;
    whole
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Rect = Rect {
        x: 10.0,
        y: 20.0,
        w: 200.0,
        h: 300.0,
    };

    #[test]
    fn a_wide_image_fills_the_width_and_centres_down() {
        let r = fit(400, 100, PAGE);
        assert_eq!((r.x, r.w, r.h), (10.0, 200.0, 50.0));
        assert_eq!(r.y, 20.0 + (300.0 - 50.0) / 2.0);
    }

    #[test]
    fn a_tall_image_fills_the_height_and_centres_across() {
        let r = fit(100, 600, PAGE);
        assert_eq!((r.y, r.h, r.w), (20.0, 300.0, 50.0));
        assert_eq!(r.x, 10.0 + (200.0 - 50.0) / 2.0);
    }

    #[test]
    fn an_image_of_the_pages_shape_covers_it() {
        assert_eq!(fit(200, 300, PAGE), PAGE);
        assert_eq!(fit(2000, 3000, PAGE), PAGE);
    }

    #[test]
    fn nothing_to_draw_gives_an_empty_rectangle() {
        assert_eq!(fit(0, 10, PAGE).w, 0.0);
        assert_eq!(fit(10, 10, Rect { w: 0.0, ..PAGE }).h, 0.0);
    }

    #[test]
    fn ranges_stay_inside_the_document() {
        assert_eq!(clamp_range(None, 5), Some((1, 5)));
        assert_eq!(clamp_range(Some((2, 3)), 5), Some((2, 3)));
        assert_eq!(clamp_range(Some((0, 99)), 5), Some((1, 5)));
        assert_eq!(clamp_range(Some((4, 2)), 5), Some((2, 4)));
        assert_eq!(clamp_range(Some((7, 9)), 5), None);
        assert_eq!(clamp_range(None, 0), None);
    }

    #[test]
    fn paper_converts_to_pixels() {
        assert_eq!(pixels(25.4, 300), 300);
        assert_eq!(pixels(210.0, 300), 2480);
        assert_eq!(pixels(-5.0, 300), 0);
    }
}
