//! Foreground-driven ACL transport for the verified legacy Central scheduler.

use super::{
    CentralTiming, Diagnostics, EVENT_TIMEOUT_TICKS, HALF_CLOCK, LEAD_TICKS, Receiver, clock,
    radio::{self, LegacyDataTx},
};
use crate::radio::{
    CLOCK_MASK, PACKET_RAM, SLOT_STRIDE,
    connection::{CentralDataLink, CentralSchedule, CentralScheduleAction},
    records::{
        CONNECTION_CONTROL, LINK_EVENT_COUNTER, LINK_HOP, RX_COUNT, SCAN_TX_OFFSET, TX_OFFSET,
        slot_complete, status_slot,
    },
};
use core::sync::atomic::{Ordering, fence};

const CONTROL: usize = PACKET_RAM + CONNECTION_CONTROL as usize;
const DATA_LINK_ID: u16 = 1;
const RX_REPEATED: u16 = 0x0040;
const RX_ERRORS: u16 = 0x007f & !RX_REPEATED;

/// Activity observed while returning a connection event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkReceive<'a> {
    /// The first valid peer PDU confirmed synchronization.
    Connected,
    /// A previously committed transmit token was acknowledged by the peer.
    Acknowledged(u32),
    /// A new nonempty payload and its LLID.
    Received(LinkFrame<'a>),
}

/// Borrowed packet for immediate dispatch to the HCI adapter.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct LinkFrame<'a> {
    /// The received LLID. SN, NESN and retransmissions remain hardware-owned.
    pub kind: u8,
    /// The bytes following the link-layer header.
    pub bytes: &'a [u8],
}

impl core::fmt::Debug for LinkFrame<'_> {
    fn fmt(&self, format: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        format
            .debug_struct("LinkFrame")
            .field("kind", &self.kind)
            .field("length", &self.bytes.len())
            .finish()
    }
}

/// Effect of one foreground poll.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkProgress {
    /// Waiting for a deadline or a submitted event.
    Pending,
    /// A missed slot was retired without transmitting.
    Skipped,
    /// The baseband returned the requested slot.
    Completed,
}

/// Exclusive short-packet link opened by [super::open_link].
///
/// The scheduler belongs to this session until the caller stops it. On error
/// stop polling, drop the session, and reset the scheduler before reusing it.
pub struct LinkSession<'a, D: Diagnostics> {
    receiver: Receiver,
    schedule: CentralSchedule,
    slot: u32,
    pending: Option<PendingSlot>,
    tx: Option<(u32, LegacyDataTx)>,
    diag: &'a D,
}

struct PendingSlot {
    start: u32,
    counter: u16,
}

impl<D: Diagnostics> core::fmt::Debug for LinkSession<'_, D> {
    fn fmt(&self, format: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        format
            .debug_struct("LinkSession")
            .field("slot", &self.slot)
            .field("pending", &self.pending.is_some())
            .field("tx_in_flight", &self.tx.is_some())
            .finish_non_exhaustive()
    }
}

impl<'a, D: Diagnostics> LinkSession<'a, D> {
    pub(super) fn install(
        link: CentralDataLink,
        receiver: Receiver,
        slot: u32,
        diag: &'a D,
    ) -> Self {
        let records = link.initial_records();
        // SAFETY: The initiator slot has returned. The exclusive caller still owns
        // the connection control record and both free-list descriptors.
        unsafe {
            radio::write_record(PACKET_RAM + usize::from(TX_OFFSET), &records.tx[0]);
            radio::write_record(PACKET_RAM + usize::from(SCAN_TX_OFFSET), &records.tx[1]);
            radio::write_record(CONTROL, &records.control);
        }
        Self {
            receiver,
            schedule: CentralSchedule::new(link),
            slot,
            pending: None,
            tx: None,
            diag,
        }
    }

    /// Whether the peer has synchronized with a verified packet.
    #[must_use]
    pub const fn connected(&self) -> bool {
        self.schedule.connected()
    }

    /// Sample the idle time before this live link needs foreground service.
    /// Zero while synchronization is pending, during a submitted event, or
    /// when the native clock is unavailable.
    #[must_use]
    pub fn work_window_us(&self) -> u32 {
        if self.pending.is_some() || !self.connected() {
            return 0;
        }
        clock().map_or(0, |now| self.schedule.work_window_us(now, LEAD_TICKS))
    }

    /// Commit one complete, nonempty 1M PDU when the scheduler is idle.
    /// Returns false without writing if a slot or TX token is still outstanding.
    /// # Errors
    /// Reports an unsupported header, length or invalid TX head.
    pub fn try_transmit(&mut self, token: u32, header: u8, payload: &[u8]) -> Result<bool, u32> {
        if self.pending.is_some() || self.tx.is_some() || !self.schedule.connected() {
            return Ok(false);
        }
        // SAFETY: No slot or another token can own the shared TX pair.
        let tx = unsafe { LegacyDataTx::submit(header, payload) }.ok_or(31_u32)?;
        self.tx = Some((token, tx));
        self.diag.count(22);
        Ok(true)
    }

    /// Advance one submission or event completion without waiting for radio progress.
    /// Deliver TX acknowledgement before any data received in that same event.
    /// # Errors
    /// Reports invalid radio state, failure to synchronize, or link timeout.
    pub fn poll(
        &mut self,
        mut on_receive: impl FnMut(LinkReceive<'_>),
    ) -> Result<LinkProgress, u32> {
        if let Some(pending) = &self.pending {
            // SAFETY: This session owns all in-flight slots.
            if let Some(fault) = unsafe { radio::scheduler_fault() } {
                self.diag.store(8, fault);
                return Err(15);
            }
            // SAFETY: Only this owner consumes and acknowledges scheduler events.
            if let Some(status) = unsafe { radio::take_event_end() }
                && status & 2 != 0
                && status_slot(status) == self.slot
            {
                return self.complete(status, pending.counter, &mut on_receive);
            }
            if (EVENT_TIMEOUT_TICKS..HALF_CLOCK)
                .contains(&(clock()?.wrapping_sub(pending.start) & CLOCK_MASK))
            {
                return Err(4);
            }
            return Ok(LinkProgress::Pending);
        }

        let now = clock()?;
        match self.schedule.next(now, LEAD_TICKS) {
            CentralScheduleAction::Waiting => Ok(LinkProgress::Pending),
            CentralScheduleAction::Skipped => Ok(LinkProgress::Skipped),
            CentralScheduleAction::Expired => {
                if self.schedule.connected() {
                    Err(4)
                } else {
                    self.diag.central_timing(CentralTiming::Expired(now));
                    Err(26)
                }
            }
            CentralScheduleAction::Submit { event, restore_hop } => {
                // SAFETY: No event owns this connection context or the target slot.
                unsafe {
                    if restore_hop {
                        let hop = radio::packet_halfword(CONTROL + LINK_HOP);
                        radio::set_packet_halfword(
                            CONTROL + LINK_HOP,
                            (hop & !0x3f) | u16::from(event.unmapped_before_hop),
                        );
                    }
                    radio::set_packet_halfword(CONTROL + LINK_EVENT_COUNTER, event.counter);
                    radio::submit_slot(self.slot, &event.slot);
                }
                self.pending = Some(PendingSlot {
                    start: u32::from(event.slot[1]) | u32::from(event.slot[2]) << 16,
                    counter: event.counter,
                });
                if event.counter == 0 && !self.schedule.connected() {
                    self.diag.central_timing(CentralTiming::FirstSubmitted(now));
                }
                self.diag.count(4);
                Ok(LinkProgress::Pending)
            }
        }
    }

    fn complete(
        &mut self,
        status: u32,
        counter: u16,
        on_receive: &mut impl FnMut(LinkReceive<'_>),
    ) -> Result<LinkProgress, u32> {
        self.diag.store(7, status);
        fence(Ordering::Acquire);
        // SAFETY: The returned slot identifies this exclusive session's record.
        let flags =
            unsafe { radio::packet_halfword(PACKET_RAM + self.slot as usize * SLOT_STRIDE) };
        self.diag.store(10, u32::from(flags));
        if !slot_complete(flags) {
            return Err(5);
        }
        self.pending = None;
        self.slot = (self.slot + 1) & 15;
        if let Some((token, tx)) = &self.tx {
            // SAFETY: This is the same connection and its slot has returned.
            if unsafe { tx.acknowledged() } {
                self.diag.count(23);
                on_receive(LinkReceive::Acknowledged(*token));
                self.tx = None;
            }
        }

        for _ in 0..RX_COUNT {
            let Some(rx) = self.receiver.next()? else {
                break;
            };
            let kind = (rx.header & 3).to_le_bytes()[0];
            let len = usize::from(rx.header >> 8);
            if rx.link != DATA_LINK_ID
                || rx.phy != 0
                || rx.status & RX_ERRORS != 0
                || kind == 0
                || len > 27
            {
                self.diag.count(6);
                continue;
            }
            self.diag.count(5);
            if self.schedule.received(rx.coarse) {
                self.diag.store(14, u32::from(counter));
                self.diag
                    .central_timing(CentralTiming::Synchronized(rx.coarse));
                on_receive(LinkReceive::Connected);
            }
            if len != 0 && rx.status & RX_REPEATED == 0 {
                on_receive(LinkReceive::Received(LinkFrame {
                    kind,
                    bytes: &rx.payload[..len],
                }));
            }
        }
        self.schedule.completed();
        Ok(LinkProgress::Completed)
    }
}
