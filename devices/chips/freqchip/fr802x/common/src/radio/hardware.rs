//! Register access for the FR802x modem and baseband.

use super::{CLOCK_MASK, IRQ_EVENT_END, IRQ_STATUS, PACKET_RAM, SLOT_STRIDE, phy_control_word};
use core::{
    ptr::{read_volatile, write_volatile},
    sync::atomic::{Ordering, fence},
};

#[cfg(any(feature = "radio-initiator", feature = "radio-peripheral"))]
use super::records::{
    CONNECTION_CONTROL, LINK_TX_HEAD, SCAN_TX_OFFSET, TX_DONE, TX_HEADER, TX_LINK_MASK, TX_OFFSET,
    TX_PAYLOAD, TX_PAYLOAD_OFFSET,
};

#[path = "cold.rs"]
mod cold;

#[cfg(feature = "radio-initiator")]
pub mod central_probe;
#[cfg(feature = "radio-scan")]
pub mod passive_probe;

#[cfg(feature = "radio-peripheral")]
pub mod peripheral;
#[cfg(any(feature = "radio-initiator", feature = "radio-peripheral"))]
mod receiver;

const BASEBAND: usize = 0x4000_0000;
const IRQ_ACK: usize = BASEBAND + 0x20;
const EVENT_STATUS: usize = BASEBAND + 0x24;
const RX_QUEUE: usize = BASEBAND + 0x28;
const CLOCK: usize = BASEBAND + 0x100;
const CLOCK_FINE: usize = BASEBAND + 0x104;
const SUBMIT: usize = BASEBAND + 0x110;
const CLOCK_LATCH: u32 = 1 << 31;

fn read32(address: usize) -> u32 {
    // SAFETY: Private callers use aligned registers or owned packet RAM.
    unsafe { read_volatile(address as *const u32) }
}

fn write32(address: usize, value: u32) {
    // SAFETY: Private callers use aligned writable chip registers.
    unsafe { write_volatile(address as *mut u32, value) };
}

fn read8(address: usize) -> u8 {
    // SAFETY: Private callers use byte-addressable chip registers or packet RAM.
    unsafe { read_volatile(address as *const u8) }
}

fn write8(address: usize, value: u8) {
    // SAFETY: Private callers use byte-addressable chip registers or packet RAM.
    unsafe { write_volatile(address as *mut u8, value) };
}

/// Apply the single-reference v2 modem profile to an exclusively owned radio.
/// `CHECK_PA` rejects the alternate CMOS PA before applying the factory power table.
///
/// # Safety
/// The caller owns the radio clocks, modem, packet RAM and baseband and has
/// qualified the board's analog supply configuration, clock and event timing.
/// All descriptors and outstanding events become invalid.
///
/// # Errors
/// 14 indicates a clock or revision mismatch, 16 a stuck controller reset,
/// and 17 an unsupported PA mode.
pub unsafe fn start_calibrated<const CHECK_PA: bool>(
    trim: &super::trim::RadioTrim,
    event_timing: u32,
) -> Result<(), u32> {
    cold::start::<CHECK_PA>(trim, event_timing)
}

/// Reset an exclusively owned v0x19491001 scheduler after RF calibration.
///
/// # Safety
/// The caller owns the initialized radio, has qualified the event timing
/// for this board and discards all installed descriptors.
/// # Errors
/// Returns 16 if the hardware reset times out.
pub unsafe fn reset_scheduler(event_timing: u32) -> Result<(), u32> {
    cold::configure_baseband(event_timing)
}

/// Latch the scheduler's coarse clock.
///
/// # Safety
///
/// Only call from the foreground that owns the baseband registers.
#[inline]
pub unsafe fn clock() -> Option<u32> {
    write32(CLOCK, read32(CLOCK) | CLOCK_LATCH);
    for _ in 0..1024 {
        let time = read32(CLOCK);
        if time & CLOCK_LATCH == 0 {
            return Some(time & CLOCK_MASK);
        }
    }
    None
}

/// Read the latched coarse clock and its fine countdown.
///
/// # Safety
///
/// Only the baseband owner may latch and read the FR802x clock.
#[inline]
pub unsafe fn clock_snapshot() -> Option<(u32, u16)> {
    // SAFETY: The caller owns the same scheduler clock registers.
    let coarse = unsafe { clock() }?;
    let fine = (read32(CLOCK_FINE) as u16) & 0x03ff;
    Some((coarse, fine))
}

/// Observe the completion flag without acknowledging it.
///
/// # Safety
///
/// Call only with access to an initialized FR802x baseband.
#[inline]
pub unsafe fn event_end_pending() -> bool {
    read32(IRQ_STATUS) & IRQ_EVENT_END != 0
}

/// Get the last scheduler slot selected by the submit register.
///
/// # Safety
///
/// The caller has exclusive access to the FR802x scheduler.
#[inline]
pub unsafe fn pending_slot() -> u32 {
    read32(SUBMIT)
}

/// Clear the previous scheduler's completion interrupt.
///
/// # Safety
///
/// The caller owns the event and has consumed or discarded its completion.
#[inline]
pub unsafe fn clear_completed_event() {
    write32(IRQ_ACK, IRQ_EVENT_END);
}

/// Read and acknowledge a pending scheduler completion.
///
/// # Safety
///
/// Call only from the event owner. The IRQ handler must leave acknowledgement
/// to this owner.
#[inline]
pub unsafe fn take_event_end() -> Option<u32> {
    if read32(IRQ_STATUS) & IRQ_EVENT_END == 0 {
        return None;
    }
    let status = read32(EVENT_STATUS);
    write32(IRQ_ACK, IRQ_EVENT_END);
    Some(status)
}

/// Read the scheduler error word when it reports a fault.
///
/// # Safety
///
/// The caller owns the baseband register bank.
#[inline]
pub unsafe fn scheduler_fault() -> Option<u32> {
    (read32(BASEBAND + 0x10) & (1 << 16) != 0).then(|| read32(BASEBAND + 0x60))
}

/// Set the receive queue to a packet RAM descriptor list.
///
/// # Safety
///
/// The scheduler must be idle. The first descriptor and all queue links
/// must refer to initialized, aligned records in packet RAM.
#[inline]
pub unsafe fn set_rx_queue(offset: u16) {
    write32(RX_QUEUE + 4, 0);
    write32(RX_QUEUE, u32::from(offset / 4));
}

/// Write an aligned sequence of halfwords into packet RAM.
///
/// # Safety
///
/// The entire record must fit in the caller-owned part of packet RAM.
#[inline]
pub unsafe fn write_record(base: usize, words: &[u16]) {
    for (i, &word) in words.iter().enumerate() {
        // SAFETY: The address calculation stays within the validated record.
        unsafe { write_volatile((base as *mut u16).add(i), word) };
    }
}

/// Publish an already initialized event slot to the scheduler.
///
/// # Safety
///
/// Slot must be in 0..16 and exclusively owned by the caller until submitted.
#[inline]
pub unsafe fn arm_slot(slot: u32) {
    fence(Ordering::Release);
    write32(SUBMIT, 0x8000_0000 | slot);
}

/// Write and publish an event slot to the scheduler.
///
/// # Safety
///
/// Slot must be in 0..16 and exclusively owned by the caller until submitted.
#[inline]
pub unsafe fn submit_slot(slot: u32, words: &[u16; 8]) {
    // SAFETY: The caller owns this scheduler record before publishing it.
    unsafe {
        write_record(PACKET_RAM + slot as usize * SLOT_STRIDE, words);
        arm_slot(slot);
    }
}

/// Read an owned packet RAM byte.
///
/// # Safety
///
/// The address must be in the CPU-owned packet RAM record.
#[inline]
pub unsafe fn packet_byte(address: usize) -> u8 {
    read8(address)
}

/// Write an owned packet RAM byte.
///
/// # Safety
///
/// The address must be in the CPU-owned packet RAM record.
#[inline]
pub unsafe fn set_packet_byte(address: usize, value: u8) {
    write8(address, value);
}

/// Read an owned, aligned packet RAM halfword.
///
/// # Safety
///
/// The address must be aligned and the halfword must be in an owned record.
#[inline]
pub unsafe fn packet_halfword(address: usize) -> u16 {
    // SAFETY: The caller validates alignment and ownership.
    unsafe { read_volatile(address as *const u16) }
}

/// Write an owned, aligned packet RAM halfword.
///
/// # Safety
///
/// The address must be aligned and the halfword must be in an owned record.
#[inline]
pub unsafe fn set_packet_halfword(address: usize, value: u16) {
    // SAFETY: The caller validates alignment and ownership.
    unsafe { write_volatile(address as *mut u16, value) };
}

/// Read an owned, aligned packet RAM word.
///
/// # Safety
///
/// The address must be aligned and the word must be in an owned record.
#[inline]
pub unsafe fn packet_word(address: usize) -> u32 {
    read32(address)
}

/// Apply the selected PHY rates to an installed connection record.
///
/// # Safety
///
/// The caller must own the control record in packet RAM at the supplied
/// offset. Apply the change at its connection instant before submitting a slot.
#[inline]
pub unsafe fn set_phy(control: u16, rates: u8) {
    let address = PACKET_RAM + usize::from(control) + 6;
    // SAFETY: This is the aligned rate word of the caller's connection record.
    unsafe { set_packet_halfword(address, phy_control_word(packet_halfword(address), rates)) };
}

/// One published, unencrypted short packet in the fixed connection TX pair.
#[cfg(any(feature = "radio-initiator", feature = "radio-peripheral"))]
pub struct LegacyDataTx {
    descriptor_offset: u16,
}

#[cfg(any(feature = "radio-initiator", feature = "radio-peripheral"))]
impl core::fmt::Debug for LegacyDataTx {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LegacyDataTx").finish_non_exhaustive()
    }
}

#[cfg(any(feature = "radio-initiator", feature = "radio-peripheral"))]
impl LegacyDataTx {
    /// Publish one nonempty packet of up to 27 bytes in the installed TX pair.
    ///
    /// Returns `None` if the link header or descriptor is invalid or the
    /// descriptor is still owned by the baseband.
    ///
    /// # Safety
    /// The caller owns the idle fixed connection context and its TX pair.
    /// The descriptors share one payload buffer. The caller must retain
    /// exclusive ownership and cannot reuse it before acknowledgement or
    /// a completed scheduler reset, even if another TX head is available.
    pub unsafe fn submit(header: u8, payload: &[u8]) -> Option<Self> {
        let length = u8::try_from(payload.len()).ok()?;
        // SN and NESN belong to the baseband. Only the LLID and MD are supplied.
        if !(1..=27).contains(&length) || header & !0x13 != 0 || header & 3 == 0 {
            return None;
        }
        let head = PACKET_RAM + usize::from(CONNECTION_CONTROL) + LINK_TX_HEAD;
        // SAFETY: The caller owns the installed link's head field.
        let descriptor_offset = (unsafe { packet_halfword(head) } & TX_LINK_MASK) * 4;
        if !matches!(descriptor_offset, TX_OFFSET | SCAN_TX_OFFSET) {
            return None;
        }
        let descriptor = PACKET_RAM + usize::from(descriptor_offset);
        // SAFETY: The head identifies one of the two known aligned descriptors.
        let next = unsafe { packet_halfword(descriptor) };
        if next & TX_DONE == 0 {
            return None;
        }

        // SAFETY: The caller owns the idle TX pair and its bounded shared buffer.
        unsafe {
            for (index, &byte) in payload.iter().enumerate() {
                set_packet_byte(PACKET_RAM + usize::from(TX_PAYLOAD_OFFSET) + index, byte);
            }
            set_packet_halfword(descriptor + TX_HEADER, u16::from_le_bytes([header, length]));
            set_packet_halfword(descriptor + TX_PAYLOAD, TX_PAYLOAD_OFFSET);
            fence(Ordering::Release);
            set_packet_halfword(descriptor, next & !TX_DONE);
        }
        Some(Self { descriptor_offset })
    }

    /// Check the descriptor return after a matching connection event.
    ///
    /// # Safety
    /// Only the original baseband owner can observe this token, after the slot
    /// has completed. The slot must belong to the same link and scheduler run.
    /// A reset or reinitialization invalidates the token.
    #[must_use]
    pub unsafe fn acknowledged(&self) -> bool {
        // SAFETY: This token identifies an aligned descriptor in the owned TX pair.
        let word = unsafe { packet_halfword(PACKET_RAM + usize::from(self.descriptor_offset)) };
        word & TX_DONE != 0
    }
}
