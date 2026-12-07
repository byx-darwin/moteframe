//! Single-context LE 1M passive scan records for FR802x baseband 0x1949_1001.

use core::{fmt, num::NonZeroU16};

use super::records::{CONTROL_OFFSET, connection_slot};

const SCAN_WINDOW_MAX: u16 = 0x4000;
const HALF_US_PER_SCAN_UNIT: u32 = 1_250;
const HALF_US_PER_COARSE_TICK: u16 = 625;
const LEGACY_RX_ERRORS: u16 = 0x003d;
const ADV_ADDRESS_BYTES: usize = 6;
const MAX_ADV_PAYLOAD: usize = ADV_ADDRESS_BYTES + 31;

/// One receive-only scheduler event for the first link context.
///
/// Callers own Packet RAM and submit a new window only after the previous
/// event has released its control record. Schedule across intervals outside
/// this type, using the actual event length when it is capped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PassiveScanWindow {
    window_units: u16,
    event_half_us: u16,
}

impl PassiveScanWindow {
    /// Use an HCI scan window in 625 µs units and the board's nonzero
    /// scheduler duration limit in half-microseconds.
    #[must_use]
    pub fn new(window_units: u16, event_limit: NonZeroU16) -> Option<Self> {
        if !(4..=SCAN_WINDOW_MAX).contains(&window_units) {
            return None;
        }
        let requested = u32::from(window_units) * HALF_US_PER_SCAN_UNIT;
        Some(Self {
            window_units,
            event_half_us: u16::try_from(requested)
                .unwrap_or(u16::MAX)
                .min(event_limit.get()),
        })
    }

    /// Actual scheduler budget for this receive-only event.
    #[must_use]
    pub const fn event_half_us(self) -> u16 {
        self.event_half_us
    }

    /// Encode the control record for a validated local static-random address.
    ///
    /// Reuses the idle legacy control slot and first link ID. The passive
    /// mode leaves the transmit descriptor pointer zero.
    #[must_use]
    pub const fn control_record(self, address: [u8; 6]) -> [u16; 74] {
        // Matches the passive LE 1M branch of the FR8029D ROM scan setup
        // at 0x31f48, with the accept list and resolving list disabled.
        let mut words = [0; 74];
        words[0] = 0x020a;
        words[1] = 0x0020;
        words[0x06 / 2] = 0x1000;
        words[0x08 / 2] = u16::from_le_bytes([address[0], address[1]]);
        words[0x0a / 2] = u16::from_le_bytes([address[2], address[3]]);
        words[0x0c / 2] = u16::from_le_bytes([address[4], address[5]]);
        words[0x0e / 2] = 0xbed6;
        words[0x10 / 2] = 0x8e89;
        words[0x12 / 2] = 0x5555;
        words[0x14 / 2] = 0x0055;
        words[0x18 / 2] = 0x8027;
        let window = if self.window_units == SCAN_WINDOW_MAX {
            SCAN_WINDOW_MAX - 1
        } else {
            self.window_units
        };
        words[0x1e / 2] = 0x8000 | window;
        words[0x30 / 2] = self.window_units;
        words[0x38 / 2] = 0x4672;
        words
    }

    /// Encode a scanner event at a coarse clock and phase within that tick.
    /// The phase is elapsed half-microseconds, so a complete tick is invalid.
    #[must_use]
    pub const fn scheduler_slot(self, coarse: u32, phase: u16) -> Option<[u16; 8]> {
        if phase >= HALF_US_PER_COARSE_TICK {
            return None;
        }
        let duration = if self.event_half_us < 0x8000 {
            // ROM sch_prog_push uses rounded-up microseconds for short events.
            self.event_half_us.div_ceil(2)
        } else {
            // Long events count coarse ticks plus one, as in the same ROM routine.
            0x8000 | (self.event_half_us / HALF_US_PER_COARSE_TICK + 1)
        };
        Some(connection_slot(
            coarse,
            HALF_US_PER_COARSE_TICK - 1 - phase,
            CONTROL_OFFSET,
            duration,
        ))
    }
}

/// Legacy advertising PDUs that carry a reportable advertiser address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacyPdu {
    /// Connectable and scannable advertising.
    AdvInd,
    /// Connectable directed advertising.
    AdvDirectInd,
    /// Non-connectable and non-scannable advertising.
    AdvNonconnInd,
    /// Scan response that a passive scan may overhear.
    ScanRsp,
    /// Scannable non-connectable advertising.
    AdvScanInd,
}

/// Received legacy packet after baseband status and length validation.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct LegacyAdvertisement<'a> {
    /// PDU kind decoded from the on-air header.
    pub kind: LegacyPdu,
    /// Source address in Bluetooth byte order.
    pub peer: [u8; ADV_ADDRESS_BYTES],
    /// Whether the transmitter marked its address random.
    pub random: bool,
    /// Payload after the source address, empty for directed advertising.
    pub data: &'a [u8],
}

impl fmt::Debug for LegacyAdvertisement<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LegacyAdvertisement")
            .field("kind", &self.kind)
            .field("length", &self.data.len())
            .finish_non_exhaustive()
    }
}

/// Decode a complete, CPU-owned RX descriptor and its exact payload.
///
/// The caller must acquire the descriptor before copying payload bytes and
/// must return ownership to hardware independently of the parse result.
#[must_use]
pub fn received_legacy(
    status: u16,
    link_id: u16,
    header: u16,
    payload: &[u8],
) -> Option<LegacyAdvertisement<'_>> {
    let [flags, length] = header.to_le_bytes();
    if link_id != 0
        || status & LEGACY_RX_ERRORS != 0
        || payload.len() != usize::from(length)
        || !(ADV_ADDRESS_BYTES..=MAX_ADV_PAYLOAD).contains(&payload.len())
    {
        return None;
    }
    let (peer, data) = payload.split_first_chunk::<ADV_ADDRESS_BYTES>()?;
    let (kind, data) = match flags & 0x0f {
        0 => (LegacyPdu::AdvInd, data),
        1 if data.len() == ADV_ADDRESS_BYTES => (LegacyPdu::AdvDirectInd, &data[..0]),
        2 => (LegacyPdu::AdvNonconnInd, data),
        4 => (LegacyPdu::ScanRsp, data),
        6 => (LegacyPdu::AdvScanInd, data),
        _ => return None,
    };
    Some(LegacyAdvertisement {
        kind,
        peer: *peer,
        random: flags & 0x40 != 0,
        data,
    })
}
