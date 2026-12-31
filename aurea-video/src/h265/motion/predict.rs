//! What vectors most likely are (8.5.3.2.6 and 8.5.3.2.7 of the specification).

use super::super::picture::Motion;
use super::super::reader::Reader;
use super::Part;
use crate::common::block::Vector;

/// `vector` for a reference that is `to` away instead of `from`.
pub(super) fn scaled(vector: Vector, from: i32, to: i32) -> Vector {
    let from = from.clamp(-128, 127);
    let to = to.clamp(-128, 127);
    let part = (16_384 + from.abs() / 2).checked_div(from).unwrap_or(0);
    let factor = ((to * part + 32) >> 6).clamp(-4096, 4095);
    let of = |value: i16| {
        let value = factor * i32::from(value);
        let size = (value.abs() + 127) >> 8;
        (value.signum() * size).clamp(i16::MIN.into(), i16::MAX.into()) as i16
    };
    Vector {
        x: of(vector.x),
        y: of(vector.y),
    }
}

impl Reader<'_> {
    /// How far the picture is from a reference.
    pub(super) fn step(&self, slot: u8) -> i32 {
        let moment = self.slice.moments[usize::from(slot)];
        self.slice.moment.wrapping_sub(moment.order)
    }

    /// The first or the other likely vector of a part for a list and one of its references.
    pub(super) fn likely(&self, part: Part, (list, slot): (usize, u8), other: usize) -> Vector {
        let (x, y) = (part.x as isize, part.y as isize);
        let (right, below) = (x + part.width as isize, y + part.height as isize);
        let lefts = [(x - 1, below), (x - 1, below - 1)].map(|at| self.near(part, at));
        let tops = [(right, y - 1), (right - 1, y - 1), (x - 1, y - 1)];
        let tops = tops.map(|at| self.near(part, at));
        let to = (list, slot);
        let has_left = lefts.iter().any(Option::is_some);
        let mut left = lefts.iter().flatten().find_map(|near| same(near, to));
        if left.is_none() {
            left = lefts.iter().flatten().find_map(|near| self.alike(near, to));
        }
        let mut top = tops.iter().flatten().find_map(|near| same(near, to));
        if !has_left {
            if top.is_some() {
                left = top;
            }
            top = tops.iter().flatten().find_map(|near| self.alike(near, to));
        }
        let mut found = [Vector::default(); 2];
        let mut count = 0;
        for vector in [left, top].into_iter().flatten() {
            if count == 0 || vector != found[0] {
                found[count] = vector;
                count += 1;
            }
        }
        if count <= other
            && count < 2
            && let Some(vector) = self.collocated(part, to)
        {
            found[count] = vector;
        }
        found[other]
    }

    /// A vector to a reference of the same kind, as far as it is to the wanted one.
    fn alike(&self, near: &Motion, (list, slot): (usize, u8)) -> Option<Vector> {
        let moments = &self.slice.moments;
        let is_long = |slot: u8| moments[usize::from(slot)].is_long;
        let mut lists = [list, 1 - list].into_iter();
        let list =
            lists.find(|&list| near.has(list) && is_long(near.slots[list]) == is_long(slot))?;
        let vector = near.vectors[list];
        let own = near.slots[list];
        if own == slot || is_long(slot) {
            return Some(vector);
        }
        Some(scaled(vector, self.step(own), self.step(slot)))
    }
}

/// A vector to the same reference.
fn same(near: &Motion, (list, slot): (usize, u8)) -> Option<Vector> {
    let mut lists = [list, 1 - list].into_iter();
    let list = lists.find(|&list| near.has(list) && near.slots[list] == slot);
    list.map(|list| near.vectors[list])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vectors_follow_how_far_references_are() {
        let vector = Vector { x: 40, y: -7 };
        assert_eq!(scaled(vector, 2, 2), vector);
        assert_eq!(scaled(vector, 1, 2), Vector { x: 80, y: -14 });
        assert_eq!(scaled(vector, 2, -2), Vector { x: -40, y: 7 });
        let far = Vector { x: i16::MAX, y: 0 };
        assert_eq!(scaled(far, 1, 4).x, i16::MAX);
    }
}
