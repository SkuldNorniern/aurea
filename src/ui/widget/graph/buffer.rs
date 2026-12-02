//! Fixed-capacity sample storage.

/// A ring of samples with a fixed capacity.
///
/// ```
/// use aurea::ui::widget::graph::SampleBuffer;
/// let mut buf = SampleBuffer::with_capacity(3);
/// buf.extend([1.0, 2.0, 3.0, 4.0]);
/// assert_eq!(buf.len(), 3);
/// assert_eq!(buf.get(0), Some(2.0));
/// assert_eq!(buf.last(), Some(4.0));
/// assert_eq!(buf.extent(), Some((2.0, 4.0)));
/// ```
#[derive(Debug, Clone)]
pub struct SampleBuffer {
    samples: Vec<f64>,
    head: usize,
    filled: usize,
    written: u64,
}

impl SampleBuffer {
    /// Creates a buffer holding at most `capacity` samples.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            samples: vec![0.0; capacity],
            head: 0,
            filled: 0,
            written: 0,
        }
    }

    /// Adds a sample, dropping the oldest one when full.
    pub fn push(&mut self, value: f64) {
        self.written = self.written.saturating_add(1);
        if self.samples.is_empty() {
            return;
        }
        self.samples[self.head] = value;
        self.head = (self.head + 1) % self.samples.len();
        if self.filled < self.samples.len() {
            self.filled += 1;
        }
    }

    /// Adds many samples in order.
    pub fn extend(&mut self, values: impl IntoIterator<Item = f64>) {
        for value in values {
            self.push(value);
        }
    }

    /// How many samples are held.
    pub fn len(&self) -> usize {
        self.filled
    }

    /// Whether no sample has been kept.
    pub fn is_empty(&self) -> bool {
        self.filled == 0
    }

    /// The most samples that can be held.
    pub fn capacity(&self) -> usize {
        self.samples.len()
    }

    /// Total pushes since construction, including ones that were overwritten.
    pub fn written(&self) -> u64 {
        self.written
    }

    /// Drops every sample.
    pub fn clear(&mut self) {
        self.head = 0;
        self.filled = 0;
    }

    /// The sample `index` places after the oldest one.
    pub fn get(&self, index: usize) -> Option<f64> {
        if index >= self.filled {
            return None;
        }
        let start = (self.head + self.samples.len() - self.filled) % self.samples.len();
        self.samples
            .get((start + index) % self.samples.len())
            .copied()
    }

    /// The newest sample.
    pub fn last(&self) -> Option<f64> {
        self.get(self.filled.checked_sub(1)?)
    }

    /// The held samples as at most two contiguous runs, oldest first.
    pub fn slices(&self) -> (&[f64], &[f64]) {
        if self.samples.is_empty() || self.filled == 0 {
            return (&[], &[]);
        }
        let capacity = self.samples.len();
        let start = (self.head + capacity - self.filled) % capacity;
        if start + self.filled <= capacity {
            (&self.samples[start..start + self.filled], &[])
        } else {
            let first = capacity - start;
            (&self.samples[start..], &self.samples[..self.filled - first])
        }
    }

    /// Samples from oldest to newest.
    pub fn iter(&self) -> impl Iterator<Item = f64> + '_ {
        let (first, second) = self.slices();
        first.iter().chain(second.iter()).copied()
    }

    /// The `len` samples from index `start`, as at most two contiguous runs.
    pub fn range(&self, start: usize, len: usize) -> (&[f64], &[f64]) {
        let (first, second) = self.slices();
        let total = first.len() + second.len();
        if start >= total {
            return (&[], &[]);
        }
        let end = start.saturating_add(len).min(total);

        let head = if start < first.len() {
            &first[start..first.len().min(end)]
        } else {
            &[]
        };
        let tail_start = start.saturating_sub(first.len());
        let tail_end = end.saturating_sub(first.len()).min(second.len());
        let tail = if tail_start < tail_end {
            &second[tail_start..tail_end]
        } else {
            &[]
        };
        (head, tail)
    }

    /// Smallest and largest sample held, or `None` when empty.
    pub fn extent(&self) -> Option<(f64, f64)> {
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        for value in self.iter().filter(|v| v.is_finite()) {
            min = min.min(value);
            max = max.max(value);
        }
        if min.is_finite() {
            Some((min, max))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_samples_in_order() {
        let mut buf = SampleBuffer::with_capacity(4);
        buf.extend([1.0, 2.0, 3.0]);

        assert_eq!(buf.len(), 3);
        assert_eq!(buf.iter().collect::<Vec<_>>(), vec![1.0, 2.0, 3.0]);
        assert_eq!(buf.last(), Some(3.0));
    }

    #[test]
    fn overwrites_the_oldest_when_full() {
        let mut buf = SampleBuffer::with_capacity(3);
        buf.extend([1.0, 2.0, 3.0, 4.0, 5.0]);

        assert_eq!(buf.len(), 3);
        assert_eq!(buf.capacity(), 3);
        assert_eq!(buf.iter().collect::<Vec<_>>(), vec![3.0, 4.0, 5.0]);
        assert_eq!(buf.written(), 5, "the write count counts what was dropped");
    }

    #[test]
    fn wraps_many_times_without_losing_order() {
        let mut buf = SampleBuffer::with_capacity(3);
        buf.extend((0..100).map(f64::from));

        assert_eq!(buf.iter().collect::<Vec<_>>(), vec![97.0, 98.0, 99.0]);
    }

    #[test]
    fn a_zero_capacity_buffer_swallows_pushes() {
        let mut buf = SampleBuffer::with_capacity(0);
        buf.push(1.0);

        assert!(buf.is_empty());
        assert_eq!(buf.last(), None);
        assert_eq!(buf.extent(), None);
        assert_eq!(buf.written(), 1);
    }

    #[test]
    fn clear_keeps_capacity() {
        let mut buf = SampleBuffer::with_capacity(4);
        buf.extend([1.0, 2.0]);
        buf.clear();

        assert!(buf.is_empty());
        assert_eq!(buf.capacity(), 4);
        assert_eq!(buf.last(), None);
    }

    #[test]
    fn slices_give_the_samples_in_order() {
        let mut buf = SampleBuffer::with_capacity(4);
        buf.extend([1.0, 2.0, 3.0]);

        let (first, second) = buf.slices();
        let joined: Vec<f64> = first.iter().chain(second).copied().collect();
        assert_eq!(joined, vec![1.0, 2.0, 3.0]);
    }

    #[test]
    fn slices_split_where_the_ring_wraps() {
        let mut buf = SampleBuffer::with_capacity(3);
        buf.extend([1.0, 2.0, 3.0, 4.0, 5.0]);

        let (first, second) = buf.slices();
        assert!(!second.is_empty(), "this window straddles the wrap");
        let joined: Vec<f64> = first.iter().chain(second).copied().collect();
        assert_eq!(joined, vec![3.0, 4.0, 5.0]);
    }

    #[test]
    fn an_empty_buffer_has_empty_slices() {
        let buf = SampleBuffer::with_capacity(4);
        assert_eq!(buf.slices(), (&[][..], &[][..]));
    }

    #[test]
    fn range_takes_a_window_out_of_the_middle() {
        let mut buf = SampleBuffer::with_capacity(8);
        buf.extend([0.0, 1.0, 2.0, 3.0, 4.0, 5.0]);

        let (first, second) = buf.range(2, 3);
        let joined: Vec<f64> = first.iter().chain(second).copied().collect();
        assert_eq!(joined, vec![2.0, 3.0, 4.0]);
    }

    #[test]
    fn range_clamps_and_refuses_what_is_not_there() {
        let mut buf = SampleBuffer::with_capacity(8);
        buf.extend([0.0, 1.0, 2.0]);

        let (first, second) = buf.range(1, 100);
        let joined: Vec<f64> = first.iter().chain(second).copied().collect();
        assert_eq!(joined, vec![1.0, 2.0], "clamped to what exists");

        assert_eq!(buf.range(99, 1), (&[][..], &[][..]));
    }

    #[test]
    fn range_works_across_the_wrap() {
        let mut buf = SampleBuffer::with_capacity(4);
        buf.extend([1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);

        let (first, second) = buf.range(1, 2);
        let joined: Vec<f64> = first.iter().chain(second).copied().collect();
        assert_eq!(joined, vec![4.0, 5.0]);
    }

    #[test]
    fn extent_ignores_non_finite_samples() {
        let mut buf = SampleBuffer::with_capacity(8);
        buf.extend([1.0, f64::NAN, -3.0, f64::INFINITY, 2.0]);

        assert_eq!(buf.extent(), Some((-3.0, 2.0)));
    }

    #[test]
    fn extent_of_only_bad_samples_is_none() {
        let mut buf = SampleBuffer::with_capacity(4);
        buf.extend([f64::NAN, f64::NAN]);

        assert_eq!(buf.extent(), None);
    }
}
