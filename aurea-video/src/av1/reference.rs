//! Frames kept for others, and what is taken over from them (7.20 of the specification).

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::cdf::Statistics;
use super::frame::{Frame, Settings};
use super::header::FrameHeader;
use super::inter::field::{Path, paths};
use super::sequence::Sequence;
use super::{Still, grain};
use crate::Error;
use crate::common::grid::Grid;
use crate::common::picture::Plane;

/// A decoded frame, without its grain.
#[derive(Debug)]
pub(super) struct Reference {
    pub(super) sequence: Sequence,
    pub(super) header: FrameHeader,
    pub(super) planes: Arc<Vec<Plane>>,
    /// What later frames may start from.
    pub(super) statistics: Arc<Statistics>,
    /// The segment of each 4 by 4 samples, `None` when all are 0.
    pub(super) segments: Option<Arc<Grid<u8>>>,
    pub(super) paths: Grid<Path>,
}

impl Reference {
    /// Of a frame that is done. `statistics` are those at the end of the tile that is kept.
    pub(super) fn new(
        settings: Settings,
        frame: Frame,
        statistics: Option<Statistics>,
    ) -> Result<Self, Error> {
        let segments = &settings.header.segments;
        let map = if !segments.enabled {
            None
        } else if segments.told {
            let segments = frame.cells.values.iter().map(|cell| cell.segment);
            Some(Arc::new(Grid {
                values: segments.collect(),
                columns: frame.cells.columns,
            }))
        } else {
            settings.segments.clone()
        };
        let statistics = statistics.map_or_else(
            || Arc::clone(&settings.statistics),
            |mut statistics| {
                statistics.recount();
                Arc::new(statistics)
            },
        );
        Ok(Self {
            paths: paths(&frame.cells, &settings.header, settings.sequence.clock)?,
            sequence: settings.sequence,
            header: settings.header,
            planes: Arc::new(frame.planes),
            statistics,
            segments: map,
        })
    }

    /// Samples of a plane, across and down.
    pub(super) fn size(&self, plane: usize) -> (usize, usize) {
        let size = self.header.size;
        let layout = self.sequence.layout;
        layout.plane_size(plane, (size.width, size.height))
    }

    /// The picture it shows.
    pub(super) fn show(&self) -> Result<Still, Error> {
        still(&self.sequence, &self.header, Arc::clone(&self.planes))
    }
}

/// The picture of a frame, with its grain.
pub(super) fn still(
    sequence: &Sequence,
    header: &FrameHeader,
    mut planes: Arc<Vec<Plane>>,
) -> Result<Still, Error> {
    if header.grain.is_some() {
        // copied when others are predicted from it
        let planes: &mut Vec<Plane> = Arc::make_mut(&mut planes);
        grain::add(sequence, header, planes)?;
    }
    Ok(Still {
        width: header.size.width,
        height: header.size.height,
        depth: sequence.depth,
        layout: sequence.layout,
        color: sequence.color,
        planes,
    })
}
