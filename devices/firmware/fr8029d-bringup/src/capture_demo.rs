//! A timer-driven fixture for exercising acquisition without an external sensor.

use crate::capture_buffer::CaptureBuffer;
use core::{cell::RefCell, fmt};

const PERIOD_US: u64 = 10_000;
const TAG: u8 = 0xae;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Batch {
    first: u32,
    count: u8,
}

struct Offer {
    batch: Batch,
    // This batch began at the queue head. No other command consumes samples,
    // so each overwrite removes one remaining sample of the offer until zero.
    retained: u8,
}

struct State {
    buffer: CaptureBuffer,
    running: bool,
    next_us: Option<u64>,
    missed: u32,
    offered: Option<Offer>,
    acknowledged: Option<Batch>,
}

impl State {
    const fn new() -> Self {
        Self {
            buffer: CaptureBuffer::new(),
            running: false,
            next_us: None,
            missed: 0,
            offered: None,
            acknowledged: None,
        }
    }

    fn acknowledge(&mut self, batch: Batch) -> bool {
        let Some(offer) = self.offered.as_ref().filter(|offer| offer.batch == batch) else {
            return self.acknowledged == Some(batch);
        };
        self.buffer.consume(offer.retained);
        self.offered = None;
        self.acknowledged = Some(batch);
        true
    }
}

/// Foreground-owned 100 Hz acquisition with a deterministic sample source.
///
/// The caller advances the timer independently of BLE requests and keeps the
/// instance across reconnects. A stopped session can be drained or restarted.
pub struct DemoCapture {
    state: RefCell<State>,
}

impl fmt::Debug for DemoCapture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DemoCapture").finish_non_exhaustive()
    }
}

impl Default for DemoCapture {
    fn default() -> Self {
        Self::new()
    }
}

impl DemoCapture {
    /// Create a stopped session with an empty buffer.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: RefCell::new(State::new()),
        }
    }

    /// Service at most one sample using a monotonic microsecond clock.
    /// Missed slots are counted without shifting the original sampling phase.
    pub fn poll(&self, now_us: u64) {
        let mut state = self.state.borrow_mut();
        if !state.running {
            return;
        }
        let delay_us = if let Some(next_us) = state.next_us {
            let Some(elapsed) = now_us.checked_sub(next_us) else {
                return;
            };
            let missed = u32::try_from(elapsed / PERIOD_US).unwrap_or(u32::MAX);
            state.missed = state.missed.saturating_add(missed);
            let [lo, hi, ..] = state.buffer.next_sequence().to_le_bytes();
            if state.buffer.push(u16::from_le_bytes([lo, hi]), 1)
                && let Some(offer) = &mut state.offered
            {
                offer.retained = offer.retained.saturating_sub(1);
            }
            PERIOD_US - elapsed % PERIOD_US
        } else {
            PERIOD_US
        };
        state.next_us = now_us.checked_add(delay_us);
        state.running = state.next_us.is_some();
    }

    /// Return the time to service the next slot, or `None` while stopped.
    #[must_use]
    pub fn delay_us(&self, now_us: u64) -> Option<u32> {
        let state = self.state.borrow();
        state.running.then(|| {
            let delay = state.next_us.unwrap_or(now_us).saturating_sub(now_us);
            u32::try_from(delay).unwrap_or(u32::MAX)
        })
    }

    /// Process a fixture command and write the matching Notify value.
    /// A batch stays in the ring until acknowledged with its first sequence
    /// and sample count. A valid acknowledgement remains replayable until the
    /// next one is accepted or the capture is restarted.
    /// Unsupported or malformed frames leave the session and reply untouched
    /// and return `false`. A well-formed rejected ACK sets reply flag bit 1.
    pub fn request(&self, frame: &[u8], out: &mut [u8; 20]) -> bool {
        let [TAG, op, ..] = *frame else {
            return false;
        };
        let mut state = self.state.borrow_mut();
        let accepted = match *frame {
            [TAG, 1] => {
                if !state.running {
                    *state = State::new();
                    state.running = true;
                }
                true
            }
            [TAG, 2 | 5] => true,
            [TAG, 3] => {
                state.running = false;
                state.next_us = None;
                true
            }
            [TAG, 6, a, b, c, d, count] => state.acknowledge(Batch {
                first: u32::from_le_bytes([a, b, c, d]),
                count,
            }),
            _ => return false,
        };
        out.fill(0);
        let flags = u8::from(state.running) | (u8::from(!accepted) << 1);
        out[..3].copy_from_slice(&[TAG, op, flags]);
        if op == 2 {
            let (first, count) = state.buffer.peek_batch(out);
            state.offered = (count != 0).then_some(Offer {
                batch: Batch { first, count },
                retained: count,
            });
        } else {
            state.buffer.write_status(out);
            out[16..20].copy_from_slice(&state.missed.to_le_bytes());
        }
        true
    }
}
