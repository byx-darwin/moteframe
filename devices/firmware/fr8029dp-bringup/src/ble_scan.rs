//! Debugger-triggered radio qualification for a DP unit.
#[cfg(feature = "ble-scan")]
use core::num::NonZeroU16;
#[cfg(not(feature = "ble-ota-unit-start"))]
use core::sync::atomic::AtomicU8;
use core::sync::atomic::{AtomicU32, Ordering};
use fr8029dp_chip::radio::{self, RadioProfile, TRIM_BYTES};
#[cfg(feature = "ble-scan")]
use fr8029dp_chip::radio::{LegacyPdu, PassiveScanWindow, ScanEvent, advertises_uuid128};

#[cfg(any(feature = "ble-central", feature = "ble-central-radio"))]
mod central;
#[cfg(feature = "ble-gatt-dual")]
mod dual;
#[cfg(any(feature = "ble-central-radio", feature = "ble-peripheral-radio"))]
mod gatt_time;
#[cfg(feature = "ble-peripheral-radio")]
mod peripheral;

#[cfg(feature = "ble-ab-ota")]
mod ota;

#[cfg(any(feature = "ble-gatt-peripheral", feature = "ble-gatt-dual"))]
const IDLE_BOARD_WORK_US: u32 = 2_000;

#[cfg(feature = "ble-scan")]
const SCAN: u32 = u32::from_le_bytes(*b"SCAN");
#[cfg(feature = "ble-scan")]
const LOCAL_ADDRESS: [u8; 6] = radio_address([0xcd, 0x1f, 0x86, 0xe2, 0xc4, 0xc0]);
#[cfg(feature = "ble-scan")]
const MAC_SERVICE: [u8; 16] = 0x2f8029d2_7ff7_48b0_a64e_d6ebc735b251_u128.to_le_bytes();
#[cfg(feature = "ble-scan")]
const WINDOW_COUNT: NonZeroU16 = NonZeroU16::MIN.saturating_add(7);

#[cfg(feature = "ble-ota-unit-start")]
#[used]
#[unsafe(link_section = ".dp_unit_profile")]
static UNIT: [u8; crate::ab_layout::UNIT_PROFILE_BYTES] =
    *include_bytes!(concat!(env!("OUT_DIR"), "/dp-unit-start.bin"));
#[cfg(feature = "ble-ota-unit-start")]
const BOOT_COMMAND: u32 = if cfg!(feature = "ble-gatt-dual") {
    u32::from_le_bytes(*b"GTD1")
} else {
    u32::from_le_bytes(*b"GTP1")
};
#[cfg(not(feature = "ble-ota-unit-start"))]
const BOOT_COMMAND: u32 = 0;

const fn radio_address(probe: [u8; 6]) -> [u8; 6] {
    #[cfg(feature = "ble-ota-unit-start")]
    {
        let _ = probe;
        [UNIT[8], UNIT[9], UNIT[10], UNIT[11], UNIT[12], UNIT[13]]
    }
    #[cfg(not(feature = "ble-ota-unit-start"))]
    probe
}

#[unsafe(no_mangle)]
static fr29dp_scan_command: AtomicU32 = AtomicU32::new(BOOT_COMMAND);
#[cfg(not(feature = "ble-ota-unit-start"))]
#[unsafe(no_mangle)]
static fr29dp_scan_timing: AtomicU32 = AtomicU32::new(0);
#[cfg(not(feature = "ble-ota-unit-start"))]
#[unsafe(no_mangle)]
static fr29dp_scan_trim: [AtomicU8; TRIM_BYTES] = [const { AtomicU8::new(0) }; TRIM_BYTES];
#[cfg(feature = "ble-scan")]
#[unsafe(no_mangle)]
static fr29dp_scan_status: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "ble-scan")]
#[unsafe(no_mangle)]
static fr29dp_scan_peer: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

#[cfg(feature = "ble-scan")]
enum ScanPeer {
    None,
    Unique([u32; 2]),
    Ambiguous,
}

#[repr(usize)]
enum Observation {
    #[cfg(feature = "ble-scan")]
    Submitted,
    #[cfg(feature = "ble-scan")]
    Completed,
    #[cfg(feature = "ble-scan")]
    Packets,
    #[cfg(feature = "ble-scan")]
    MacService,
    #[cfg(feature = "ble-scan")]
    Discarded,
    #[cfg(feature = "ble-scan")]
    SchedulerFault,
    RecoveryFault = 6,
}

#[unsafe(no_mangle)]
static fr29dp_scan_observations: [AtomicU32; 7] = [const { AtomicU32::new(0) }; 7];

fn record(observation: Observation, value: u32) {
    fr29dp_scan_observations[observation as usize].store(value, Ordering::Relaxed);
}

#[cfg(feature = "ble-scan")]
fn increment(observation: Observation) {
    fr29dp_scan_observations[observation as usize].fetch_add(1, Ordering::Relaxed);
}

pub(super) fn service(
    #[cfg(any(feature = "ble-gatt-peripheral", feature = "ble-gatt-dual"))]
    board: &mut impl crate::board_work::BoardWork,
) {
    let command = fr29dp_scan_command.swap(0, Ordering::AcqRel);
    #[cfg(feature = "ble-gatt-dual")]
    if command == dual::COMMAND {
        #[cfg(feature = "ble-service-timing")]
        gatt_time::timing::clear();
        dual::service(board);
        return;
    }
    #[cfg(feature = "ble-central")]
    if command == central::COMMAND {
        central::service(central::Trial::Mtu);
        return;
    }
    #[cfg(feature = "ble-gatt-client")]
    if matches!(
        command,
        central::GATT_COMMAND | central::GATT_FIRST_FRAGMENT
    ) {
        use ble_host_trouble::central_probe::EchoCheck;

        let check = if command == central::GATT_FIRST_FRAGMENT {
            EchoCheck::FirstFragment
        } else {
            EchoCheck::Complete
        };
        #[cfg(feature = "ble-service-timing")]
        gatt_time::timing::clear();
        central::service(central::Trial::Gatt(check));
        return;
    }
    #[cfg(feature = "ble-gatt-peripheral")]
    if command == peripheral::COMMAND {
        #[cfg(feature = "ble-service-timing")]
        gatt_time::timing::clear();
        peripheral::service(board);
    }
    #[cfg(feature = "ble-scan")]
    if command == SCAN {
        service_passive_scan();
    }
}

#[cfg(feature = "ble-scan")]
fn service_passive_scan() {
    for word in &fr29dp_scan_peer {
        word.store(0, Ordering::Relaxed);
    }
    if recovery_failed() {
        fr29dp_scan_status.store(radio::Error::BasebandReset as u32, Ordering::Release);
        return;
    }
    for value in &fr29dp_scan_observations {
        value.store(0, Ordering::Relaxed);
    }
    fr29dp_scan_status.store(1, Ordering::Relaxed);
    let result = scan();
    fr29dp_scan_status.store(result.map_or_else(|error| error, |()| 6), Ordering::Release);
}

fn recovery_failed() -> bool {
    fr29dp_scan_observations[Observation::RecoveryFault as usize].load(Ordering::Relaxed) != 0
}

#[cfg(feature = "ble-ota-unit-start")]
fn unit_profile() -> Result<RadioProfile, u32> {
    let timing = u32::from_le_bytes([UNIT[4], UNIT[5], UNIT[6], UNIT[7]]);
    let mut trim = [0; TRIM_BYTES];
    crate::xip_flash::Flash::claim()?.read_factory_trim(&mut trim);
    let profile = RadioProfile::from_unit(timing, &trim).map_err(|error| error as u32)?;
    let manifest = moteframe_ota::manifest(&trim).ok_or(46_u32)?;
    if manifest[8..] != UNIT[14..] {
        return Err(46);
    }
    // SAFETY: This is the privileged startup owner, before RF, with no other
    // eFuse or PMU activity. The unit build selects the reference power profile.
    unsafe { fr8029dp_chip::boot_power::verify_hardware() }.map_err(|error| error as u32)?;
    Ok(profile)
}

#[cfg(not(feature = "ble-ota-unit-start"))]
fn unit_profile() -> Result<RadioProfile, u32> {
    let timing = fr29dp_scan_timing.load(Ordering::Relaxed);
    let trim = core::array::from_fn(|index| fr29dp_scan_trim[index].load(Ordering::Relaxed));
    RadioProfile::from_unit(timing, &trim).map_err(|error| error as u32)
}

fn initialize(profile: &RadioProfile) -> Result<(), u32> {
    // SAFETY: The debugger arms the probe on a stopped DP board with qualified
    // per-unit settings. This SRAM image owns the radio with radio IRQs masked.
    unsafe { radio::initialize(profile) }.map_err(|error| {
        if error == radio::Error::BasebandReset {
            record(Observation::RecoveryFault, error as u32);
        }
        error as u32
    })
}

fn recover(profile: &RadioProfile) -> Result<(), u32> {
    // SAFETY: The foreground still owns the initialized radio and discards all
    // descriptors, including records from a failed or cancelled event.
    unsafe { radio::reset_scheduler(profile) }.map_err(|error| {
        record(Observation::RecoveryFault, error as u32);
        error as u32
    })
}

#[cfg(feature = "ble-scan")]
fn scan() -> Result<(), u32> {
    let profile = unit_profile()?;
    let window = PassiveScanWindow::new(20, NonZeroU16::MAX).ok_or(20_u32)?;
    initialize(&profile)?;
    // SAFETY: This foreground still exclusively owns the freshly initialized
    // baseband and uses a static random address in the receive-only record.
    let mut candidate = ScanPeer::None;
    let result = unsafe {
        radio::run_passive_probe(window, LOCAL_ADDRESS, WINDOW_COUNT, |event| {
            report_scan(event, &mut candidate);
        })
    };
    if result.is_err() {
        let _ = recover(&profile);
    } else {
        let words = match candidate {
            ScanPeer::None => [0; 3],
            ScanPeer::Unique([lower, upper]) => [1, lower, upper],
            ScanPeer::Ambiguous => [2, 0, 0],
        };
        for (destination, word) in fr29dp_scan_peer.iter().zip(words) {
            destination.store(word, Ordering::Relaxed);
        }
    }
    result.map_err(|error| error as u32)
}

#[cfg(feature = "ble-scan")]
fn report_scan(event: ScanEvent<'_>, candidate: &mut ScanPeer) {
    match event {
        ScanEvent::Submitted => increment(Observation::Submitted),
        ScanEvent::Completed => increment(Observation::Completed),
        ScanEvent::Packet(Some(packet)) => {
            increment(Observation::Packets);
            if advertises_uuid128(packet.data, &MAC_SERVICE) {
                increment(Observation::MacService);
                if packet.kind == LegacyPdu::AdvInd
                    && packet.peer != [0; 6]
                    && packet.peer != LOCAL_ADDRESS
                {
                    let [a, b, c, d, e, f] = packet.peer;
                    let words = [
                        u32::from_le_bytes([a, b, c, d]),
                        u32::from_le_bytes([e, f, u8::from(packet.random), 0]),
                    ];
                    match candidate {
                        ScanPeer::None => *candidate = ScanPeer::Unique(words),
                        ScanPeer::Unique(previous) if *previous != words => {
                            *candidate = ScanPeer::Ambiguous;
                        }
                        ScanPeer::Unique(_) | ScanPeer::Ambiguous => {}
                    }
                }
            }
        }
        ScanEvent::Packet(None) => increment(Observation::Discarded),
        ScanEvent::Fault(bits) => record(Observation::SchedulerFault, bits),
        ScanEvent::End { .. } => {}
    }
}
