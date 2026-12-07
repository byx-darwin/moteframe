//! Blocking receiver-only qualification probe over the shared ARM register backend.
use super as hardware;
use crate::radio::{
    CLOCK_MASK, PACKET_RAM, SLOT_STRIDE,
    records::{
        CONTROL_OFFSET, RX_COUNT, RX_FINE_AND_LINK, RX_HEADER, RX_OFFSET, RX_PAYLOAD, RX_READY,
        RX_STATUS, receive_ring, rx_descriptor_address, rx_link_id, slot_complete, status_slot,
    },
    scanner::{LegacyAdvertisement, PassiveScanWindow, received_legacy},
};
use core::{
    num::NonZeroU16,
    sync::atomic::{Ordering, fence},
};

const INTERVAL_TICKS: u32 = 80;
const SLOT_LEAD_TICKS: u32 = 12;
const EVENT_TIMEOUT_TICKS: u32 = 100;
const HALF_CLOCK: u32 = CLOCK_MASK.div_ceil(2);

/// Cause of an incomplete scan probe.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum ScanError {
    /// The coarse clock latch did not complete.
    Clock = 3,
    /// The scheduler did not advance within the probe budget.
    Timeout = 4,
    /// The completion flags report an interrupted window.
    SlotIncomplete = 5,
    /// The baseband reported a scheduling fault.
    Fault = 15,
    /// A descriptor refers to an unexpected receive buffer.
    RxDescriptor = 17,
    /// The probe missed the safe submission window.
    Late = 18,
    /// The scan window exceeds this probe's fixed scheduling interval.
    InvalidWindow = 20,
}

/// Observations delivered to the exclusive scan owner.
#[derive(Clone, Copy, Debug)]
pub enum ScanEvent<'a> {
    /// A scan window was submitted.
    Submitted,
    /// A window ended and its RX descriptors have been drained.
    Completed,
    /// The scheduler returned the slot status and descriptor flags.
    End {
        /// Scheduler event status.
        status: u32,
        /// Returned slot ownership/completion flags.
        flags: u16,
    },
    /// A valid legacy packet or an invalid descriptor with recycled ownership.
    Packet(Option<LegacyAdvertisement<'a>>),
    /// Raw scheduler fault.
    Fault(u32),
}

/// Schedule a bounded series of receive-only windows with the first link context.
///
/// The probe cadence is 25 ms. Use a receive window of at most 12.5 ms so
/// each independent event can be observed before submitting the next one.
///
/// # Safety
/// The caller owns an idle, initialized 0x1949_1001 baseband and its exchange
/// RAM. Exclude BLE IRQ and other users for the whole operation, including
/// the observer. Supply a valid local static random address. The previous
/// role must have stopped and released all records. On error the caller must
/// reset the scheduler before reusing the records or handing ownership off.
///
/// # Errors
/// Rejects an oversized window and reports a clock, scheduler or RX failure.
pub unsafe fn run_passive_probe(
    scan: PassiveScanWindow,
    address: [u8; 6],
    windows: NonZeroU16,
    mut report: impl FnMut(ScanEvent<'_>),
) -> Result<(), ScanError> {
    if scan.event_half_us() > 25_000 {
        return Err(ScanError::InvalidWindow);
    }
    let ring = receive_ring();
    // SAFETY: The exclusive foreground owns all exchange RAM and has stopped
    // the previous scheduler owner before installing the receive ring.
    unsafe {
        for (index, record) in ring.iter().enumerate() {
            hardware::write_record(rx_descriptor_address(index), record);
        }
        hardware::set_rx_queue(RX_OFFSET);
        hardware::write_record(
            PACKET_RAM + usize::from(CONTROL_OFFSET),
            &scan.control_record(address),
        );
        hardware::clear_completed_event();
    }
    let buffers = ring.map(|record| record[RX_PAYLOAD / 2]);
    scan_windows(scan, &buffers, windows, &mut report)
}

fn scan_windows(
    scan: PassiveScanWindow,
    buffers: &[u16; RX_COUNT],
    windows: NonZeroU16,
    report: &mut impl FnMut(ScanEvent<'_>),
) -> Result<(), ScanError> {
    let mut next_rx = 0;
    let mut start = clock()?.wrapping_add(SLOT_LEAD_TICKS) & CLOCK_MASK;
    for window in 0..u32::from(windows.get()) {
        wait_to_submit(start)?;
        let slot = window & 15;
        let words = scan
            .scheduler_slot(start, 0)
            .ok_or(ScanError::InvalidWindow)?;
        // SAFETY: The prior event completed. This scheduler slot is in 0..16.
        unsafe { hardware::submit_slot(slot, &words) };
        report(ScanEvent::Submitted);
        wait_window(slot, start, buffers, &mut next_rx, report)?;
        report(ScanEvent::Completed);
        start = start.wrapping_add(INTERVAL_TICKS) & CLOCK_MASK;
    }
    Ok(())
}

fn clock() -> Result<u32, ScanError> {
    // SAFETY: This foreground exclusively owns the initialized scheduler.
    unsafe { hardware::clock() }.ok_or(ScanError::Clock)
}

fn wait_to_submit(start: u32) -> Result<(), ScanError> {
    for _ in 0..300_000 {
        let ahead = start.wrapping_sub(clock()?) & CLOCK_MASK;
        if !(2..HALF_CLOCK).contains(&ahead) {
            return Err(ScanError::Late);
        }
        if ahead <= SLOT_LEAD_TICKS {
            return Ok(());
        }
    }
    Err(ScanError::Timeout)
}

fn wait_window(
    slot: u32,
    start: u32,
    buffers: &[u16; RX_COUNT],
    next_rx: &mut usize,
    report: &mut impl FnMut(ScanEvent<'_>),
) -> Result<(), ScanError> {
    for _ in 0..600_000 {
        drain_rx(buffers, next_rx, report)?;
        // SAFETY: No IRQ or other owner acknowledges the scan scheduler.
        if let Some(error) = unsafe { hardware::scheduler_fault() } {
            report(ScanEvent::Fault(error));
            return Err(ScanError::Fault);
        }
        // SAFETY: This foreground owns the submitted scheduler slot.
        if let Some(status) = unsafe { hardware::take_event_end() }
            && status & 2 != 0
            && status_slot(status) == slot
        {
            let address = PACKET_RAM + slot as usize * SLOT_STRIDE;
            // SAFETY: The scheduler returned ownership of this aligned record.
            let flags = unsafe { hardware::packet_halfword(address) };
            report(ScanEvent::End { status, flags });
            drain_rx(buffers, next_rx, report)?;
            return if slot_complete(flags) {
                Ok(())
            } else {
                Err(ScanError::SlotIncomplete)
            };
        }
        let elapsed = clock()?.wrapping_sub(start) & CLOCK_MASK;
        if (EVENT_TIMEOUT_TICKS..HALF_CLOCK).contains(&elapsed) {
            break;
        }
    }
    Err(ScanError::Timeout)
}

fn drain_rx(
    buffers: &[u16; RX_COUNT],
    next: &mut usize,
    report: &mut impl FnMut(ScanEvent<'_>),
) -> Result<(), ScanError> {
    for _ in 0..RX_COUNT {
        let record = rx_descriptor_address(*next);
        // SAFETY: Reading the aligned ownership word is allowed while RX is active.
        let owner = unsafe { hardware::packet_halfword(record) };
        if owner & RX_READY == 0 {
            break;
        }
        fence(Ordering::Acquire);
        // SAFETY: RX_READY grants the CPU this initialized ring record until release.
        let (buffer, header, status, link) = unsafe {
            (
                hardware::packet_halfword(record + RX_PAYLOAD),
                hardware::packet_halfword(record + RX_HEADER),
                hardware::packet_halfword(record + RX_STATUS),
                rx_link_id(hardware::packet_halfword(record + RX_FINE_AND_LINK)),
            )
        };
        if buffer != buffers[*next] {
            return Err(ScanError::RxDescriptor);
        }
        let mut payload = [0; 37];
        let length = usize::from(header >> 8);
        if let Some(bytes) = payload.get_mut(..length) {
            for (offset, byte) in bytes.iter_mut().enumerate() {
                // SAFETY: The verified private buffer has space for the bounded legacy payload.
                *byte = unsafe { hardware::packet_byte(PACKET_RAM + usize::from(buffer) + offset) };
            }
        }
        fence(Ordering::Release);
        // SAFETY: RX_READY still grants CPU ownership of this aligned word.
        unsafe { hardware::set_packet_halfword(record, owner & !RX_READY) };
        *next = (*next + 1) % RX_COUNT;
        report(ScanEvent::Packet(payload.get(..length).and_then(|bytes| {
            received_legacy(status, link, header, bytes)
        })));
    }
    Ok(())
}

/// Check an advertising payload for a complete or incomplete UUID128 list
/// containing the test service. Reject a truncated or misaligned field.
///
/// Each UUID uses Bluetooth little-endian byte order.
#[must_use]
pub fn advertises_uuid128(mut data: &[u8], service: &[u8; 16]) -> bool {
    while let Some((&length, remaining)) = data.split_first() {
        let Some((field, next)) = remaining.split_at_checked(usize::from(length)) else {
            return false;
        };
        let Some((&kind, value)) = field.split_first() else {
            return false;
        };
        let (uuids, trailing) = value.as_chunks::<16>();
        if matches!(kind, 0x06 | 0x07) && trailing.is_empty() && uuids.contains(service) {
            return true;
        }
        data = next;
    }
    false
}
