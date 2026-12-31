//! Reads the units of a stream and keeps the frames that others are predicted from.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt::{Debug, Formatter, Result as FmtResult};
use core::mem::take;

use super::cdf::Statistics;
use super::cells::Cells;
use super::frame::{Frame, Restored, Settings, Share};
use super::header::{self, Header, Kind as FrameKind, SLOTS};
use super::obu::{Kind, Layer, Units};
use super::paint;
use super::planes::{Planes, Stored, with_planes};
use super::queue::Strip;
use super::reference::{Reference, still};
use super::sequence::Sequence;
use super::tile::Tile;
use super::{Selection, Still, deblock, directional, restore, superres};
use crate::Error;
use crate::common::bits::Bits;
use crate::common::crew::{self, Giver, Taker, pipe};
use crate::common::picture::Plane;

/// Decodes an AV1 stream a packet at a time, in the order they are stored.
///
/// ```
/// use aurea_video::av1::Decoder;
///
/// # fn main() -> Result<(), aurea_video::Error> {
/// let mut decoder = Decoder::new(1920 * 1080);
/// # let packets: [&[u8]; 0] = [];
/// for packet in packets {
///     if let Some(picture) = decoder.decode(packet)? {
///         println!("{:?}", picture.size());
///     }
/// }
/// # Ok(())
/// # }
/// ```
pub struct Decoder {
    max_pixels: u64,
    threads: usize,
    selection: Selection,
    sequence: Option<Sequence>,
    kept: [Option<Arc<Reference>>; SLOTS],
    open: Option<Box<Open>>,
    shown: Option<Still>,
    /// Those of the last frame, whose memory the next one takes.
    cells: Option<Cells>,
}

/// A frame whose tiles are still coming.
struct Open {
    settings: Settings,
    frame: Frame,
    /// Those at the end of the tile that later frames start from.
    statistics: Option<Statistics>,
    next: usize,
    /// What was read of it before its last tiles came, in the order of [`Pipes`].
    early: Vec<Option<Strip>>,
}

impl Debug for Decoder {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Decoder").finish_non_exhaustive()
    }
}

impl Decoder {
    /// A decoder that refuses frames of more than `max_pixels`.
    #[must_use]
    pub fn new(max_pixels: u64) -> Self {
        Self {
            max_pixels,
            threads: usize::MAX,
            selection: Selection::default(),
            sequence: None,
            kept: [const { None }; SLOTS],
            open: None,
            cells: None,
            shown: None,
        }
    }

    /// Decodes one packet, or the header a file has before the first. `None` when it shows no
    /// picture, and the last one when it shows several, as layers do.
    ///
    /// A stream starts at a key frame. After an error the packets up to the next key frame are
    /// [`Error::Damaged`] too.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Option<Still>, Error> {
        let read = self.read(packet, false);
        if read.is_err() {
            self.open = None;
            self.shown = None;
            self.kept.fill(None);
        }
        read.map(|()| self.shown.take())
    }

    /// The last picture in `data`, decoded on no more than `threads`.
    pub(super) fn still(
        data: &[u8],
        selection: Selection,
        max_pixels: u64,
        threads: usize,
    ) -> Result<Still, Error> {
        let mut decoder = Self {
            threads,
            selection,
            ..Self::new(max_pixels)
        };
        decoder.read(data, true)?;
        decoder.shown.ok_or(Error::Damaged)
    }

    /// Reads all units in `data`. Nothing comes after them if it is `whole`.
    fn read(&mut self, data: &[u8], whole: bool) -> Result<(), Error> {
        let mut units = Units(data);
        while let Some(unit) = units.next()? {
            if unit.layer.is_some_and(|layer| !self.shows(layer)) {
                continue;
            }
            let last = whole && units.0.is_empty();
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

    /// Whether a layer is part of what is decoded.
    fn shows(&self, layer: Layer) -> bool {
        let Selection { point, layer: last } = self.selection;
        let sequence = self.sequence.as_ref();
        let layers = sequence.map_or(0, |sequence| sequence.layers(point));
        layer.is_in(layers) && last.is_none_or(|last| layer.spatial <= last)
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
        let frame = Frame::new(&settings, self.cells.take())?;
        self.open = Some(Box::new(Open {
            settings,
            frame,
            statistics: None,
            next: 0,
            early: Vec::new(),
        }));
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
            self.cells = Some(frame.cells);
            if shown {
                let planes = Arc::new(frame.planes);
                self.shown = Some(still(&settings.sequence, &settings.header, planes)?);
            }
            return Ok(());
        }
        let reference = Arc::new(Reference::new(
            settings,
            (&frame.cells, frame.planes),
            statistics,
        )?);
        self.cells = Some(frame.cells);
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

/// What a thread does.
enum Job<'a, S> {
    Read(Read<'a>),
    Paint(paint::Row<'a, S>),
}

/// What hands on each row of superblocks: from each tile, and to each row, a tile across after the
/// other. A frame that copies from itself is painted as a single row.
type Pipes = (Vec<Vec<Giver<Strip>>>, Vec<Vec<Taker<Strip>>>);

/// The data of `count` tiles, before all but the last of which is its size.
fn cut(mut data: &[u8], count: usize, size_bytes: usize) -> Result<Vec<&[u8]>, Error> {
    let mut all = Vec::with_capacity(count);
    for _ in 1..count {
        let (size, rest) = data.split_at_checked(size_bytes).ok_or(Error::Damaged)?;
        let size = size.iter().rev();
        let size = size.fold(0, |size, &byte| size << 8 | usize::from(byte)) + 1;
        let (tile, rest) = rest.split_at_checked(size).ok_or(Error::Damaged)?;
        all.push(tile);
        data = rest;
    }
    all.push(data);
    Ok(all)
}

fn pipes(settings: &Settings) -> Pipes {
    let tiles = &settings.header.tiles;
    let side = settings.superblock().rows();
    let mut givers = Vec::with_capacity(tiles.count());
    let mut takers: Vec<Vec<_>> = Vec::new();
    takers.resize_with(settings.rows.div_ceil(side), Vec::new);
    for down in 0..tiles.rows.count() {
        let [first, end] = tiles.rows.span(down);
        for _ in 0..tiles.columns.count() {
            let own = (first / side..end.div_ceil(side)).map(|row| {
                let (giver, taker) = pipe();
                takers[row].push(taker);
                giver
            });
            givers.push(own.collect());
        }
    }
    if settings.header.block_copy {
        takers = Vec::from([takers.into_iter().flatten().collect()]);
    }
    (givers, takers)
}

/// What a tile leaves: its restoration units, and its statistics when they are kept.
type Done = (Vec<Restored>, Option<Statistics>);

/// A tile to read: its number, what it changes, its data and who takes its rows.
type Read<'a> = (usize, Share<'a>, &'a [u8], Vec<Giver<Strip>>);

/// Reads tiles, and paints the rows that are in `strips`.
fn run<S: Stored>(
    settings: &Settings,
    read: Vec<Read<'_>>,
    planes: &mut [Plane<S>],
    strips: Vec<Vec<Taker<Strip>>>,
) -> Result<Vec<Option<Done>>, Error> {
    let read = read.into_iter().map(Job::Read);
    let mut jobs: Vec<_> = read.collect();
    if !strips.is_empty() {
        let rows = paint::rows(settings, planes, strips).into_iter();
        jobs.extend(rows.map(Job::Paint));
    }
    crew::each(jobs, settings.threads, |job| match job {
        Job::Read((at, share, data, givers)) => {
            let tile = Tile::new(settings, share, at, data)?;
            tile.read(givers).map(Some)
        }
        Job::Paint(row) => row.paint().map(|()| None),
    })
}

/// Does all that comes after the prediction and the coefficients.
fn smooth<S: Stored>(
    settings: &Settings,
    frame: &Frame,
    mut planes: Vec<Plane<S>>,
) -> Result<Planes, Error> {
    deblock::deblock(settings, frame, &mut planes)?;
    if settings.header.restoration.is_some() {
        let mut before = planes.clone();
        directional::filter(settings, frame, &mut planes)?;
        superres::widen(settings, &mut before)?;
        superres::widen(settings, &mut planes)?;
        restore::restore(settings, &frame.units, &before, &mut planes)?;
    } else {
        directional::filter(settings, frame, &mut planes)?;
        superres::widen(settings, &mut planes)?;
    }
    Ok(S::keep(planes))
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
        let data = data.get(bits.bytes()..).ok_or(Error::Damaged)?;
        let data = cut(data, last - first + 1, tiles.size_bytes)?;
        let is_whole = last + 1 == tiles.count();
        let settings = &self.settings;
        let (mut givers, mut takers) = pipes(settings);
        for (taker, early) in takers.iter_mut().flatten().zip(self.early.drain(..)) {
            if let Some(strip) = early {
                let (giver, there) = pipe();
                giver.give(strip);
                *taker = there;
            }
        }
        let (shares, planes) = self.frame.split(settings);
        let read = shares.into_iter().zip(&mut givers).enumerate().skip(first);
        let read: Vec<_> = read
            .zip(data)
            .map(|((at, (share, givers)), data)| (at, share, data, take(givers)))
            .collect();
        // nobody waits for the tiles that come later
        drop(givers);
        let mut waiting = Vec::new();
        let painted = if is_whole {
            takers
        } else {
            waiting = takers;
            Vec::new()
        };
        let done = with_planes!(planes, planes => run(settings, read, planes, painted)?);
        for (units, statistics) in done.into_iter().flatten() {
            for (plane, (column, row), unit) in units {
                *self.frame.units[plane].at_mut(column, row) = unit;
            }
            self.statistics = statistics.or(self.statistics.take());
        }
        self.early = waiting.iter().flatten().map(Taker::take).collect();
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
        let planes = take(&mut frame.planes);
        frame.planes = with_planes!(planes, planes => smooth(&settings, &frame, planes)?);
        Ok((settings, frame, statistics))
    }
}
