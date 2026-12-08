//! Legacy LE 1M Peripheral for the shared FR802x packet RAM scheduler.

use super::{self as radio, LegacyDataTx, receiver::Receiver};
use crate::radio::{
    CLOCK_MASK, PACKET_RAM, SLOT_STRIDE,
    connection::{ConnectionEvent, ConnectionRequest, ConnectionUpdate, PacketTime},
    records::{
        CONNECTION_CONTROL, CONTROL_OFFSET, ConnectableAdvertising, LINK_CHANNEL_MAP,
        LINK_EVENT_COUNTER, LINK_HOP, LINK_RX_LIMIT, LINK_RX_WINDOW, LINK_TX_LIMIT, RX_COUNT,
        SCAN_PAYLOAD_OFFSET, SCAN_TX_OFFSET, TX_OFFSET, TX_PAYLOAD_OFFSET, connectable_advertising,
        returned_tx_descriptor, slot_complete, status_slot,
    },
};
use core::sync::atomic::{Ordering, fence};

const CONTROL: usize = PACKET_RAM + CONNECTION_CONTROL as usize;
const LEAD: u32 = 12;
const HALF_CLOCK: u32 = CLOCK_MASK.div_ceil(2);
const WORK_GUARD_TICKS: u32 = 2;
const LINK_ID: u8 = 1;
const RX_REPEATED: u16 = 0x0040;
const RX_ERRORS: u16 = 0x007f & !RX_REPEATED;
// Initial DP qualification uses the same receive guard as the FR8029D Mac SRAM probe.
type Request = ConnectionRequest<true>;
type Update = ConnectionUpdate<true>;

/// A baseband observation delivered synchronously, before the RX bytes expire.
#[derive(Clone, Copy)]
pub enum Event<'frame> {
    /// The first valid data-channel packet confirmed a connection.
    Connected {
        /// Central address in BLE wire order.
        address: [u8; 6],
        /// The central used a random address.
        random: bool,
        /// Negotiated connection timing.
        parameters: Parameters,
    },
    /// The pending packet was acknowledged by the peer.
    Acknowledged(u32),
    /// A fresh, nonempty data-channel packet.
    Received {
        /// Link layer packet kind.
        kind: u8,
        /// Packet contents after the link header.
        bytes: &'frame [u8],
    },
    /// A timing update reached its instant and its event completed.
    Updated(Parameters),
    /// The established link missed its supervision deadline.
    Disconnected(u8),
}

impl core::fmt::Debug for Event<'_> {
    fn fmt(&self, format: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let label = match self {
            Self::Connected { .. } => "Connected",
            Self::Acknowledged(_) => "Acknowledged",
            Self::Received { .. } => "Received",
            Self::Updated(_) => "Updated",
            Self::Disconnected(_) => "Disconnected",
        };
        format.debug_struct(label).finish_non_exhaustive()
    }
}

/// Applied connection parameters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Parameters {
    /// Connection interval in 1.25 ms units.
    pub interval: u16,
    /// Maximum peripheral latency in events.
    pub latency: u16,
    /// Supervision timeout in 10 ms units.
    pub timeout: u16,
}

struct Advertising {
    address: [u8; 6],
    data: [u8; 31],
    scan_response: [u8; 31],
    data_len: u8,
    response_len: u8,
    interval: u32,
    records: ConnectableAdvertising,
}

impl Advertising {
    fn install(&self) -> Receiver {
        // SAFETY: No slot owns the advertising records before installation.
        unsafe {
            radio::write_record(
                PACKET_RAM + usize::from(CONTROL_OFFSET),
                &self.records.control,
            );
            radio::write_record(PACKET_RAM + usize::from(TX_OFFSET), &self.records.tx[0]);
            radio::write_record(
                PACKET_RAM + usize::from(SCAN_TX_OFFSET),
                &self.records.tx[1],
            );
            for (offset, bytes) in [
                (TX_PAYLOAD_OFFSET, &self.data[..usize::from(self.data_len)]),
                (
                    SCAN_PAYLOAD_OFFSET,
                    &self.scan_response[..usize::from(self.response_len)],
                ),
            ] {
                for (index, &byte) in bytes.iter().enumerate() {
                    radio::set_packet_byte(PACKET_RAM + usize::from(offset) + index, byte);
                }
            }
        }
        Receiver::install()
    }
}

struct Link {
    request: Request,
    event: ConnectionEvent,
    anchor: Option<PacketTime>,
    counter: u16,
    missed: u16,
    reacquiring: bool,
    next_timing: Option<Update>,
    next_map: Option<(u16, [u8; 5])>,
    timing_applied: bool,
    tx: Option<(u32, LegacyDataTx)>,
}

impl Link {
    fn new(request: Request, time: PacketTime) -> Self {
        let event = request.first_event(time);
        // SAFETY: The advertising slot returned. These are the same two TX
        // descriptors and the dedicated receive-first link control record.
        unsafe {
            radio::write_record(
                PACKET_RAM + usize::from(TX_OFFSET),
                &returned_tx_descriptor(SCAN_TX_OFFSET),
            );
            radio::write_record(
                PACKET_RAM + usize::from(SCAN_TX_OFFSET),
                &returned_tx_descriptor(TX_OFFSET),
            );
            radio::write_record(CONTROL, &request.control_words(LINK_ID, TX_OFFSET, event));
        }
        Self {
            request,
            event,
            anchor: None,
            counter: 0,
            missed: 0,
            reacquiring: false,
            next_timing: None,
            next_map: None,
            timing_applied: false,
            tx: None,
        }
    }

    const fn parameters(&self) -> Parameters {
        Parameters {
            interval: self.request.interval,
            latency: self.request.latency,
            timeout: self.request.supervision_timeout,
        }
    }

    fn expired(&self, now: u32) -> bool {
        self.anchor.map_or(self.counter >= 6, |anchor| {
            (u32::from(self.request.supervision_timeout) * 32..HALF_CLOCK)
                .contains(&elapsed(anchor.coarse, now))
        })
    }

    fn advance(&mut self, anchor: Option<PacketTime>) {
        self.counter = self.counter.wrapping_add(1);
        if let Some(anchor) = anchor {
            self.anchor = Some(anchor);
            self.missed = 0;
            self.reacquiring = false;
        } else {
            self.missed = self.missed.saturating_add(1);
        }
        self.event = match self.anchor {
            Some(anchor) if !self.reacquiring => self
                .request
                .event_after(anchor, self.missed.saturating_add(1)),
            _ => self.event.one_interval_later(self.request.interval),
        };
    }

    fn apply_timing(&mut self) -> Result<(), u32> {
        let Some(update) = self
            .next_timing
            .filter(|change| change.instant == self.counter)
        else {
            return Ok(());
        };
        let anchor = self.anchor.ok_or(24_u32)?;
        self.event = update.event_at(
            anchor,
            self.request.interval,
            self.missed.saturating_add(1),
            self.request.sca,
        );
        self.request.interval = update.interval;
        self.request.latency = update.latency;
        self.request.supervision_timeout = update.supervision_timeout;
        self.next_timing = None;
        self.reacquiring = true;
        self.timing_applied = true;
        // SAFETY: Called with no slot pending, before either executing or
        // skipping the event at the requested instant.
        unsafe {
            let limit = 2 * update.interval - 3;
            radio::set_packet_halfword(CONTROL + LINK_RX_LIMIT, limit);
            radio::set_packet_halfword(CONTROL + LINK_TX_LIMIT, limit);
        }
        Ok(())
    }

    fn apply_map(&mut self) {
        let Some((instant, map)) = self.next_map else {
            return;
        };
        if instant != self.counter {
            return;
        }
        // SAFETY: No submitted event owns the connection record.
        unsafe {
            for (index, bytes) in map[..4].as_chunks::<2>().0.iter().enumerate() {
                radio::set_packet_halfword(
                    CONTROL + LINK_CHANNEL_MAP + index * 2,
                    u16::from_le_bytes(*bytes),
                );
            }
            let last = CONTROL + LINK_CHANNEL_MAP + 4;
            radio::set_packet_halfword(
                last,
                (radio::packet_halfword(last) & !0x1f) | u16::from(map[4]),
            );
        }
        self.next_map = None;
    }

    fn skip(&mut self) {
        // SAFETY: The baseband cannot advance the CSA1 state in an unsubmitted slot.
        unsafe {
            let hop = radio::packet_halfword(CONTROL + LINK_HOP);
            let next = ((hop & 0x3f) + u16::from(self.request.hop)) % 37;
            radio::set_packet_halfword(CONTROL + LINK_HOP, (hop & !0x3f) | next);
        }
        self.advance(None);
    }

    fn received(
        &mut self,
        receiver: &mut Receiver,
        report: &mut impl FnMut(Event<'_>),
    ) -> Result<(), u32> {
        if core::mem::take(&mut self.timing_applied) {
            report(Event::Updated(self.parameters()));
        }
        if let Some((token, tx)) = &self.tx {
            // SAFETY: The slot and its TX descriptors have returned to this owner.
            if unsafe { tx.acknowledged() } {
                report(Event::Acknowledged(*token));
                self.tx = None;
            }
        }
        let mut anchor = None;
        let mut crc_time = None;
        for _ in 0..RX_COUNT {
            let Some(rx) = receiver.next()? else { break };
            if rx.link != u16::from(LINK_ID)
                || rx.phy != 0
                || rx.fine > PacketTime::FINE_AT_BOUNDARY
            {
                continue;
            }
            let time = PacketTime {
                coarse: rx.coarse,
                fine_countdown: rx.fine,
            };
            if rx.status & RX_ERRORS == 8 {
                crc_time.get_or_insert(time);
            }
            let kind = (rx.header & 3).to_le_bytes()[0];
            let len = usize::from(rx.header >> 8);
            if rx.status & RX_ERRORS != 0 || kind == 0 || len > 27 {
                continue;
            }
            if anchor.is_none() && self.anchor.is_none() {
                report(Event::Connected {
                    address: self.request.initiator,
                    random: self.request.initiator_random,
                    parameters: self.parameters(),
                });
            }
            anchor.get_or_insert_with(|| crc_time.unwrap_or(time).data_anchor());
            if len != 0 && rx.status & RX_REPEATED == 0 {
                report(Event::Received {
                    kind,
                    bytes: &rx.payload[..len],
                });
            }
        }
        self.advance(anchor);
        Ok(())
    }
}

struct Submitted {
    start: u32,
    duration: u16,
}

/// Exclusive owner of the legacy advertiser and a single peripheral link.
pub struct Peripheral {
    timing: u32,
    advertising: Option<Advertising>,
    receiver: Option<Receiver>,
    link: Option<Link>,
    pending: Option<Submitted>,
    slot: u32,
    next_advertising: u32,
    jitter: u32,
}

impl core::fmt::Debug for Peripheral {
    fn fmt(&self, format: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        format
            .debug_struct("Peripheral")
            .field("advertising", &self.advertising.is_some())
            .field("link", &self.link.is_some())
            .field("slot", &self.slot)
            .finish_non_exhaustive()
    }
}

impl Peripheral {
    /// Wrap an initialized scheduler using the timing word used at cold start.
    /// # Safety
    /// Hold sole ownership of the initialized RF controller and Packet RAM
    /// until this owner is stopped and dropped. IRQs may signal the owner
    /// without reading or acknowledging its completion.
    #[must_use]
    pub const unsafe fn new(timing: u32) -> Self {
        Self {
            timing,
            advertising: None,
            receiver: None,
            link: None,
            pending: None,
            slot: 0,
            next_advertising: 0,
            jitter: 1,
        }
    }

    /// Time from a fresh native-clock reading to the next slot's submission
    /// lead. Zero while a slot or timing transition is in flight.
    #[must_use]
    pub fn work_window_us(&self) -> u32 {
        let Some(link) = &self.link else {
            return 0;
        };
        if self.pending.is_some()
            || link.anchor.is_none()
            || link.reacquiring
            || link.missed != 0
            || link
                .next_timing
                .is_some_and(|update| update.instant == link.counter)
        {
            return 0;
        }
        let Ok(now) = clock() else {
            return 0;
        };
        if link.expired(now) {
            return 0;
        }
        work_budget_us(now, link.event.start.coarse, LEAD)
    }

    /// Sample idle time before the foreground must submit the next advertisement.
    /// A pending event or an accepted connection request reserves the scheduler
    /// until polling has completed the transition.
    #[must_use]
    pub fn advertising_work_window_us(&self) -> u32 {
        if self.advertising.is_none() || self.pending.is_some() || self.link.is_some() {
            return 0;
        }
        // Unlike a connection start time, this is already the submission deadline.
        clock().map_or(0, |now| work_budget_us(now, self.next_advertising, 0))
    }

    /// Set up connectable static random advertising on all primary channels.
    /// # Errors
    /// Rejects a busy controller or invalid address, cadence or payload length.
    pub fn advertise(
        &mut self,
        address: [u8; 6],
        data: &[u8],
        response: &[u8],
        interval: u16,
    ) -> Result<(), u32> {
        if self.advertising.is_some()
            || self.pending.is_some()
            || self.link.is_some()
            || !(32..=0x4000).contains(&interval)
            || address[5] >> 6 != 3
        {
            return Err(20);
        }
        let data_len = u8::try_from(data.len()).map_err(|_| 20_u32)?;
        let response_len = u8::try_from(response.len()).map_err(|_| 20_u32)?;
        let records = connectable_advertising(address, data_len, response_len).ok_or(20_u32)?;
        let mut advertising = Advertising {
            address,
            data: [0; 31],
            scan_response: [0; 31],
            data_len,
            response_len,
            interval: u32::from(interval) * 2,
            records,
        };
        advertising.data[..data.len()].copy_from_slice(data);
        advertising.scan_response[..response.len()].copy_from_slice(response);
        self.next_advertising = clock()?;
        // Vary the bounded advertising delay between units of the same build.
        self.jitter = u32::from_le_bytes([address[0], address[1], address[2], address[3]]);
        self.receiver = Some(advertising.install());
        self.advertising = Some(advertising);
        Ok(())
    }

    /// Stop and discard all descriptors before restarting or switching roles.
    /// # Errors
    /// Reports a hardware reset failure without reusing any packet RAM.
    pub fn stop(&mut self) -> Result<(), u32> {
        if self.advertising.is_some() || self.pending.is_some() || self.link.is_some() {
            // SAFETY: This owner still has exclusive access. Reset before dropping any
            // token or replacing records that the baseband might still own.
            unsafe {
                radio::reset_scheduler(self.timing)?;
            }
        }
        self.advertising = None;
        self.receiver = None;
        self.link = None;
        self.pending = None;
        self.slot = 0;
        Ok(())
    }

    /// Submit a short ACL or control PDU, preserving the buffer until an ACK.
    /// # Errors
    /// Reports an invalid TX descriptor or a packet outside the supported profile.
    pub fn transmit(&mut self, token: u32, header: u8, data: &[u8]) -> Result<bool, u32> {
        let Some(link) = self.link.as_mut() else {
            return Ok(false);
        };
        if self.pending.is_some() || link.tx.is_some() || link.anchor.is_none() {
            return Ok(false);
        }
        // SAFETY: No pending event or outstanding transmit token owns the descriptors.
        link.tx = Some((
            token,
            unsafe { LegacyDataTx::submit(header, data) }.ok_or(21_u32)?,
        ));
        Ok(true)
    }

    /// Stage the connection interval change for the indicated instant.
    /// # Errors
    /// Reports malformed, conflicting or late updates.
    pub fn connection_update(&mut self, bytes: &[u8]) -> Result<(), u32> {
        let link = self.link.as_mut().ok_or(21_u32)?;
        if link.next_timing.is_some() || link.anchor.is_none() {
            return Err(24);
        }
        let update = Update::decode(bytes, link.counter.wrapping_sub(1)).map_err(|_| 24_u32)?;
        if update.instant == link.counter && self.pending.is_some() {
            return Err(24);
        }
        link.next_timing = Some(update);
        Ok(())
    }

    /// Stage a new CSA1 channel map for the indicated instant.
    /// # Errors
    /// Reports malformed, conflicting or late updates.
    pub fn channel_map(&mut self, bytes: &[u8]) -> Result<(), u32> {
        let link = self.link.as_mut().ok_or(21_u32)?;
        let &[1, a, b, c, d, e, lo, hi] = bytes else {
            return Err(24);
        };
        let instant = u16::from_le_bytes([lo, hi]);
        let map = [a, b, c, d, e];
        if e & !0x1f != 0
            || map.iter().map(|byte| byte.count_ones()).sum::<u32>() < 2
            || instant.wrapping_sub(link.counter) >= 0x8000
            || link.next_map.is_some()
            || (instant == link.counter && self.pending.is_some())
        {
            return Err(24);
        }
        link.next_map = Some((instant, map));
        Ok(())
    }

    /// Advance the foreground scheduler without blocking for an RF event.
    /// # Errors
    /// Reports radio, access and malformed record errors. Call [Self::stop]
    /// before dropping the owner or attempting another role.
    pub fn poll(&mut self, mut report: impl FnMut(Event<'_>)) -> Result<(), u32> {
        if self.advertising.is_none() {
            return Ok(());
        }
        let now = clock()?;
        if let Some(pending) = &self.pending {
            // SAFETY: Only this foreground owner acknowledges returned slots.
            unsafe {
                if radio::scheduler_fault().is_some() {
                    return Err(15);
                }
                if let Some(status) = radio::take_event_end()
                    && status & 2 != 0
                    && status_slot(status) == self.slot
                {
                    fence(Ordering::Acquire);
                    if !slot_complete(radio::packet_halfword(
                        PACKET_RAM + self.slot as usize * SLOT_STRIDE,
                    )) {
                        return Err(5);
                    }
                    return self.complete(now, &mut report);
                }
            }
            let limit = if pending.duration & 0x8000 == 0 {
                160
            } else {
                (u32::from(pending.duration & 0x7fff) + 2).max(160)
            };
            if (limit..HALF_CLOCK).contains(&elapsed(pending.start, now)) {
                self.lost(&mut report)?;
            }
            return Ok(());
        }
        if self.link.as_ref().is_some_and(|link| link.expired(now)) {
            return self.lost(&mut report);
        }
        self.schedule(now)
    }

    fn complete(&mut self, now: u32, report: &mut impl FnMut(Event<'_>)) -> Result<(), u32> {
        self.pending = None;
        self.slot = (self.slot + 1) & 15;
        let receiver = self.receiver.as_mut().ok_or(21_u32)?;
        if let Some(link) = &mut self.link {
            link.received(receiver, report)?;
            if link.expired(now) {
                self.lost(report)?;
            }
        } else if let Some(advertising) = &self.advertising {
            for _ in 0..RX_COUNT {
                let Some(packet) = receiver.next()? else {
                    break;
                };
                if packet.link != 0
                    || packet.phy != 0
                    || packet.status & 0x003d != 0
                    || packet.fine > PacketTime::FINE_AT_BOUNDARY
                {
                    continue;
                }
                let Some(body) = packet.payload.first_chunk::<34>() else {
                    continue;
                };
                if let Ok(request) = Request::decode(packet.header, body, advertising.address)
                    && request.validate_link_parameters().is_ok()
                {
                    self.link = Some(Link::new(
                        request,
                        PacketTime {
                            coarse: packet.coarse,
                            fine_countdown: packet.fine,
                        },
                    ));
                    break;
                }
            }
        }
        Ok(())
    }

    fn lost(&mut self, report: &mut impl FnMut(Event<'_>)) -> Result<(), u32> {
        if self.link.as_ref().is_some_and(|link| link.anchor.is_some()) {
            self.stop()?;
            report(Event::Disconnected(0x08));
        } else {
            // Retain the advertising request when no HCI connection was emitted.
            // SAFETY: Reset the exclusively owned scheduler before changing its records.
            unsafe {
                radio::reset_scheduler(self.timing)?;
            }
            self.link = None;
            self.pending = None;
            self.slot = 0;
            self.next_advertising = clock()?;
            self.receiver = self.advertising.as_ref().map(Advertising::install);
        }
        Ok(())
    }

    fn schedule(&mut self, now: u32) -> Result<(), u32> {
        let words = if let Some(link) = &mut self.link {
            link.apply_timing()?;
            let ahead = elapsed(now, link.event.start.coarse);
            if ahead > LEAD && ahead < HALF_CLOCK {
                return Ok(());
            }
            link.apply_map();
            if !(2..=LEAD).contains(&ahead) {
                link.skip();
                return Ok(());
            }
            // SAFETY: No event owns the connection record between slots.
            unsafe {
                radio::set_packet_halfword(CONTROL + LINK_RX_WINDOW, link.event.receive_window);
                radio::set_packet_halfword(CONTROL + LINK_EVENT_COUNTER, link.counter);
            }
            link.event.slot_words(CONNECTION_CONTROL)
        } else if let Some(advertising) = &self.advertising {
            if elapsed(self.next_advertising, now) >= HALF_CLOCK {
                return Ok(());
            }
            let at = advance(now, LEAD);
            self.jitter = self
                .jitter
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223);
            self.next_advertising = advance(at, advertising.interval + ((self.jitter >> 24) % 33));
            advertising.records.slot(at)
        } else {
            return Ok(());
        };
        // SAFETY: No previous slot is pending, and all its referenced records are installed.
        unsafe { radio::submit_slot(self.slot, &words) };
        self.pending = Some(Submitted {
            start: u32::from(words[1]) | u32::from(words[2]) << 16,
            duration: words[5],
        });
        Ok(())
    }
}

fn clock() -> Result<u32, u32> {
    // SAFETY: Only the active foreground receiver may latch the scheduler clock.
    unsafe { radio::clock() }.ok_or(3)
}

const fn advance(clock: u32, ticks: u32) -> u32 {
    clock.wrapping_add(ticks) & CLOCK_MASK
}

const fn elapsed(start: u32, now: u32) -> u32 {
    now.wrapping_sub(start) & CLOCK_MASK
}

const fn work_budget_us(now: u32, target: u32, lead: u32) -> u32 {
    let ahead = elapsed(now, target);
    if ahead >= HALF_CLOCK {
        return 0;
    }
    // A tick is 312.5 us. Round down and reserve time for native-clock phase
    // and the next foreground pass.
    ahead
        .saturating_sub(lead + WORK_GUARD_TICKS)
        .saturating_mul(312)
}
