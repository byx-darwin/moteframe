//! The foreground's exclusive chip radio operations.
#[cfg(feature = "fr8026d-backend")]
use fr8026d_chip::radio;
#[cfg(not(feature = "fr8026d-backend"))]
use fr8029d_chip::radio;

#[cfg(feature = "fr8026d-backend")]
fn board_profile() -> Result<radio::RadioProfile, u32> {
    const PROFILE: Result<radio::RadioProfile, radio::Error> =
        radio::RadioProfile::from_board_timing(option_env!("FR26_BLE_EVENT_TIMING"));
    PROFILE.map_err(|error| error as u32)
}

pub(super) fn clock() -> Option<u32> {
    // SAFETY: The foreground owns the scheduler clock latch.
    unsafe { radio::clock() }
}

#[cfg(all(feature = "ble-gatt-board", feature = "ble-gatt-event-driven"))]
pub(super) fn clock_snapshot() -> Option<(u32, u16)> {
    // SAFETY: The foreground owns the scheduler clock latch.
    unsafe { radio::clock_snapshot() }
}

#[cfg(all(feature = "ble-gatt-board", feature = "ble-gatt-event-driven"))]
pub(super) fn event_end_pending() -> bool {
    // SAFETY: Only the foreground observes this initialized baseband here.
    unsafe { radio::event_end_pending() }
}

#[cfg(all(feature = "ble-adv-cold", not(feature = "fr8026d-backend")))]
pub(super) fn initialize() -> Result<(), u32> {
    // SAFETY: Reset has initialized the SRAM commands. This foreground owns
    // the FR8029D radio and QSPI during the boot-time trim read.
    unsafe {
        radio::initialize::<
            { cfg!(feature = "ble-gatt-xip") },
            { cfg!(all(feature = "ble-gatt-freertos", feature = "ble-gatt-xip")) },
        >()
    }
}

#[cfg(feature = "fr8026d-backend")]
#[inline(never)]
pub(super) fn initialize() -> Result<(), u32> {
    let profile = board_profile()?;
    // SAFETY: The FR26 SRAM target exclusively owns QSPI and the radio here.
    // Supplying this timing opts in to the qualified board/PA/clock contract.
    #[cfg(not(feature = "fr8026d-maintenance"))]
    let result = unsafe { radio::initialize_from_unit(profile) };
    #[cfg(feature = "fr8026d-maintenance")]
    let result = crate::fr26_maintenance::initialize_radio(profile);
    result.map_err(|error| error as u32)
}

#[cfg(feature = "fr8026d-backend")]
pub(super) fn configure_baseband() -> Result<(), u32> {
    let profile = board_profile()?;
    // SAFETY: Controller reset discards all pending descriptors before restarting.
    unsafe { radio::reset_scheduler(profile) }.map_err(|error| error as u32)
}

#[cfg(all(feature = "ble-gatt-board", not(feature = "fr8026d-backend")))]
pub(super) fn configure_baseband() -> Result<(), u32> {
    // SAFETY: The radio owner discards all old descriptors after reset.
    unsafe { radio::configure_baseband() }
}

#[cfg(not(feature = "ble-adv-cold"))]
pub(super) fn pending_slot() -> u32 {
    // SAFETY: The standalone foreground reads the exclusive scheduler slot.
    unsafe { radio::pending_slot() }
}

#[cfg(not(feature = "ble-gatt-board"))]
pub(super) fn clear_completed_event() {
    // SAFETY: The standalone foreground leaves no outstanding completion.
    unsafe { radio::clear_completed_event() };
}

pub(super) fn take_event_end() -> Option<u32> {
    // SAFETY: Only the foreground acknowledges an event it owns.
    unsafe { radio::take_event_end() }
}

#[cfg(feature = "ble-adv-cold")]
pub(super) fn scheduler_fault() -> Option<u32> {
    // SAFETY: The exclusive radio owner checks the scheduler.
    unsafe { radio::scheduler_fault() }
}

#[cfg(feature = "ble-connect-probe")]
pub(super) fn submit_slot(slot: u32, words: &[u16; 8]) {
    // SAFETY: The radio owner wraps the slot modulo 16 and submits only when idle.
    unsafe { radio::submit_slot(slot, words) };
}

#[cfg(any(not(feature = "ble-gatt-board"), feature = "ble-central-board"))]
pub(super) fn arm_slot(slot: u32) {
    // SAFETY: The exclusive radio owner has initialized this idle slot and wraps its index modulo 16.
    unsafe { radio::arm_slot(slot) };
}

#[cfg(feature = "ble-connect-probe")]
pub(super) fn set_rx_queue(offset: u16) {
    // SAFETY: The receiver installs its new descriptors while the scheduler is idle.
    unsafe { radio::set_rx_queue(offset) };
}

pub(super) fn write_record(base: usize, words: &[u16]) {
    // SAFETY: Callers use aligned, nonoverlapping packet RAM records they own.
    unsafe { radio::write_record(base, words) };
}

#[cfg(feature = "ble-connect-probe")]
pub(super) fn packet_byte(address: usize) -> u8 {
    // SAFETY: The receiver validates the descriptor's packet RAM buffer.
    unsafe { radio::packet_byte(address) }
}

pub(super) fn set_packet_byte(address: usize, byte: u8) {
    // SAFETY: All callers fill an owned packet buffer before submitting it.
    unsafe { radio::set_packet_byte(address, byte) };
}

pub(super) fn packet_halfword(address: usize) -> u16 {
    // SAFETY: Probes use aligned fields of installed packet RAM records.
    unsafe { radio::packet_halfword(address) }
}

#[cfg(feature = "ble-connect-probe")]
pub(super) fn set_packet_halfword(address: usize, value: u16) {
    // SAFETY: Probes write aligned fields on CPU-owned descriptors and records.
    unsafe { radio::set_packet_halfword(address, value) };
}

#[cfg(feature = "ble-connect-probe")]
pub(super) fn packet_word(address: usize) -> u32 {
    // SAFETY: The receiver reads aligned timestamp words in owned descriptors.
    unsafe { radio::packet_word(address) }
}

#[cfg(feature = "ble-gatt-board")]
pub(super) fn set_phy(control: u16, rates: u8) {
    // SAFETY: The link owns this connection record and applies the rates at the instant.
    unsafe { radio::set_phy(control, rates) };
}

#[cfg(feature = "ble-central-board")]
pub(super) type CentralTx = radio::LegacyDataTx;

#[cfg(feature = "ble-central-board")]
pub(super) fn central_transmit(header: u8, bytes: &[u8]) -> Option<CentralTx> {
    // SAFETY: The board owns the idle short Central link and retains its token.
    unsafe { CentralTx::submit(header, bytes) }
}

#[cfg(feature = "ble-central-board")]
pub(super) fn central_acknowledged(tx: &CentralTx) -> bool {
    // SAFETY: The board only polls this token after a matching slot returns.
    unsafe { tx.acknowledged() }
}

#[cfg(feature = "ble-central-board")]
pub(super) fn central_random(seed: &mut [u8; 8]) -> Result<(), u32> {
    fr8029d_chip::trng::fill(seed).map_err(|_| 26)
}
