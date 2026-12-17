//! LE 1M Central scheduling on the same baseband used by the board advertiser.

use super::{
    BoardEvent, CLOCK_MASK, CONTROL, CONTROL_OFFSET, EVENT_COMPLETION_TIMEOUT, LINK_HOP, LINK_ID,
    PACKET_RAM, RX_COUNT, Radio, SCAN_TX_OFFSET, TX_DONE, TX_OFFSET, TX_PAYLOAD_OFFSET,
    advance_clock, clock, configure_baseband, halfword, read_end, received_pdu, set_halfword,
    write_record, write8,
};
use crate::{
    connect_probe::{Packet, Receiver},
    radio_hardware::{CentralTx, arm_slot, central_acknowledged, central_random, central_transmit},
};
use ble_controller::{
    AdvertisingData, ConnectionParameters, Initiation, Peer, ScanReport, ScanRequest, TxAdmission,
};
use bt_hci::param::{Error as Status, LeAdvEventKind};
use core::{
    fmt,
    num::NonZeroU16,
    sync::atomic::{Ordering, fence},
};
use fr8029d_bringup::{
    advertising::slot_complete, connection::ConnectionRequest, wake::SlotWatchdog,
};
use fr8029d_chip::radio::{
    SLOT_STRIDE,
    connection::{CentralSchedule, CentralScheduleAction},
    initiator::{DirectInitiator, INIT_MIN_LEAD_OFFSET, InitiatorRx},
    records::{LINK_EVENT_COUNTER, returned_tx_descriptor},
    scanner::{LegacyPdu, PassiveScanWindow, received_legacy},
};

const HALF_CLOCK: u32 = CLOCK_MASK.div_ceil(2);
// Allow the XIP task to reserve a slot up to 10 ms before it starts.
const CENTRAL_LEAD_TICKS: u32 = 32;
const INITIATION_TICKS: u32 = 9_600;
const RX_DELAY_US: u16 = 47;

#[derive(Default)]
pub(super) enum Mode {
    #[default]
    Idle,
    Scan(Scan),
    Initiating(Create),
    Data(Data),
}

impl fmt::Debug for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mode = match self {
            Self::Idle => "Idle",
            Self::Scan(_) => "Scan",
            Self::Initiating(_) => "Initiating",
            Self::Data(_) => "Data",
        };
        f.write_str(mode)
    }
}

impl Mode {
    pub(super) const fn active(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    fn awaiting_connection(&self) -> bool {
        matches!(self, Self::Initiating(_))
            || matches!(self, Self::Data(data) if !data.schedule.connected())
    }
}

pub(super) struct Scan {
    window: PassiveScanWindow,
    local: [u8; 6],
    start: u32,
    period: u32,
}

impl Scan {
    fn arm(&mut self, now: u32) -> Receiver {
        self.start = advance_clock(now, CENTRAL_LEAD_TICKS);
        write_record(
            PACKET_RAM + usize::from(CONTROL_OFFSET),
            &self.window.control_record(self.local),
        );
        Receiver::start()
    }
}

pub(super) struct Create {
    scanner: DirectInitiator,
    request: ConnectionRequest,
    peer: Peer,
    parameters: ConnectionParameters,
    start: u32,
    period: u32,
    issued: u32,
}

pub(super) struct Data {
    schedule: CentralSchedule,
    peer: Peer,
    parameters: ConnectionParameters,
    tx: Option<(u32, CentralTx)>,
}

impl Data {
    fn lead_ticks(&self) -> u32 {
        // Leave the first half interval free for the Host to enqueue traffic.
        CENTRAL_LEAD_TICKS.min(u32::from(self.parameters.interval()) * 2)
    }
}

impl Radio {
    fn central_idle(&self) -> bool {
        self.initialized
            && !self.central.active()
            && self.pending.is_none()
            && self.link.is_none()
            && self.advertisement.is_none()
            && self.events.is_empty()
    }

    pub(super) fn start_central_scan(&mut self, request: &ScanRequest) -> Result<bool, u32> {
        if !self.central_idle() || request.active || request.filter_duplicates {
            return Ok(false);
        }
        let Some(window) = full_scan_window(request.window) else {
            return Ok(false);
        };
        let mut scan = Scan {
            window,
            local: request.local.bytes(),
            start: 0,
            period: u32::from(request.interval) * 2,
        };
        self.receiver = Some(scan.arm(clock().ok_or(3_u32)?));
        self.central = Mode::Scan(scan);
        #[cfg(feature = "ble-gatt-event-driven")]
        self.publish_deadline();
        Ok(true)
    }

    pub(super) fn start_central_connection(&mut self, request: &Initiation) -> Result<bool, u32> {
        if !self.central_idle() || request.min_event_length > 1 || request.max_event_length == 1 {
            return Ok(false);
        }
        let Some(window) = full_scan_window(request.scan_window) else {
            return Ok(false);
        };
        let (params, scanner) = new_initiation(request, window)?;
        // Link context 1 is disjoint from the initiator's context 0. Its
        // control words depend only on the request, not on the eventual anchor.
        let context = params
            .central_data_link_on_calendar(0)
            .map_err(|_| 20_u32)?;
        write_record(CONTROL, &context.initial_records().control);
        self.receiver = Some(Receiver::start());
        let now = clock().ok_or(3_u32)?;
        self.central = Mode::Initiating(Create {
            scanner,
            request: params,
            peer: request.peer,
            parameters: request.parameters,
            start: advance_clock(now, CENTRAL_LEAD_TICKS),
            period: u32::from(request.scan_interval) * 2,
            issued: now,
        });
        #[cfg(feature = "ble-gatt-event-driven")]
        self.publish_deadline();
        Ok(true)
    }

    pub(super) fn stop_central_scan(&mut self) -> Result<(), u32> {
        if matches!(self.central, Mode::Scan(_)) {
            self.stop_central()?;
        }
        Ok(())
    }

    pub(super) fn cancel_central_connection(&mut self) -> Result<bool, u32> {
        if !self.central.awaiting_connection() {
            return Ok(false);
        }
        // An already returned slot can win the serialized cancellation race.
        let now = clock().ok_or(3_u32)?;
        if self.pending.is_some() {
            self.service_central(now)?;
        }
        if self.central.awaiting_connection() {
            self.stop_central()?;
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn stop_central(&mut self) -> Result<(), u32> {
        // Stop the baseband before releasing the RX ring, TX token or scheduled slot.
        configure_baseband()?;
        self.central = Mode::Idle;
        self.pending = None;
        self.receiver = None;
        self.slot = 0;
        self.events.clear();
        #[cfg(feature = "ble-gatt-event-driven")]
        self.publish_deadline();
        super::super::gatt_board_time::rebase_clock(clock().ok_or(3_u32)?);
        Ok(())
    }

    pub(super) fn transmit_central(
        &mut self,
        token: u32,
        header: u8,
        payload: &[u8],
    ) -> Result<TxAdmission, u32> {
        let Mode::Data(data) = &mut self.central else {
            return Ok(TxAdmission::Busy);
        };
        if self.pending.is_some() || data.tx.is_some() || !data.schedule.connected() {
            return Ok(TxAdmission::Busy);
        }
        let tx = central_transmit(header, payload).ok_or(21_u32)?;
        data.tx = Some((token, tx));
        Ok(TxAdmission::Committed)
    }

    #[cfg(feature = "ble-gatt-event-driven")]
    pub(super) fn central_deadline(&self) -> Option<super::RadioDeadline> {
        let (start, lead) = match &self.central {
            Mode::Idle => return None,
            Mode::Scan(state) => (state.start, CENTRAL_LEAD_TICKS),
            Mode::Initiating(state) => (state.start, CENTRAL_LEAD_TICKS),
            Mode::Data(data) => (data.schedule.next_start(), data.lead_ticks()),
        };
        Some(super::RadioDeadline::Connection { start, lead })
    }

    pub(super) fn service_central(&mut self, mut now: u32) -> Result<(), u32> {
        if let Some(pending) = self.pending {
            match read_end(self.slot) {
                Ok(Some(_)) => {
                    let address = PACKET_RAM + self.slot as usize * SLOT_STRIDE;
                    fence(Ordering::Acquire);
                    if !slot_complete(halfword(address)) {
                        return self.fail_central();
                    }
                    self.pending = None;
                    self.slot = (self.slot + 1) & 15;
                    let initiating = matches!(self.central, Mode::Initiating(_));
                    if let Err(error) = self.complete_central() {
                        if self.central.active() {
                            self.stop_central()?;
                        }
                        return Err(error);
                    }
                    if !initiating || !matches!(self.central, Mode::Data(_)) {
                        return Ok(());
                    }
                    // E0 may already be due. Service it before yielding to the Host.
                    now = clock().ok_or(3_u32)?;
                }
                Ok(None) if !pending.expired(now) => return Ok(()),
                Ok(None) => return self.central_window_timeout(),
                Err(error) => {
                    self.stop_central()?;
                    return Err(error);
                }
            }
        }

        let words = match &mut self.central {
            Mode::Idle => None,
            Mode::Scan(scan) => {
                adjust_scan_start(&mut scan.start, now);
                if due(scan.start, now) {
                    scan.window.scheduler_slot(scan.start, 0)
                } else {
                    None
                }
            }
            Mode::Initiating(create) => {
                if elapsed(create.issued, now) >= INITIATION_TICKS {
                    return self.fail_central();
                }
                adjust_scan_start(&mut create.start, now);
                if due(create.start, now) {
                    let records = create.scanner.prepare(create.start, 0).ok_or(20_u32)?;
                    write_record(PACKET_RAM + usize::from(CONTROL_OFFSET), &records.control);
                    for (index, byte) in records.ll_data.into_iter().enumerate() {
                        write8(PACKET_RAM + usize::from(TX_PAYLOAD_OFFSET) + index, byte);
                    }
                    write_record(PACKET_RAM + usize::from(TX_OFFSET), &records.tx_descriptor);
                    Some(records.scheduler)
                } else {
                    None
                }
            }
            Mode::Data(data) => match data.schedule.next(now, data.lead_ticks()) {
                CentralScheduleAction::Expired => return self.fail_central(),
                CentralScheduleAction::Waiting | CentralScheduleAction::Skipped => None,
                CentralScheduleAction::Submit { event, restore_hop } => {
                    if restore_hop {
                        let hop = halfword(CONTROL + LINK_HOP);
                        set_halfword(
                            CONTROL + LINK_HOP,
                            (hop & !0x3f) | u16::from(event.unmapped_before_hop),
                        );
                    }
                    set_halfword(CONTROL + LINK_EVENT_COUNTER, event.counter);
                    Some(event.slot)
                }
            },
        };
        if let Some(words) = words {
            let start = coarse(&words);
            write_record(PACKET_RAM + self.slot as usize * SLOT_STRIDE, &words);
            // Preparing an initiator record in XIP or being preempted can use
            // the remaining lead. Keep the final clock check and doorbell atomic.
            let submitted = critical_section::with(|_| {
                let current = clock().ok_or(3_u32)?;
                if !due(start, current) {
                    return Ok(false);
                }
                arm_slot(self.slot);
                Ok::<_, u32>(true)
            })?;
            if submitted {
                self.pending = Some(SlotWatchdog::new(start, words[5]));
            }
        }
        Ok(())
    }

    fn complete_central(&mut self) -> Result<(), u32> {
        let receiver = self.receiver.as_mut().ok_or(21_u32)?;
        match &mut self.central {
            Mode::Idle => Err(21),
            Mode::Scan(scan) => {
                for _ in 0..RX_COUNT {
                    let Some(packet) = receiver.pop()? else { break };
                    if let Some(report) = legacy_report(&packet) {
                        // Unfiltered discovery is best effort under bounded queue pressure.
                        let _ = self.events.push(BoardEvent::AdvertisingReport(report));
                    }
                }
                scan.start = advance_clock(scan.start, scan.period);
                Ok(())
            }
            Mode::Initiating(create) => {
                let tx = halfword(PACKET_RAM + usize::from(TX_OFFSET));
                let lead =
                    halfword(PACKET_RAM + usize::from(CONTROL_OFFSET) + INIT_MIN_LEAD_OFFSET);
                let mut anchor = None;
                for _ in 0..RX_COUNT {
                    let Some(packet) = receiver.pop()? else { break };
                    if anchor.is_none() {
                        anchor = as_candidate(&packet).and_then(|candidate| {
                            create
                                .scanner
                                .completed_anchor(candidate, tx, RX_DELAY_US, lead)
                        });
                    }
                }
                if let Some(anchor) = anchor {
                    let calendar = create
                        .request
                        .central_data_link_on_calendar(anchor)
                        .map_err(|_| 20_u32)?;
                    write_record(
                        PACKET_RAM + usize::from(TX_OFFSET),
                        &returned_tx_descriptor(SCAN_TX_OFFSET),
                    );
                    write_record(
                        PACKET_RAM + usize::from(SCAN_TX_OFFSET),
                        &returned_tx_descriptor(TX_OFFSET),
                    );
                    self.central = Mode::Data(Data {
                        schedule: CentralSchedule::new(calendar),
                        peer: create.peer,
                        parameters: create.parameters,
                        tx: None,
                    });
                } else if tx & TX_DONE != 0 {
                    // A request may be on air. Do not reuse it without a matching RX record.
                    return self.fail_central();
                } else {
                    create.start = advance_clock(create.start, create.period);
                }
                Ok(())
            }
            Mode::Data(data) => {
                if let Some((token, tx)) = &data.tx
                    && central_acknowledged(tx)
                {
                    self.events
                        .push(BoardEvent::Acknowledged(*token))
                        .map_err(|_| 22_u32)?;
                    data.tx = None;
                }
                for _ in 0..RX_COUNT {
                    let Some(packet) = receiver.pop()? else { break };
                    let len = usize::from(packet.header >> 8);
                    if packet.link_id != u16::from(LINK_ID) || packet.phy != 0 || len > 27 {
                        continue;
                    }
                    let Some((kind, fresh)) = received_pdu(packet.status, packet.header) else {
                        continue;
                    };
                    if data.schedule.received(packet.time.coarse) {
                        self.events
                            .push(BoardEvent::CentralConnected(data.peer, data.parameters))
                            .map_err(|_| 22_u32)?;
                    }
                    if fresh && len != 0 {
                        #[cfg(not(feature = "ble-gatt-dle"))]
                        let event = BoardEvent::Received(
                            ble_controller::LinkFrame::new(kind, &packet.payload[..len])
                                .map_err(|_| 20_u32)?,
                        );
                        #[cfg(feature = "ble-gatt-dle")]
                        let event = {
                            let mut bytes = [0; 27];
                            bytes[..len].copy_from_slice(&packet.payload[..len]);
                            BoardEvent::CentralRx {
                                kind,
                                len: packet.header.to_le_bytes()[1],
                                bytes,
                            }
                        };
                        self.events.push(event).map_err(|_| 22_u32)?;
                    }
                }
                data.schedule.completed();
                Ok(())
            }
        }
    }

    fn central_window_timeout(&mut self) -> Result<(), u32> {
        let Mode::Scan(scan) = &mut self.central else {
            return self.fail_central();
        };
        // The missing end leaves ownership of the slot and RX descriptors uncertain.
        // Reset the scheduler before rebuilding them, keeping the Host scan enabled.
        configure_baseband()?;
        let now = clock().ok_or(3_u32)?;
        super::super::gatt_board_time::rebase_clock(now);
        self.pending = None;
        self.slot = 0;
        self.receiver = Some(scan.arm(now));
        Ok(())
    }

    fn fail_central(&mut self) -> Result<(), u32> {
        let event = match &self.central {
            mode if mode.awaiting_connection() => Some(BoardEvent::InitiationFailed(
                Status::CONN_FAILED_SYNCHRONIZATION_TIMEOUT,
            )),
            Mode::Data(_) => Some(BoardEvent::Disconnected(0x08)),
            _ => None,
        };
        self.stop_central()?;
        let event = event.ok_or(EVENT_COMPLETION_TIMEOUT)?;
        self.events.push(event).map_err(|_| 22)
    }
}

fn new_initiation(
    request: &Initiation,
    scan: PassiveScanWindow,
) -> Result<(ConnectionRequest, DirectInitiator), u32> {
    for _ in 0..8 {
        let mut seed = [0; 8];
        central_random(&mut seed)?;
        let [aa0, aa1, aa2, aa3, crc0, crc1, crc2, hop] = seed;
        let params = ConnectionRequest {
            initiator: request.local.bytes(),
            initiator_random: true,
            access_address: u32::from_le_bytes([aa0, aa1, aa2, aa3]),
            crc_init: u32::from_le_bytes([crc0, crc1, crc2, 0]),
            window_size: 2,
            window_offset: 0,
            interval: request.parameters.interval(),
            latency: request.parameters.latency(),
            supervision_timeout: request.parameters.timeout(),
            channel_map: [0xff, 0xff, 0xff, 0xff, 0x1f],
            hop: 5 + hop % 12,
            sca: 0,
        };
        match params.direct_initiator(scan, request.peer.address(), request.peer.is_random()) {
            Ok(scanner) => return Ok((params, scanner)),
            Err(fr8029d_bringup::connection::ConnectError::AccessAddress) => {}
            Err(_) => return Err(20),
        }
    }
    Err(26)
}

fn as_candidate(packet: &Packet) -> Option<InitiatorRx<'_>> {
    Some(InitiatorRx {
        status: packet.status,
        link_id: packet.link_id,
        phy: packet.phy,
        header: packet.header,
        payload: packet.payload.get(..usize::from(packet.header >> 8))?,
        coarse: packet.time.coarse,
        fine_countdown: packet.time.fine_countdown,
    })
}

fn legacy_report(packet: &Packet) -> Option<ScanReport> {
    let rx = as_candidate(packet)?;
    if rx.phy != 0 {
        return None;
    }
    let adv = received_legacy(rx.status, rx.link_id, rx.header, rx.payload)?;
    let kind = match adv.kind {
        LegacyPdu::AdvInd => LeAdvEventKind::AdvInd,
        LegacyPdu::AdvDirectInd => LeAdvEventKind::AdvDirectInd,
        LegacyPdu::AdvNonconnInd => LeAdvEventKind::AdvNonconnInd,
        LegacyPdu::ScanRsp => LeAdvEventKind::ScanRsp,
        LegacyPdu::AdvScanInd => LeAdvEventKind::AdvScanInd,
    };
    ScanReport::new(
        kind,
        Peer::new(adv.peer, adv.random),
        AdvertisingData::new(adv.data).ok()?,
        127,
    )
    .ok()
}

fn full_scan_window(units: u16) -> Option<PassiveScanWindow> {
    // The legacy scheduler can reserve at most u16::MAX half microseconds.
    if u32::from(units) * 1_250 > u32::from(u16::MAX) {
        return None;
    }
    PassiveScanWindow::new(units, NonZeroU16::MAX)
}

fn coarse(words: &[u16; 8]) -> u32 {
    u32::from(words[1]) | u32::from(words[2]) << 16
}

fn elapsed(start: u32, now: u32) -> u32 {
    now.wrapping_sub(start) & CLOCK_MASK
}

fn late(start: u32, now: u32) -> bool {
    !(2..HALF_CLOCK).contains(&(start.wrapping_sub(now) & CLOCK_MASK))
}

fn due(start: u32, now: u32) -> bool {
    (2..=CENTRAL_LEAD_TICKS).contains(&(start.wrapping_sub(now) & CLOCK_MASK))
}

fn adjust_scan_start(start: &mut u32, now: u32) {
    if late(*start, now) {
        *start = advance_clock(now, CENTRAL_LEAD_TICKS);
    }
}
