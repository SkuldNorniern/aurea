//! The parameter sets of a stream.

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::sets::{Scales, Sequence, Settings};
use crate::Error;
use crate::common::nal::Payload;

/// The settings of a slice with all they build on.
#[derive(Clone, Debug)]
pub(super) struct Active {
    pub(super) sequence: Arc<Sequence>,
    pub(super) settings: Arc<Settings>,
    pub(super) scales: Arc<Scales>,
}

/// A set as it was stored, and what it was read to.
#[derive(Debug)]
struct Stored<T> {
    id: u32,
    unit: Vec<u8>,
    read: Option<T>,
}

#[derive(Debug, Default)]
pub(super) struct Sets {
    sequences: Vec<Stored<Arc<Sequence>>>,
    settings: Vec<Stored<Active>>,
}

/// Puts a set in its place. Whether it is another one than was there.
fn put<T>(sets: &mut Vec<Stored<T>>, set: Stored<T>) -> bool {
    match sets.iter_mut().find(|old| old.id == set.id) {
        Some(old) if old.unit == set.unit => return false,
        Some(old) => *old = set,
        None => sets.push(set),
    }
    true
}

impl Sets {
    pub(super) fn add_sequence(&mut self, unit: &[u8]) -> Result<(), Error> {
        let (id, sequence) = Sequence::read(Payload::new(unit, 1)?.bits())?;
        let is_new = put(
            &mut self.sequences,
            Stored {
                id,
                unit: unit.into(),
                read: Some(Arc::new(sequence)),
            },
        );
        if is_new {
            // they may be read in another way now
            for settings in &mut self.settings {
                settings.read = None;
            }
        }
        Ok(())
    }

    /// Settings are read when a slice uses them, as their sequence may come later.
    pub(super) fn add_settings(&mut self, unit: &[u8]) -> Result<(), Error> {
        let (id, _) = Settings::ids(&mut Payload::new(unit, 1)?.bits())?;
        put(
            &mut self.settings,
            Stored {
                id,
                unit: unit.into(),
                read: None,
            },
        );
        Ok(())
    }

    pub(super) fn active(&mut self, id: u32) -> Result<&Active, Error> {
        let stored = self.settings.iter_mut().find(|set| set.id == id);
        let stored = stored.ok_or(Error::Damaged)?;
        if stored.read.is_none() {
            let payload = Payload::new(&stored.unit, 1)?;
            let (_, sequence) = Settings::ids(&mut payload.bits())?;
            let sequence = self.sequences.iter().find(|set| set.id == sequence);
            let sequence = sequence.and_then(|set| set.read.clone());
            let sequence = sequence.ok_or(Error::Damaged)?;
            let settings = Settings::read(payload.bits(), &sequence)?;
            stored.read = Some(Active {
                scales: Scales::new(&sequence, &settings).into(),
                settings: Arc::new(settings),
                sequence,
            });
        }
        stored.read.as_ref().ok_or(Error::Damaged)
    }
}
