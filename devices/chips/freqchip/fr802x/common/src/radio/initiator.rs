//! Direct legacy LE 1M initiator records for FR802x baseband 0x1949_1001.

use core::{fmt, num::NonZeroU16};

use super::records::{LINK_TX_HEAD, TX_DONE, TX_OFFSET, TX_PAYLOAD_OFFSET, tx_descriptor};
use super::scanner::{LegacyPdu, PassiveScanWindow, received_legacy};
use super::{CLOCK_MASK, connection::ConnectionRequest};

const COARSE_TICKS_PER_CONN_UNIT: u32 = 4;
const MIN_LEAD_COARSE_TICKS: u32 = 12;
const ADDRESS_LEN: usize = 6;
const LL_DATA_LEN: usize = 22;

const LAST_FINE_COUNT: u16 = 624;
const HALF_US_PER_TICK: u32 = 625;
const LE_1M_OVERHEAD_BYTES: i32 = 10;
const CONNECT_IND_AIRTIME_US: i32 = 352;
// Offset in the ROM's coarse calendar reference calculation (0x2bf56).
const CALENDAR_REFERENCE_BIAS_HALF_US: i32 = 1548;

pub(super) const CONNECTION_INTERVAL_1_25_MS: u16 = 24;
pub(super) const SUPERVISION_10_MS: u16 = 500;

/// Single legacy Central attempt for one explicitly selected peer.
pub struct TrialRequest {
    pub(super) link: ConnectionRequest,
    peer: [u8; 6],
    peer_random: bool,
}

impl fmt::Debug for TrialRequest {
    fn fmt(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt.debug_struct("TrialRequest").finish_non_exhaustive()
    }
}

impl TrialRequest {
    /// Set up the 30 ms interval, 5 s supervision, and CSA1 test profile.
    ///
    /// Supply fresh access-address and CRC seeds for each attempt. Addresses
    /// use on-air byte order. The local address must be static random.
    ///
    /// # Errors
    /// Returns 21 for invalid or identical peer and local addresses.
    pub fn new(
        local: [u8; 6],
        peer: [u8; 6],
        peer_random: bool,
        access_address: u32,
        crc_init: u32,
    ) -> Result<Self, u32> {
        if peer == local || peer == [0; 6] {
            return Err(21);
        }
        Ok(Self {
            peer,
            peer_random,
            link: ConnectionRequest {
                initiator: local,
                initiator_random: true,
                access_address,
                crc_init,
                window_size: 2,
                window_offset: 0,
                interval: CONNECTION_INTERVAL_1_25_MS,
                latency: 0,
                supervision_timeout: SUPERVISION_10_MS,
                channel_map: [0xff, 0xff, 0xff, 0xff, 0x1f],
                hop: 11,
                sca: 0,
            },
        })
    }

    pub(super) fn initiator(&self, scan: PassiveScanWindow) -> Result<DirectInitiator, u32> {
        self.link
            .direct_initiator(scan, self.peer, self.peer_random)
            .map_err(|_| 22)
    }

    /// Validate the exact radio parameters without accessing the controller.
    ///
    /// # Errors
    /// Returns 22 if any connection parameter is rejected by the shared encoder.
    pub fn validate(&self) -> Result<(), u32> {
        self.initiator(trial_scan_window()?).map(|_| ())
    }
}

pub(super) fn trial_scan_window() -> Result<PassiveScanWindow, u32> {
    PassiveScanWindow::new(20, NonZeroU16::MAX).ok_or(22)
}

/// Minimum calendar lead in connection units, in the returned initiator control record.
pub const INIT_MIN_LEAD_OFFSET: usize = 0x54;

/// A single direct initiation to a known peer, using a local static-random address.
#[derive(Clone, Copy)]
pub struct DirectInitiator {
    scan: PassiveScanWindow,
    local: [u8; ADDRESS_LEN],
    peer: [u8; ADDRESS_LEN],
    peer_random: bool,
    interval: u16,
    ll_data: [u8; LL_DATA_LEN],
}

impl fmt::Debug for DirectInitiator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DirectInitiator").finish_non_exhaustive()
    }
}

/// Packet RAM records to publish together for a single initiator slot.
///
/// Publish the descriptor and data before submitting the slot. Slot completion
/// also occurs without a transmission. Before starting a link, the caller checks
/// the accepted candidate and hardware return of this slot's TX descriptor.
pub struct InitiatorRecords {
    /// Legacy initiator control record.
    pub control: [u16; 74],
    /// Exchange scheduler slot.
    pub scheduler: [u16; 8],
    /// Hardware's initial, CPU-owned TX descriptor words.
    pub tx_descriptor: [u16; 8],
    /// Link parameters for the TX buffer. The baseband inserts both addresses.
    pub ll_data: [u8; LL_DATA_LEN],
}

impl fmt::Debug for InitiatorRecords {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InitiatorRecords").finish_non_exhaustive()
    }
}

/// Receive descriptor and exact bytes acquired from the completed initiator slot.
#[derive(Clone, Copy)]
pub struct InitiatorRx<'a> {
    /// Receiver status halfword.
    pub status: u16,
    /// Hardware link ID from the timestamp record.
    pub link_id: u16,
    /// Hardware rate code, zero for LE 1M.
    pub phy: u8,
    /// Advertising PDU header.
    pub header: u16,
    /// Exact captured advertisement value, beginning with the advertiser address.
    pub payload: &'a [u8],
    /// Coarse receive timestamp.
    pub coarse: u32,
    /// Fine receive countdown within the coarse tick.
    pub fine_countdown: u16,
}

impl fmt::Debug for InitiatorRx<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InitiatorRx")
            .field("length", &self.payload.len())
            .finish_non_exhaustive()
    }
}

impl DirectInitiator {
    /// Convert a validated on-air CSA1 request into this baseband's TX format.
    ///
    /// The caller validates the access address, channel plan and supervision
    /// timing. Returns `None` for layouts outside the verified profile:
    /// static-random initiator, public or random peer, a two-unit window,
    /// and a zero template window offset. Hardware may set the emitted offset
    /// when it selects the actual transmission opportunity.
    #[must_use]
    pub fn new(scan: PassiveScanWindow, header: u16, payload: [u8; 34]) -> Option<Self> {
        let [flags, length] = header.to_le_bytes();
        let (local, rest) = payload.split_first_chunk::<ADDRESS_LEN>()?;
        let (peer, ll_data) = rest.split_first_chunk::<ADDRESS_LEN>()?;
        let ll_data = ll_data.first_chunk::<LL_DATA_LEN>()?;
        let interval = u16::from_le_bytes([ll_data[10], ll_data[11]]);
        if !matches!(flags, 0x45 | 0xc5)
            || length != 34
            || local[5] & 0xc0 != 0xc0
            || ll_data[7..10] != [2, 0, 0]
            || !(6..=3200).contains(&interval)
        {
            return None;
        }

        Some(Self {
            scan,
            local: *local,
            peer: *peer,
            peer_random: flags & 0x80 != 0,
            interval,
            ll_data: *ll_data,
        })
    }

    /// Match a connectable advertisement from this configured LE 1M peer.
    #[must_use]
    pub fn matches_advertisement(self, rx: InitiatorRx<'_>) -> bool {
        let Some(candidate) = received_legacy(rx.status, rx.link_id, rx.header, rx.payload) else {
            return false;
        };
        rx.phy == 0
            && candidate.peer == self.peer
            && candidate.random == self.peer_random
            && match candidate.kind {
                LegacyPdu::AdvInd => true,
                LegacyPdu::AdvDirectInd => {
                    rx.header & 0x0080 != 0 && rx.payload[ADDRESS_LEN..] == self.local
                }
                _ => false,
            }
    }

    /// Recover the phase-zero data calendar anchor from returned slot records.
    ///
    /// Consume records from the same completed slot that armed this initiator.
    /// Pass its TX descriptor's first word, the calibrated 1M RX timestamp
    /// correction in microseconds, and its returned minimum calendar lead.
    /// Returns `None` if the TX has not returned, the candidate is incompatible
    /// or the timestamp inputs cannot describe the verified legacy profile.
    #[must_use]
    pub fn completed_anchor(
        self,
        rx: InitiatorRx<'_>,
        tx_status: u16,
        rx_timestamp_delay_us: u16,
        min_lead_units: u16,
    ) -> Option<u32> {
        if tx_status & TX_DONE == 0
            || rx.fine_countdown > LAST_FINE_COUNT
            || min_lead_units > self.interval
            || !self.matches_advertisement(rx)
        {
            return None;
        }

        // The ROM combines the triggering advertisement timestamp and packet
        // airtimes, then picks the next eligible anchor on the connection calendar.
        let adv_bytes = i32::from(rx.header.to_le_bytes()[1]);
        let adv_airtime_us = (adv_bytes + LE_1M_OVERHEAD_BYTES) * 8;
        let elapsed = 2
            * (adv_airtime_us + CONNECT_IND_AIRTIME_US - i32::from(rx_timestamp_delay_us))
            + CALENDAR_REFERENCE_BIAS_HALF_US
            - i32::from(rx.fine_countdown);
        let elapsed_ticks = u32::try_from(elapsed).ok()? / HALF_US_PER_TICK;
        let reference = rx.coarse.wrapping_add(elapsed_ticks) & CLOCK_MASK;

        let period = u32::from(self.interval) * COARSE_TICKS_PER_CONN_UNIT;
        let mut distance = period - reference % period;
        if distance < u32::from(min_lead_units) * COARSE_TICKS_PER_CONN_UNIT {
            distance += period;
        }
        Some(reference.wrapping_add(distance) & CLOCK_MASK)
    }

    /// Encode one slot at the native coarse clock and elapsed fine phase.
    ///
    /// Uses the direct legacy initiator's phase-zero connection calendar.
    /// Returns `None` when the elapsed half-microseconds fall outside the tick.
    #[must_use]
    pub fn prepare(self, coarse: u32, phase: u16) -> Option<InitiatorRecords> {
        let scheduler = self.scan.scheduler_slot(coarse, phase)?;
        let mut control = self.scan.control_record(self.local);

        // Direct LE 1M initiation, as in the ROM's legacy HCI entry at 0x2c364.
        control[0] = 0x060e;
        control[1] = 0x0021;
        control[0x06 / 2] = 0x2000;
        // SDK v0.3.6 copies max_txpwr_index (7 on the EVB) into this word for
        // CONNECT_IND. Starting from a passive scan record otherwise leaves it zero.
        control[0x1a / 2] = 7;
        control[LINK_TX_HEAD / 2] = TX_OFFSET / 4;
        control[0x38 / 2] = 0;
        for (word, bytes) in control[0x3c / 2..0x42 / 2]
            .iter_mut()
            .zip(self.peer.as_chunks::<2>().0)
        {
            *word = u16::from_le_bytes(*bytes);
        }
        control[0x42 / 2] = u16::from(self.peer_random);
        control[0x44 / 2] = TX_OFFSET / 4;

        // The start callback defers a too-close calendar anchor by one period.
        // The result is a scheduler hint, separate from the on-air WinOffset.
        let period = u32::from(self.interval) * COARSE_TICKS_PER_CONN_UNIT;
        let mut remaining = period - (coarse & CLOCK_MASK) % period;
        if remaining < MIN_LEAD_COARSE_TICKS {
            remaining += period;
        }
        let hint = u16::try_from(remaining / COARSE_TICKS_PER_CONN_UNIT - 1).ok()?;
        for offset in [0x2e, 0x46, 0x4a] {
            control[offset / 2] = hint;
        }
        for offset in [0x32, 0x48, 0x4c] {
            control[offset / 2] = self.interval;
        }

        let header = 0x2205 | (u16::from(self.peer_random) << 7);
        Some(InitiatorRecords {
            control,
            scheduler,
            tx_descriptor: tx_descriptor(header, TX_PAYLOAD_OFFSET),
            ll_data: self.ll_data,
        })
    }
}
