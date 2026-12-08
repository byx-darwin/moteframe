//! SWD command for a single connect, MTU exchange, and disconnect.
#[cfg(feature = "ble-gatt-client")]
use ble_host_trouble::central_probe::EchoCheck;
use core::{
    num::NonZeroU16,
    sync::atomic::{AtomicU32, Ordering},
};
#[cfg(any(feature = "ble-central", feature = "ble-gatt-client"))]
use fr8029dp_chip::radio;
#[cfg(feature = "ble-service-timing")]
use fr8029dp_chip::radio::central_probe::CentralTiming;
use fr8029dp_chip::radio::central_probe::{Diagnostics, TrialRequest};

#[cfg(feature = "ble-central-radio")]
pub(super) mod gatt;
#[cfg(all(feature = "ble-ab-ota", feature = "ble-gatt-dual"))]
mod gatt_product;

#[cfg(feature = "ble-central")]
pub(super) const COMMAND: u32 = u32::from_le_bytes(*b"TX1M");
#[cfg(feature = "ble-gatt-client")]
pub(super) const GATT_COMMAND: u32 = u32::from_le_bytes(*b"GTC1");
#[cfg(feature = "ble-gatt-client")]
pub(super) const GATT_FIRST_FRAGMENT: u32 = u32::from_le_bytes(*b"GTC2");
const CANCEL: u32 = u32::from_le_bytes(*b"STOP");

#[unsafe(no_mangle)]
static fr29dp_central_status: AtomicU32 = AtomicU32::new(0);
// Peer (LE bytes), upper bytes / TxAdd / reserved, access address,
// CRCInit, and measured LE 1M RX delay in microseconds.
#[unsafe(no_mangle)]
static fr29dp_central_request: [AtomicU32; 5] = [const { AtomicU32::new(0) }; 5];
#[unsafe(no_mangle)]
static fr29dp_central_cancel: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
static fr29dp_central_observations: [AtomicU32; 27] = [const { AtomicU32::new(0) }; 27];

// Phase, advertisement clock, minimum lead, first anchor, first submission,
// and the clock of first reception or expiry. Publish phase last.
#[cfg(feature = "ble-service-timing")]
#[unsafe(no_mangle)]
static fr29dp_central_timing: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];

#[cfg(feature = "ble-service-timing")]
pub(super) fn clear_timing() {
    for word in &fr29dp_central_timing {
        word.store(0, Ordering::Relaxed);
    }
}

pub(in crate::ble_scan) struct Report<'a>(pub(in crate::ble_scan) Option<&'a dyn Fn()>);

#[cfg(any(
    feature = "ble-central",
    feature = "ble-gatt-client",
    all(feature = "ble-gatt-dual", not(feature = "ble-ab-ota"))
))]
pub(super) const REPORT: Report<'static> = Report(None);

impl Diagnostics for Report<'_> {
    fn load(&self, index: usize) -> u32 {
        fr29dp_central_observations[index].load(Ordering::Relaxed)
    }

    fn store(&self, index: usize, value: u32) {
        fr29dp_central_observations[index].store(value, Ordering::Relaxed);
    }

    fn should_cancel(&self) -> bool {
        #[cfg(feature = "ble-gatt-dual")]
        if super::dual::cancel_central_open() {
            return true;
        }
        fr29dp_central_cancel.load(Ordering::Acquire) == CANCEL
    }

    fn between_open_events(&self) {
        if let Some(poll_local) = self.0 {
            poll_local();
        }
    }

    #[cfg(feature = "ble-service-timing")]
    fn central_timing(&self, event: CentralTiming) {
        let words = &fr29dp_central_timing;
        let phase = match event {
            CentralTiming::Anchor {
                advertisement,
                min_lead_units,
                first,
            } => {
                words[1].store(advertisement, Ordering::Relaxed);
                words[2].store(u32::from(min_lead_units), Ordering::Relaxed);
                words[3].store(first, Ordering::Relaxed);
                1
            }
            CentralTiming::FirstSubmitted(now) => {
                words[4].store(now, Ordering::Relaxed);
                2
            }
            CentralTiming::Synchronized(now) => {
                words[5].store(now, Ordering::Relaxed);
                3
            }
            CentralTiming::Expired(now) => {
                words[5].store(now, Ordering::Relaxed);
                if words[0].load(Ordering::Relaxed) == 2 {
                    5
                } else {
                    4
                }
            }
        };
        words[0].store(phase, Ordering::Release);
    }
}

#[cfg(any(feature = "ble-central", feature = "ble-gatt-client"))]
pub(super) enum Trial {
    #[cfg(feature = "ble-central")]
    Mtu,
    #[cfg(feature = "ble-gatt-client")]
    Gatt(EchoCheck),
}

#[cfg(any(feature = "ble-central", feature = "ble-gatt-client"))]
pub(super) fn service(trial: Trial) {
    #[cfg(feature = "ble-gatt-client")]
    gatt::clear_phase();
    #[cfg(feature = "ble-service-timing")]
    clear_timing();
    if super::recovery_failed() {
        fr29dp_central_status.store(radio::Error::BasebandReset as u32, Ordering::Release);
        return;
    }
    for field in &fr29dp_central_observations {
        field.store(0, Ordering::Relaxed);
    }
    fr29dp_central_status.store(1, Ordering::Relaxed);
    let result = exchange(trial);
    fr29dp_central_cancel.store(0, Ordering::Release);
    fr29dp_central_status.store(result.map_or_else(|error| error, |()| 6), Ordering::Release);
}

#[cfg(any(feature = "ble-central", feature = "ble-gatt-client"))]
fn exchange(trial: Trial) -> Result<(), u32> {
    let input = take_input()?;
    let profile = super::unit_profile()?;
    super::initialize(&profile)?;
    let trial = match trial {
        #[cfg(feature = "ble-central")]
        Trial::Mtu => {
            // SAFETY: This command owns the freshly initialized baseband.
            unsafe { radio::central_probe::run_trial(&input.request, input.delay, &REPORT) }
        }
        #[cfg(feature = "ble-gatt-client")]
        Trial::Gatt(check) => gatt::run(input, &profile, check),
    };
    if let Err(error) = super::recover(&profile) {
        REPORT.store(11, error);
        return Err(error);
    }
    trial
}

pub(super) struct Input {
    request: TrialRequest,
    delay: NonZeroU16,
    #[cfg(feature = "ble-central-radio")]
    peer: [u8; 6],
    #[cfg(feature = "ble-central-radio")]
    random: bool,
}

#[cfg(all(feature = "ble-ab-ota", feature = "ble-gatt-dual"))]
impl From<crate::local_maintenance::CentralAttempt> for Input {
    fn from(attempt: crate::local_maintenance::CentralAttempt) -> Self {
        let (request, peer, delay) = attempt.into_parts();
        Self {
            request,
            delay,
            peer: peer.address(),
            random: peer.is_random(),
        }
    }
}

pub(super) fn take_input() -> Result<Input, u32> {
    let [lower_peer, upper_peer, access, crc, delay]: [u32; 5] =
        core::array::from_fn(|index| fr29dp_central_request[index].swap(0, Ordering::AcqRel));
    let [a, b, c, d] = lower_peer.to_le_bytes();
    let [e, f, kind, reserved] = upper_peer.to_le_bytes();
    if reserved != 0 || kind > 1 {
        return Err(21);
    }
    let delay_us = u16::try_from(delay)
        .ok()
        .and_then(NonZeroU16::new)
        .ok_or(22_u32)?;
    let request = TrialRequest::new(
        super::LOCAL_ADDRESS,
        [a, b, c, d, e, f],
        kind == 1,
        access,
        crc,
    )?;
    request.validate()?;
    Ok(Input {
        request,
        delay: delay_us,
        #[cfg(feature = "ble-central-radio")]
        peer: [a, b, c, d, e, f],
        #[cfg(feature = "ble-central-radio")]
        random: kind == 1,
    })
}
