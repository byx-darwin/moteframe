//! Bounded acquisition storage shared by MIC1 and the synthetic source.

// A power-of-two capacity keeps sequence indexing valid across u32 wrap.
const CAPACITY: usize = 32;

pub(crate) struct CaptureBuffer {
    samples: [u16; CAPACITY],
    raw: u32,
    produced: u32,
    dropped: u32,
    queued: u8,
    skip: u16,
}

impl CaptureBuffer {
    pub(crate) const fn new() -> Self {
        Self {
            samples: [0; CAPACITY],
            raw: 0,
            produced: 0,
            dropped: 0,
            queued: 0,
            skip: 0,
        }
    }

    pub(crate) const fn next_sequence(&self) -> u32 {
        self.produced
    }

    /// Returns whether the oldest buffered sample was overwritten.
    pub(crate) fn push(&mut self, value: u16, divisor: u16) -> bool {
        self.raw = self.raw.wrapping_add(1);
        if self.skip != 0 {
            self.skip -= 1;
            return false;
        }
        self.skip = divisor.saturating_sub(1);
        self.samples[self.next_sequence() as usize % CAPACITY] = value;
        self.produced = self.produced.wrapping_add(1);
        if usize::from(self.queued) == CAPACITY {
            self.dropped = self.dropped.saturating_add(1);
            true
        } else {
            self.queued += 1;
            false
        }
    }

    #[allow(
        dead_code,
        reason = "The MIC1 session uses the immediate-read protocol"
    )]
    pub(crate) fn write_batch(&mut self, out: &mut [u8; 20]) {
        let (_, count) = self.peek_batch(out);
        self.consume(count);
    }

    pub(crate) fn peek_batch(&self, out: &mut [u8; 20]) -> (u32, u8) {
        let start = self.produced.wrapping_sub(u32::from(self.queued));
        out[4..8].copy_from_slice(&start.to_le_bytes());
        let count = self.queued.min(5);
        out[3] = count;
        for i in 0..count {
            let index = start.wrapping_add(u32::from(i)) as usize % CAPACITY;
            let pos = 10 + usize::from(i) * 2;
            out[pos..pos + 2].copy_from_slice(&self.samples[index].to_le_bytes());
        }
        (start, count)
    }

    /// Discard the oldest `count` samples, which must still be in the buffer.
    pub(crate) fn consume(&mut self, count: u8) {
        self.queued -= count;
    }

    pub(crate) fn write_status(&self, out: &mut [u8; 20]) {
        out[3] = self.queued;
        out[4..8].copy_from_slice(&self.raw.to_le_bytes());
        out[8..12].copy_from_slice(&self.produced.to_le_bytes());
        out[12..16].copy_from_slice(&self.dropped.to_le_bytes());
    }
}

#[cfg(test)]
#[test]
fn batch_spans_sequence_wrap_and_preserves_the_next_head() {
    let mut buffer = CaptureBuffer::new();
    buffer.produced = u32::MAX - 1;
    buffer.raw = u32::MAX - 1;
    for sample in 1..=6 {
        assert!(!buffer.push(sample, 1));
    }
    let mut frame = [0; 20];
    assert_eq!(buffer.peek_batch(&mut frame), (u32::MAX - 1, 5));
    assert_eq!(&frame[4..8], &(u32::MAX - 1).to_le_bytes());
    assert_eq!(&frame[10..], &[1, 0, 2, 0, 3, 0, 4, 0, 5, 0]);
    buffer.consume(5);
    assert_eq!(buffer.peek_batch(&mut frame), (3, 1));
    assert_eq!(&frame[10..12], &[6, 0]);
    assert_eq!(
        (buffer.raw, buffer.next_sequence(), buffer.dropped),
        (4, 4, 0)
    );
}
