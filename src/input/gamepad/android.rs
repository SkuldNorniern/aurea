//! Android: the pads `AureaActivity` follows, each sent whole on every change.

use std::sync::{Mutex, MutexGuard, PoisonError};

use super::state::{Found, Snapshot};

/// A pad as the Activity last sent it.
struct Sent {
    id: i32,
    name: String,
    state: Snapshot,
}

static SENT: Mutex<Vec<Sent>> = Mutex::new(Vec::new());

fn sent() -> MutexGuard<'static, Vec<Sent>> {
    SENT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Pad `id` as it is now: `buttons` in the order of [`super::PadButton`]'s variants and `axes` in
/// [`super::PadAxis`]'s, sticks up positive. `None` for `name` means it went away.
pub(crate) fn send(id: i32, name: Option<String>, buttons: u32, axes: [f32; 6]) {
    let mut pads = sent();
    let at = pads.iter().position(|pad| pad.id == id);
    match (name, at) {
        (None, Some(at)) => {
            pads.remove(at);
        }
        (None, None) => {}
        (Some(name), at) => {
            let pad = Sent {
                id,
                name,
                state: Snapshot::from_bits(buttons, axes),
            };
            match at {
                Some(at) => pads[at] = pad,
                None => pads.push(pad),
            }
        }
    }
}

pub(super) struct Source;

impl Source {
    pub(super) fn new() -> Source {
        Source
    }

    pub(super) fn read(&mut self, found: &mut Vec<Found>) {
        for pad in sent().iter() {
            found.push(Found {
                // device ids are not reused while the system runs.
                key: usize::try_from(pad.id).unwrap_or(usize::MAX),
                name: pad.name.clone(),
                state: pad.state,
            });
        }
    }
}
