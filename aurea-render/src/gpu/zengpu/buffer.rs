//! Vertex buffers for instance data, one slot per frame the gpu may still be reading. A slot
//! is reused once the device says its buffer is idle, the set grows when none is. Each buffer
//! doubles to fit the largest stream seen so far. Buffers are host visible (`MemoryUsage::CpuToGpu`).

use zengpu::native::NativeDevice;
use zengpu::{BufferDesc, BufferHandle, BufferUsage, GpuDevice, GpuError, MemoryUsage, Result};

const MAX_SLOTS: usize = 8;

struct BufferSlot {
    handle: Option<BufferHandle>,
    capacity: u64,
}

impl BufferSlot {
    fn grow(
        &mut self,
        needed: u64,
        create: impl FnOnce(u64) -> Result<BufferHandle>,
        destroy: impl FnOnce(BufferHandle),
    ) -> Result<()> {
        if needed <= self.capacity && self.handle.is_some() {
            return Ok(());
        }
        let capacity = needed
            .checked_next_power_of_two()
            .ok_or(GpuError::OutOfMemory(MemoryUsage::CpuToGpu))?;
        let fresh = create(capacity)?;
        let previous = self.handle.replace(fresh);
        self.capacity = capacity;
        if let Some(previous) = previous {
            destroy(previous);
        }
        Ok(())
    }
}

pub struct GrowableBuffer {
    slots: Vec<BufferSlot>,
    /// Slot written last, rotation starts after it.
    last: usize,
    /// Slot `prepare` chose, `upload` writes it.
    reserved: Option<usize>,
    usage: BufferUsage,
}

impl GrowableBuffer {
    pub fn new(usage: BufferUsage) -> Self {
        Self {
            slots: Vec::new(),
            last: 0,
            reserved: None,
            usage: usage | BufferUsage::VERTEX,
        }
    }

    /// Reserve a slot the gpu is done with, without writing it.
    pub fn prepare(&mut self, device: &NativeDevice, len: usize) -> Result<()> {
        if len == 0 {
            self.reserved = None;
            return Ok(());
        }
        let index = pick_slot(&mut self.slots, self.last, MAX_SLOTS, |handle| {
            device.buffer_busy(handle)
        })?;
        self.slots[index].grow(
            len as u64,
            |capacity| {
                device.create_buffer(BufferDesc {
                    size: capacity,
                    usage: self.usage,
                    memory: MemoryUsage::CpuToGpu,
                })
            },
            |old| device.destroy_buffer(old),
        )?;
        self.reserved = Some(index);
        Ok(())
    }

    /// Writes `data` into the reserved slot and returns its buffer. Empty data gives `None`.
    pub fn upload(&mut self, device: &NativeDevice, data: &[u8]) -> Result<Option<BufferHandle>> {
        if data.is_empty() {
            return Ok(None);
        }
        let fits = |slot: &BufferSlot| {
            slot.handle
                .is_some_and(|h| slot.capacity >= data.len() as u64 && !device.buffer_busy(h))
        };
        if !self.reserved.is_some_and(|i| fits(&self.slots[i])) {
            self.prepare(device, data.len())?;
        }
        let index = self.reserved.take().expect("prepare reserves a slot");
        let handle = self.slots[index]
            .handle
            .expect("capacity > 0 implies handle is set");
        device.write_buffer(handle, 0, data)?;
        self.last = index;
        Ok(Some(handle))
    }

    pub fn destroy(&mut self, device: &NativeDevice) {
        for slot in self.slots.drain(..) {
            if let Some(handle) = slot.handle {
                device.destroy_buffer(handle);
            }
        }
        self.last = 0;
        self.reserved = None;
    }

    #[cfg(test)]
    pub fn reserved_bytes(&self) -> u64 {
        self.slots.iter().map(|slot| slot.capacity).sum()
    }
}

/// First free slot after `last`, so slots rotate. A slot without a buffer is free. When all
/// are busy a new one is added, up to `max`.
fn pick_slot(
    slots: &mut Vec<BufferSlot>,
    last: usize,
    max: usize,
    busy: impl Fn(BufferHandle) -> bool,
) -> Result<usize> {
    let count = slots.len();
    for step in 1..=count {
        let index = (last + step) % count;
        if slots[index].handle.is_none_or(|handle| !busy(handle)) {
            return Ok(index);
        }
    }
    if count >= max {
        return Err(GpuError::Backend(format!(
            "instance buffer: all {max} slots are still in use by the gpu"
        )));
    }
    slots.push(BufferSlot {
        handle: None,
        capacity: 0,
    });
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_growth_preserves_the_old_buffer_and_retry_replaces_it_once() {
        let old = BufferHandle::from_parts(1, 0);
        let new = BufferHandle::from_parts(2, 0);
        let mut slot = BufferSlot {
            handle: Some(old),
            capacity: 16,
        };
        assert!(
            slot.grow(
                33,
                |_| Err(GpuError::OutOfMemory(MemoryUsage::CpuToGpu)),
                |_| panic!("destroyed on failure")
            )
            .is_err()
        );
        assert_eq!(slot.handle, Some(old));
        assert_eq!(slot.capacity, 16);
        slot.grow(8, |_| panic!("should fit"), |_| panic!("should survive"))
            .expect("reuse");
        let mut destroyed = Vec::new();
        slot.grow(
            33,
            |capacity| {
                assert_eq!(capacity, 64);
                Ok(new)
            },
            |handle| destroyed.push(handle),
        )
        .expect("retry");
        assert_eq!(destroyed, [old]);
        assert_eq!(slot.handle, Some(new));
        assert_eq!(slot.capacity, 64);
    }

    #[test]
    fn slots_rotate_skip_busy_grow_and_stop_at_the_cap() {
        let h = |i| BufferHandle::from_parts(i, 0);
        let slot = |i| BufferSlot {
            handle: Some(h(i)),
            capacity: 16,
        };
        let mut slots = vec![slot(1), slot(2), slot(3)];
        assert_eq!(pick_slot(&mut slots, 0, 4, |_| false).unwrap(), 1);
        assert_eq!(pick_slot(&mut slots, 2, 4, |_| false).unwrap(), 0);
        assert_eq!(pick_slot(&mut slots, 0, 4, |b| b == h(2)).unwrap(), 2);
        assert_eq!(pick_slot(&mut slots, 0, 4, |_| true).unwrap(), 3);
        assert_eq!(slots.len(), 4);
        slots[3].handle = Some(h(4));
        assert!(pick_slot(&mut slots, 0, 4, |_| true).is_err());
    }
}
