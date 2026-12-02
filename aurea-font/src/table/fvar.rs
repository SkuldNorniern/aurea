//! `fvar`: a variable font's axes.

use crate::data::Data;
use crate::font::Tag;

/// One variation axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Axis {
    /// The axis tag, such as `*b"wght"`.
    pub tag: Tag,
    /// The lowest value.
    pub min: f32,
    /// The value with no variation applied.
    pub default: f32,
    /// The highest value.
    pub max: f32,
}

/// The font variations table, from [`Font::fvar`](crate::Font::fvar).
///
/// ```
/// use aurea_font::Font;
///
/// fn weight_range(font: &Font) -> Option<(f32, f32)> {
///     let axis = font.fvar()?.axis(*b"wght")?;
///     Some((axis.min, axis.max))
/// }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Fvar<'a> {
    axes: Data<'a>,
    count: usize,
    size: usize,
}

impl<'a> Fvar<'a> {
    pub(crate) fn new(data: Data<'a>) -> Option<Self> {
        let axes = data.from(data.u16_usize(4)?)?;
        let count = data.u16_usize(8)?;
        let size = data.u16_usize(10)?;
        (size >= 20).then_some(Self { axes, count, size })
    }

    /// The axes, in table order. Values are the table's own, not normalized.
    pub fn axes(&self) -> impl Iterator<Item = Axis> + 'a {
        let Self { axes, count, size } = *self;
        (0..count).map_while(move |i| {
            let a = axes.slice(i * size, 20)?;
            Some(Axis {
                tag: a.tag(0)?,
                min: a.fixed(4)?,
                default: a.fixed(8)?,
                max: a.fixed(12)?,
            })
        })
    }

    /// The axis with `tag`, the first one when the table has it twice.
    pub fn axis(&self, tag: Tag) -> Option<Axis> {
        self.axes().find(|a| a.tag == tag)
    }
}
