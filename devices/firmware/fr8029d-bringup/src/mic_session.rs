//! MIC1 acquisition state used by the single foreground BLE runner.
#[cfg(test)]
use crate::MIC1;
use crate::capture_buffer::CaptureBuffer;
use crate::mic_config;
#[cfg(test)]
use crate::mic1;
use core::cell::RefCell;
use critical_section::Mutex;
#[cfg(not(test))]
use fr8029d_evb::MIC1;
#[cfg(not(test))]
use fr8029d_evb::saradc as mic1;

struct Capture {
    running: bool,
    buffer: CaptureBuffer,
    full_polls: u32,
}

impl Capture {
    const fn new() -> Self {
        Self {
            running: false,
            buffer: CaptureBuffer::new(),
            full_polls: 0,
        }
    }
}

static CAPTURE: Mutex<RefCell<Capture>> = Mutex::new(RefCell::new(Capture::new()));

fn state<R>(f: impl FnOnce(&mut Capture) -> R) -> R {
    critical_section::with(|cs| f(&mut CAPTURE.borrow_ref_mut(cs)))
}

pub(crate) fn poll_interval_us() -> Option<u32> {
    state(|s| s.running.then_some(2_000_000 / mic1::SAMPLE_RATE_HZ))
}

pub(crate) fn poll() {
    if poll_interval_us().is_none() {
        return;
    }
    let divisor = mic_config::value();
    for _ in 0..64 {
        // SAFETY: The single foreground owns the ADC for this capture.
        let Some(value) = (unsafe { mic1::poll_sample() }) else {
            break;
        };
        state(|s| s.buffer.push(value, divisor));
    }
    // SAFETY: Access the same ADC session polled above.
    if unsafe { mic1::take_overflow() } {
        state(|s| s.full_polls = s.full_polls.saturating_add(1));
    }
}

pub(crate) fn on_boot() {
    mic_config::restore();
}

pub(crate) fn on_disconnect() {
    stop();
    mic_config::maintenance();
}

fn stop() {
    if state(|s| core::mem::take(&mut s.running)) {
        // SAFETY: The foreground that started the ADC is releasing it.
        unsafe { mic1::stop() };
    }
}

pub(crate) fn request(frame: &[u8], out: &mut [u8; 20]) -> bool {
    let [0xad, op @ 1..=5, lo, hi] = *frame else {
        return false;
    };
    let arg = u16::from_le_bytes([lo, hi]);
    out.fill(0);
    out[0] = 0xad;
    out[1] = op;
    match op {
        1 => {
            if poll_interval_us().is_none() {
                // SAFETY: This is the sole ADC owner and the board supplies MIC1 wiring.
                let ready = unsafe { mic1::init(MIC1) };
                state(|s| {
                    *s = Capture::new();
                    s.running = ready;
                });
            }
        }
        2 => {
            poll();
            state(|s| s.buffer.write_batch(out));
        }
        3 => {
            poll();
            stop();
        }
        4 if (1..=64).contains(&arg) => {
            mic_config::apply(arg);
        }
        4 => out[2] |= 4,
        _ => {}
    }
    out[2] |= u8::from(mic_config::pending()) << 1;
    state(|s| {
        out[2] |= u8::from(s.running);
        if op != 2 {
            s.buffer.write_status(out);
            out[16..18].copy_from_slice(
                &u16::try_from(s.full_polls)
                    .unwrap_or(u16::MAX)
                    .to_le_bytes(),
            );
            out[18..20].copy_from_slice(&mic_config::value().to_le_bytes());
        }
    });
    true
}

/// The firmware's sole foreground capture and configuration session.
#[cfg(not(test))]
#[derive(Debug)]
pub struct MicSession {
    _foreground_only: core::marker::PhantomData<*mut ()>,
}

#[cfg(not(test))]
impl MicSession {
    /// Selects MIC1 for the foreground GATT runner.
    ///
    /// # Safety
    ///
    /// Use only on the FR8029D EVB with a 24 MHz crystal. The caller must
    /// run a single session in the foreground with exclusive SARADC access.
    ///
    /// With `mic1-config-layout-v1`, dedicate both layout-v1 configuration
    /// sectors to this session across firmware and update tools. Invoke
    /// restore before advertising and save after physical disconnect with
    /// sampling stopped. Reserve QSPI0, the NOR and the cache for those
    /// operations, excluding other writers, DMA and debugger accesses.
    /// Reset must copy the SRAM command routine. The fault handler and
    /// non-maskable exception paths must be safe during XIP unavailability.
    #[must_use]
    pub const unsafe fn new() -> Self {
        Self {
            _foreground_only: core::marker::PhantomData,
        }
    }
}

#[cfg(not(test))]
impl crate::gatt_runner::GattApplication for MicSession {
    type Response = [u8; 20];

    fn on_boot(&self) {
        on_boot();
    }

    fn poll(&self) {
        poll();
    }

    fn on_disconnect(&self) {
        on_disconnect();
    }

    fn response<'a>(&self, value: &'a [u8], scratch: &'a mut [u8; 20]) -> &'a [u8] {
        if request(value, scratch) {
            scratch
        } else {
            value
        }
    }
}

/// Caps a board sleep so a running capture is serviced between BLE events.
#[cfg(not(test))]
#[must_use]
pub fn acquisition_wake_delay(ble_delay_us: Option<u32>) -> Option<u32> {
    match (ble_delay_us, poll_interval_us()) {
        (Some(ble), Some(mic)) => Some(ble.min(mic)),
        (ble, mic) => ble.or(mic),
    }
}
