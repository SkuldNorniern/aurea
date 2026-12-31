//! The parameter sets of a stream.

mod moments;
mod order;
mod scales;
mod sequence;
mod settings;
mod shown;

use alloc::sync::Arc;
use alloc::vec::Vec;

pub(super) use moments::Moments;
pub(super) use order::Order;
pub(super) use scales::Scales;
pub(super) use sequence::{Raw, Sequence};
pub(super) use settings::{Settings, Smoothing};

use crate::Error;
use crate::common::nal::Payload;

/// The settings of a slice with all they build on.
#[derive(Clone, Debug)]
pub(super) struct Active {
    pub(super) sequence: Arc<Sequence>,
    pub(super) settings: Arc<Settings>,
    pub(super) order: Arc<Order>,
    /// `None` when all are scaled alike.
    pub(super) scales: Option<Arc<Scales>>,
}

#[derive(Debug)]
struct Stored {
    id: u32,
    sequence: u32,
    payload: Payload,
    active: Option<Active>,
}

#[derive(Debug, Default)]
pub(super) struct Sets {
    sequences: Vec<(u32, Vec<u8>, Arc<Sequence>)>,
    settings: Vec<Stored>,
}

/// Bytes of the header of a unit.
pub(super) const HEAD: usize = 2;

impl Sets {
    pub(super) fn add_sequence(&mut self, unit: &[u8]) -> Result<(), Error> {
        if self.sequences.iter().any(|(_, old, _)| old == unit) {
            return Ok(());
        }
        let (id, sequence) = Sequence::read(Payload::new(unit, HEAD)?.bits())?;
        self.sequences.retain(|old| old.0 != id);
        self.sequences.push((id, unit.into(), Arc::new(sequence)));
        for stored in &mut self.settings {
            if stored.sequence == id {
                stored.active = None;
            }
        }
        Ok(())
    }

    pub(super) fn add_settings(&mut self, unit: &[u8]) -> Result<(), Error> {
        let payload = Payload::new(unit, HEAD)?;
        let (id, sequence) = Settings::ids(&mut payload.bits())?;
        self.settings.retain(|old| old.id != id);
        self.settings.push(Stored {
            id,
            sequence,
            payload,
            active: None,
        });
        Ok(())
    }

    pub(super) fn active(&mut self, id: u32) -> Result<&Active, Error> {
        let stored = self.settings.iter_mut().find(|set| set.id == id);
        let Stored {
            sequence,
            payload,
            active,
            ..
        } = stored.ok_or(Error::Damaged)?;
        if active.is_none() {
            let mut sequences = self.sequences.iter();
            let sequence = sequences.find(|set| set.0 == *sequence);
            let sequence = &sequence.ok_or(Error::Damaged)?.2;
            let settings = Settings::read(payload.bits(), sequence.is_extended)?;
            let lists = settings.lists.as_ref().or(sequence.lists.as_ref());
            let lists = lists.filter(|_| sequence.lists.is_some());
            *active = Some(Active {
                order: Arc::new(Order::new(sequence, &settings)?),
                scales: lists.map(|lists| lists.scales().into()),
                sequence: Arc::clone(sequence),
                settings: Arc::new(settings),
            });
        }
        active.as_ref().ok_or(Error::Damaged)
    }
}
