//! Reads the units of a stream and keeps the frames that others are predicted from.

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::bits::Bits;
use super::cdf::Statistics;
use super::frame::{Frame, Settings};
use super::header::{self, Header, Kind as FrameKind, SLOTS};
use super::obu::{Kind, Layer, Units};
use super::reference::{Reference, still};
use super::sequence::Sequence;
use super::tile::Tile;
use super::{Still, crew, deblock, directional, restore, superres};
use crate::Error;

pub(super) struct Decoder {
    max_pixels: u64,
    threads: usize,
    sequence: Option<Sequence>,
    kept: [Option<Arc<Reference>>; SLOTS],
    open: Option<Open>,
    shown: Option<Still>,
}

/// A frame whose tiles are still coming.
struct Open {
    settings: Settings,
    frame: Frame,
    /// Those at the end of the tile that later frames start from.
    statistics: Option<Statistics>,
    next: usize,
}

impl Decoder {
    pub(super) fn new(max_pixels: u64, threads: usize) -> Self {
        Self {
            max_pixels,
            threads,
            sequence: None,
            kept: [const { None }; SLOTS],
            open: None,
            shown: None,
        }
    }

    /// The last picture that was shown.
    pub(super) fn shown(self) -> Result<Still, Error> {
        self.shown.ok_or(Error::Damaged)
    }

    /// Reads all units in `data`, after which nothing comes.
    pub(super) fn read(&mut self, data: &[u8]) -> Result<(), Error> {
        let mut units = Units(data);
        while let Some(unit) = units.next()? {
            let sequence = self.sequence.as_ref();
            let layers = sequence.map_or(0, Sequence::layers);
            if unit.layer.is_some_and(|layer| !layer.is_in(layers)) {
                continue;
            }
            let last = units.0.is_empty();
            match unit.kind {
                Kind::Sequence => self.sequence = Some(Sequence::read(unit.content)?),
                Kind::FrameHeader | Kind::Frame => {
                    let len = self.start(unit.content, unit.layer.unwrap_or_default())?;
                    if unit.kind == Kind::Frame {
                        self.read_tiles(&unit.content[len..], last)?;
                    }
                }
                Kind::TileGroup => self.read_tiles(unit.content, last)?,
                Kind::Other => {}
            }
        }
        Ok(())
    }

    /// Reads a frame's header, how many bytes it takes.
    fn start(&mut self, data: &[u8], layer: Layer) -> Result<usize, Error> {
        if self.open.is_some() {
            // the same header again
            return Ok(0);
        }
        let sequence = self.sequence.as_ref().ok_or(Error::Damaged)?;
        let mut bits = Bits::new(data);
        let known = self.kept.each_ref();
        let known = known.map(|kept| kept.as_ref().map(|kept| &kept.header));
        let header = match header::read(&mut bits, sequence, layer, &known)? {
            Header::Shown(slot) => {
                self.show(slot)?;
                return Ok(data.len());
            }
            Header::Frame(header) => header,
        };
        let size = header.size;
        if u64::from(size.width) * u64::from(size.height) > self.max_pixels {
            return Err(Error::TooLarge);
        }
        let settings = Settings::new(sequence.clone(), *header, &self.kept, self.threads)?;
        let frame = Frame::new(&settings)?;
        self.open = Some(Open {
            settings,
            frame,
            statistics: None,
            next: 0,
        });
        Ok(bits.bytes())
    }

    /// Shows a frame that was kept.
    fn show(&mut self, slot: usize) -> Result<(), Error> {
        let reference = self.kept[slot].clone().ok_or(Error::Damaged)?;
        self.shown = Some(reference.show()?);
        if reference.header.kind == FrameKind::Key {
            // the stream starts anew with it
            self.kept.fill(Some(reference));
        }
        Ok(())
    }

    /// Reads tiles of the frame. Nothing is kept when they are the `last` in the stream.
    fn read_tiles(&mut self, data: &[u8], last: bool) -> Result<(), Error> {
        let open = self.open.as_mut().ok_or(Error::Damaged)?;
        open.read_tiles(data)?;
        if open.next < open.settings.header.tiles.count() {
            return Ok(());
        }
        let Some(open) = self.open.take() else {
            return Ok(());
        };
        let (settings, frame, statistics) = open.finish()?;
        let shown = settings.header.shown;
        let refresh = settings.header.refresh;
        if last || refresh == 0 {
            if shown {
                let planes = Arc::new(frame.planes);
                self.shown = Some(still(&settings.sequence, &settings.header, planes)?);
            }
            return Ok(());
        }
        let reference = Arc::new(Reference::new(settings, frame, statistics)?);
        if shown {
            self.shown = Some(reference.show()?);
        }
        for (at, slot) in self.kept.iter_mut().enumerate() {
            if refresh >> at & 1 == 1 {
                *slot = Some(Arc::clone(&reference));
            }
        }
        Ok(())
    }
}

impl Open {
    fn read_tiles(&mut self, data: &[u8]) -> Result<(), Error> {
        let tiles = &self.settings.header.tiles;
        let mut bits = Bits::new(data);
        let (mut first, mut last) = (0, tiles.count() - 1);
        if last > 0 && bits.flag()? {
            first = bits.bits(tiles.bits())? as usize;
            last = bits.bits(tiles.bits())? as usize;
        }
        if first != self.next || last < first || last >= tiles.count() {
            return Err(Error::Damaged);
        }
        let mut data = data.get(bits.bytes()..).ok_or(Error::Damaged)?;
        let columns = tiles.columns.count();
        let shares = self.frame.split(&self.settings);
        let mut jobs = Vec::with_capacity(last - first + 1);
        for (at, share) in shares.into_iter().enumerate().take(last + 1).skip(first) {
            let mut tile = data;
            if at < last {
                let (size, rest) = data
                    .split_at_checked(tiles.size_bytes)
                    .ok_or(Error::Damaged)?;
                let size = size.iter().rev();
                let size = size.fold(0, |size, &byte| size << 8 | usize::from(byte)) + 1;
                (tile, data) = rest.split_at_checked(size).ok_or(Error::Damaged)?;
            }
            jobs.push(((at % columns, at / columns), share, tile));
        }
        let settings = &self.settings;
        let done = crew::each(jobs, settings.threads, |(place, share, tile)| {
            Tile::new(settings, share, place, tile)?.decode()
        })?;
        for (units, statistics) in done {
            for (plane, (column, row), unit) in units {
                *self.frame.units[plane].at_mut(column, row) = unit;
            }
            self.statistics = statistics.or(self.statistics.take());
        }
        self.next = last + 1;
        Ok(())
    }

    /// Filters the frame.
    fn finish(self) -> Result<(Settings, Frame, Option<Statistics>), Error> {
        let Self {
            settings,
            mut frame,
            statistics,
            ..
        } = self;
        deblock::deblock(&settings, &mut frame)?;
        if settings.header.restoration.is_some() {
            let mut before = frame.planes.clone();
            directional::filter(&settings, &mut frame)?;
            superres::widen(&settings, &mut before)?;
            superres::widen(&settings, &mut frame.planes)?;
            restore::restore(&settings, &before, &mut frame)?;
        } else {
            directional::filter(&settings, &mut frame)?;
            superres::widen(&settings, &mut frame.planes)?;
        }
        Ok((settings, frame, statistics))
    }
}
