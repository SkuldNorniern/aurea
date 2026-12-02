//! Tracks what needs repainting: one rectangle, or the whole surface.

use aurea_foundation::Rect;

/// The area to repaint, as one rectangle. Adds grow it; [`DamageRegion::add_all`] marks
/// everything instead.
///
/// ```
/// use aurea_foundation::Rect;
/// use aurea_runtime::DamageRegion;
///
/// let mut damage = DamageRegion::new(1);
/// damage.add(Rect::new(0.0, 0.0, 10.0, 10.0));
/// damage.add(Rect::new(20.0, 20.0, 5.0, 5.0));
/// assert_eq!(damage.take(), Some(Rect::new(0.0, 0.0, 25.0, 25.0)));
/// assert!(damage.is_empty());
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct DamageRegion {
    state: Damage,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Damage {
    /// Nothing has changed.
    #[default]
    Empty,
    /// Everything has changed, and no area was named.
    Full,
    /// This rectangle has changed.
    Region(Rect),
}

impl DamageRegion {
    /// An empty region. `_capacity` is ignored: the region always holds one rectangle.
    pub fn new(_capacity: usize) -> Self {
        Self {
            state: Damage::Empty,
        }
    }

    /// Grows the damaged area to include `rect`. Empty rects are ignored. A rect with a
    /// non-finite number marks everything damaged. Adding to a full region keeps it full.
    pub fn add(&mut self, rect: Rect) {
        // no area to name when the numbers are not finite: repaint everything, not stale pixels
        if ![rect.x, rect.y, rect.width, rect.height]
            .iter()
            .all(|v| v.is_finite())
        {
            return self.add_all();
        }
        if rect.is_empty() {
            return;
        }
        self.state = match self.state {
            Damage::Full => Damage::Full,
            Damage::Empty => Damage::Region(rect),
            Damage::Region(current) => Damage::Region(current.union(rect)),
        };
    }

    /// Marks everything damaged, with no area named. [`DamageRegion::take`] and
    /// [`DamageRegion::union`] give `None` after this.
    pub fn add_all(&mut self) {
        self.state = Damage::Full;
    }

    /// Sets the damage to the whole surface, from (0, 0) to (`width`, `height`). Replaces what was
    /// damaged before.
    pub fn set_full(&mut self, width: f32, height: f32) {
        self.state = Damage::Region(Rect::new(0.0, 0.0, width, height));
    }

    /// Returns the damaged rectangle and clears the region. `None` when nothing or everything is
    /// damaged, so check [`DamageRegion::is_full`] to tell them apart.
    pub fn take(&mut self) -> Option<Rect> {
        let taken = self.state;
        self.state = Damage::Empty;
        Self::as_rect(taken)
    }

    /// Clears the region without reading it.
    pub fn clear(&mut self) {
        self.state = Damage::Empty;
    }

    /// Whether nothing is damaged.
    pub fn is_empty(&self) -> bool {
        self.state == Damage::Empty
    }

    /// Whether everything is damaged, with no area named.
    pub fn is_full(&self) -> bool {
        self.state == Damage::Full
    }

    /// The damaged rectangle, like [`DamageRegion::take`] but leaving the region as it is. `None`
    /// when nothing or everything is damaged.
    pub fn union(&self) -> Option<Rect> {
        Self::as_rect(self.state)
    }

    fn as_rect(state: Damage) -> Option<Rect> {
        match state {
            Damage::Region(rect) => Some(rect),
            Damage::Empty | Damage::Full => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adding_to_a_full_region_keeps_it_full() {
        let mut region = DamageRegion::new(16);
        region.add_all();
        region.add(Rect::new(10.0, 10.0, 5.0, 5.0));

        assert!(region.is_full(), "a full region narrowed to the added rect");
    }

    #[test]
    fn full_is_not_empty() {
        let mut region = DamageRegion::new(16);
        region.add_all();

        assert!(!region.is_empty());
    }

    #[test]
    fn a_fresh_region_is_empty() {
        let region = DamageRegion::new(16);
        assert!(region.is_empty());
        assert_eq!(region.union(), None);
    }

    #[test]
    fn adding_grows_the_area() {
        let mut region = DamageRegion::new(16);
        region.add(Rect::new(0.0, 0.0, 10.0, 10.0));
        region.add(Rect::new(20.0, 20.0, 5.0, 5.0));

        assert_eq!(region.union(), Some(Rect::new(0.0, 0.0, 25.0, 25.0)));
    }

    #[test]
    fn an_empty_rect_is_ignored() {
        let mut region = DamageRegion::new(16);
        region.add(Rect::new(50.0, 50.0, 10.0, 10.0));
        region.add(Rect::new(0.0, 0.0, 0.0, 0.0));

        assert_eq!(region.union(), Some(Rect::new(50.0, 50.0, 10.0, 10.0)));
    }

    #[test]
    fn a_non_finite_rect_damages_everything() {
        let mut region = DamageRegion::new(16);
        region.add(Rect::new(1.0, 1.0, 2.0, 2.0));
        region.add(Rect::new(f32::NAN, 0.0, 10.0, 10.0));

        assert!(region.is_full());
        assert_eq!(region.union(), None);
    }

    #[test]
    fn take_clears_the_region() {
        let mut region = DamageRegion::new(16);
        region.add(Rect::new(1.0, 2.0, 3.0, 4.0));

        assert_eq!(region.take(), Some(Rect::new(1.0, 2.0, 3.0, 4.0)));
        assert!(region.is_empty());
        assert_eq!(region.take(), None);
    }

    #[test]
    fn add_all_means_no_hint() {
        let mut region = DamageRegion::new(16);
        region.add(Rect::new(1.0, 2.0, 3.0, 4.0));
        region.add_all();

        assert_eq!(region.take(), None);
    }

    #[test]
    fn set_full_names_the_whole_surface() {
        let mut region = DamageRegion::new(16);
        region.set_full(800.0, 600.0);

        assert_eq!(region.union(), Some(Rect::new(0.0, 0.0, 800.0, 600.0)));
    }

    #[test]
    fn clear_forgets_without_reading() {
        let mut region = DamageRegion::new(16);
        region.add(Rect::new(1.0, 1.0, 1.0, 1.0));
        region.clear();

        assert!(region.is_empty());
    }

    #[test]
    fn many_adds_do_not_grow_anything() {
        let mut region = DamageRegion::new(4);
        for i in 0..1000u16 {
            let f = f32::from(i);
            region.add(Rect::new(f, f, 1.0, 1.0));
        }

        assert_eq!(size_of::<DamageRegion>(), size_of::<Option<Rect>>());
        assert!(region.union().is_some());
    }
}
