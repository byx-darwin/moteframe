//! Fixed-anchor scheduling for the first short-packet LE 1M Central link.

use core::fmt;

use crate::radio::records::{
    CONNECTION_CONTROL, LinkControl, SCAN_TX_OFFSET, TX_OFFSET, central_connection_slot,
    returned_tx_descriptor,
};

use super::{
    CLOCK_MASK, ConnectError, ConnectionRequest, EVENT_BASE_HALF_US, HALF_US_PER_CONN_UNIT,
    PacketTime,
};

const LINK_ID: u8 = 1;
const DATA_CHANNELS: u32 = 37;
const FIRST_DATA_EVENTS: u32 = 8;
const HALF_CLOCK: u32 = CLOCK_MASK.div_ceil(2);
// The short 1M reservation is an even number of half-microseconds.
const EVENT_DURATION_US: u16 = 966;
const _: () = assert!(EVENT_BASE_HALF_US == 2 * EVENT_DURATION_US as i64);

/// Validated, transmit-first link configuration and its fixed native anchor.
#[derive(Clone, Copy)]
pub struct CentralDataLink {
    first_anchor: PacketTime,
    interval: u16,
    supervision_timeout: u16,
    control: LinkControl,
}

impl fmt::Debug for CentralDataLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CentralDataLink")
            .field("interval", &self.interval)
            .finish_non_exhaustive()
    }
}

/// Initial packet RAM for the single data link.
pub struct CentralLinkRecords {
    /// Link control words for the dedicated connection control offset.
    pub control: [u16; 74],
    /// Returned TX descriptors at `TX_OFFSET` and `SCAN_TX_OFFSET`, respectively.
    pub tx: [[u16; 8]; 2],
}

impl fmt::Debug for CentralLinkRecords {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CentralLinkRecords").finish_non_exhaustive()
    }
}

/// One transmit-first event on the fixed connection interval.
pub struct CentralDataEvent {
    /// Link-layer event counter, modulo 65,536.
    pub counter: u16,
    /// CSA1 channel state before this event's hop. Restore it if earlier
    /// events were skipped without the baseband advancing its channel.
    pub unmapped_before_hop: u8,
    /// Scheduler slot for this event.
    pub slot: [u16; 8],
}

impl fmt::Debug for CentralDataEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CentralDataEvent")
            .field("counter", &self.counter)
            .finish_non_exhaustive()
    }
}

impl<const WIDE: bool> ConnectionRequest<WIDE> {
    /// Set up the data link after confirming the matching initiator TX.
    ///
    /// Pass the actual end of transmission and the timing used on the air.
    /// Start the next slot only after the initiator released the shared TX RAM.
    /// A valid response from the peer is a separate link-establishment check.
    ///
    /// # Errors
    /// Returns the validation error for invalid timing, access address, channel
    /// plan, CRC or central clock accuracy.
    pub fn central_data_link(
        self,
        tx_end: PacketTime,
        effective_window_offset: u16,
        phase_half_us: u16,
    ) -> Result<CentralDataLink, ConnectError> {
        let first_anchor =
            self.first_central_anchor(tx_end, effective_window_offset, phase_half_us)?;
        self.central_link_at(first_anchor)
    }

    /// Set up the link at the coarse anchor returned by the hardware initiator.
    ///
    /// Use the anchor from `DirectInitiator::completed_anchor` for this same
    /// legacy attempt. The phase-zero ROM calendar starts at the tick boundary.
    ///
    /// # Errors
    /// Returns the validation error for invalid link parameters or a request
    /// outside the verified two-unit, zero-template-offset profile.
    pub fn central_data_link_on_calendar(
        self,
        coarse: u32,
    ) -> Result<CentralDataLink, ConnectError> {
        if self.window_size != 2 || self.window_offset != 0 {
            return Err(ConnectError::Window);
        }
        super::validate_timing(
            self.window_size,
            0,
            self.interval,
            self.latency,
            self.supervision_timeout,
        )?;
        self.central_link_at(PacketTime {
            coarse: coarse & super::CLOCK_MASK,
            fine_countdown: PacketTime::FINE_AT_BOUNDARY,
        })
    }

    fn central_link_at(self, first_anchor: PacketTime) -> Result<CentralDataLink, ConnectError> {
        self.validate_link_parameters()?;
        Ok(CentralDataLink {
            first_anchor,
            interval: self.interval,
            supervision_timeout: self.supervision_timeout,
            control: LinkControl {
                access_address: self.access_address,
                crc_init: self.crc_init,
                channel_map: self.channel_map,
                hop: self.hop,
                // Reserve four coarse ticks for programming and two more
                // for turnaround, as in the short peripheral profile.
                event_limit: self.interval * 2 - 3,
                receive_window: 0,
                link_id: LINK_ID,
                tx_offset: TX_OFFSET,
            },
        })
    }
}

impl CentralDataLink {
    /// Reset the link control and free-list pair after the initiator has stopped.
    #[must_use]
    pub fn initial_records(self) -> CentralLinkRecords {
        CentralLinkRecords {
            control: self.control.encode_central(),
            tx: [
                returned_tx_descriptor(SCAN_TX_OFFSET),
                returned_tx_descriptor(TX_OFFSET),
            ],
        }
    }

    /// Encode an event by its elapsed interval count, starting at zero.
    ///
    /// Count all elapsed intervals across Link Layer counter wrap. The caller
    /// owns the radio, enforces supervision and schedules before the deadline.
    #[must_use]
    pub fn event(self, intervals: u32) -> CentralDataEvent {
        let elapsed = i64::from(self.interval) * i64::from(intervals) * HALF_US_PER_CONN_UNIT;
        let anchor = self.first_anchor.shift_half_us(elapsed);
        let [counter_lo, counter_hi, ..] = intervals.to_le_bytes();
        let channel = (intervals % DATA_CHANNELS) * u32::from(self.control.hop) % DATA_CHANNELS;
        CentralDataEvent {
            counter: u16::from_le_bytes([counter_lo, counter_hi]),
            unmapped_before_hop: channel.to_le_bytes()[0],
            slot: central_connection_slot(
                anchor.coarse,
                anchor.fine_countdown,
                CONNECTION_CONTROL,
                EVENT_DURATION_US,
            ),
        }
    }
}

/// Foreground action for the next native connection event.
#[derive(Debug)]
pub enum CentralScheduleAction {
    /// The event is still outside the submission window.
    Waiting,
    /// This interval was skipped. Re-evaluate on the next foreground pass.
    Skipped,
    /// Synchronization or link supervision expired.
    Expired,
    /// Publish this slot and wait for the corresponding hardware completion.
    Submit {
        /// The next connection event.
        event: CentralDataEvent,
        /// Restore the pre-hop channel because one or more slots were skipped.
        restore_hop: bool,
    },
}

/// Tracks the fixed Central calendar independently of a board's wake mechanism.
#[derive(Debug)]
pub struct CentralSchedule {
    link: CentralDataLink,
    intervals: u32,
    last_rx: Option<u32>,
    restore_hop: bool,
}

impl CentralSchedule {
    /// Begin at event zero with no proven reception from the peer.
    #[must_use]
    pub const fn new(link: CentralDataLink) -> Self {
        Self {
            link,
            intervals: 0,
            last_rx: None,
            restore_hop: false,
        }
    }

    /// Whether a valid packet has proved that the peer joined the connection.
    #[must_use]
    pub const fn connected(&self) -> bool {
        self.last_rx.is_some()
    }

    /// Report a valid packet timestamp, returning true for the first reception.
    /// Repeated valid packets also extend supervision.
    pub const fn received(&mut self, coarse: u32) -> bool {
        let first = self.last_rx.is_none();
        self.last_rx = Some(coarse & CLOCK_MASK);
        first
    }

    /// The next nominal start in native 312.5 µs clock ticks.
    #[must_use]
    pub fn next_start(&self) -> u32 {
        slot_start(&self.link.event(self.intervals))
    }

    /// Conservative synchronous time before the next submission or supervision
    /// deadline. The caller must verify that no slot is in flight and supply
    /// the same submission lead used by [Self::next].
    #[must_use]
    pub fn work_window_us(&self, now: u32, lead_ticks: u32) -> u32 {
        let Some(last_rx) = self.last_rx else {
            return 0;
        };
        let ahead = self.next_start().wrapping_sub(now) & CLOCK_MASK;
        let elapsed = now.wrapping_sub(last_rx) & CLOCK_MASK;
        if self.restore_hop || ahead >= HALF_CLOCK || elapsed >= HALF_CLOCK {
            return 0;
        }
        let supervision = u32::from(self.link.supervision_timeout) * 32;
        // Leave two coarse ticks for unobserved phase and returning to service.
        ahead
            .saturating_sub(lead_ticks)
            .min(supervision.saturating_sub(elapsed))
            .saturating_sub(2)
            .saturating_mul(312)
    }

    /// Check whether it is time to submit. Call only with no pending event.
    /// Once submitted, call [Self::completed] after the matching slot returns.
    pub fn next(&mut self, now: u32, lead_ticks: u32) -> CentralScheduleAction {
        let timed_out = self.last_rx.is_some_and(|rx| {
            (u32::from(self.link.supervision_timeout) * 32..HALF_CLOCK)
                .contains(&(now.wrapping_sub(rx) & CLOCK_MASK))
        });
        if timed_out || (!self.connected() && self.intervals >= FIRST_DATA_EVENTS) {
            return CentralScheduleAction::Expired;
        }

        let event = self.link.event(self.intervals);
        let ahead = slot_start(&event).wrapping_sub(now) & CLOCK_MASK;
        if !(2..HALF_CLOCK).contains(&ahead) {
            // Keep the same acquisition calendar when even E0 was too late.
            // FIRST_DATA_EVENTS bounds retries until the peer proves sync.
            self.completed();
            self.restore_hop = true;
            return CentralScheduleAction::Skipped;
        }
        if ahead > lead_ticks {
            return CentralScheduleAction::Waiting;
        }
        CentralScheduleAction::Submit {
            event,
            restore_hop: core::mem::take(&mut self.restore_hop),
        }
    }

    /// Advance after a submitted event's records return to the CPU.
    pub const fn completed(&mut self) {
        self.intervals = self.intervals.wrapping_add(1);
    }
}

fn slot_start(event: &CentralDataEvent) -> u32 {
    u32::from(event.slot[1]) | u32::from(event.slot[2]) << 16
}
