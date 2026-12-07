//! Legacy LE 1M connection requests and FR802x exchange-memory event records.

use super::CLOCK_MASK;

#[cfg(feature = "radio-initiator")]
mod central;
#[cfg(feature = "radio-initiator")]
pub use central::{
    CentralDataEvent, CentralDataLink, CentralLinkRecords, CentralSchedule, CentralScheduleAction,
};

const HALF_US_PER_TICK: i64 = 625;
const LAST_FINE_COUNT: u16 = 624;
const HALF_US_PER_CONN_UNIT: i64 = 2500;
const CONNECT_IND_AIRTIME_HALF_US: i64 = 704;
// The configured FR8029D RX profile has a 40 us base and a 7 us PHY delay.
const RX_TIMESTAMP_DELAY_HALF_US: i64 = 94;
// The control record extends the scheduler's RX window by 14 us.
const RECEIVE_TAIL_HALF_US: i64 = 28;
// Legacy 1M RX and TX at 27 octets plus the base event turnaround budget.
const EVENT_BASE_HALF_US: i64 = 1932;
const CENTRAL_SCA_PPM: [i64; 8] = [500, 250, 150, 100, 75, 50, 30, 20];
// Use the controller's conservative oscillator allowance for the bring-up probe.
const LOCAL_SCA_PPM: i64 = 500;

/// A rejected legacy connection request on the static-random advertising set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectError {
    /// The PDU type, length or receiver address type did not match.
    Header,
    /// The receiver address was different from the local advertiser.
    Advertiser,
    /// The transmit window fell outside the link-layer limits.
    Window,
    /// The connection interval fell outside the legacy limits.
    Interval,
    /// Peripheral latency and supervision timeout were invalid or incompatible.
    Supervision,
    /// The map used reserved bits or included fewer than two data channels.
    ChannelMap,
    /// The CSA1 hop increment was outside 5 through 16.
    Hop,
    /// The initiator's data access address violated the LE 1M bit constraints.
    AccessAddress,
    /// The initiator's CRC initialization value was wider than 24 bits.
    CrcInit,
    /// The initiator's sleep clock accuracy code was wider than three bits.
    SleepClockAccuracy,
    /// The update instant has passed or falls outside the forward counter range.
    Instant,
}

/// Parsed legacy `CONNECT_IND` from a central, with timing in link-layer units.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ConnectionRequest<const WIDE: bool = false> {
    /// Initiator address in link-layer byte order.
    pub initiator: [u8; 6],
    /// True when `TxAdd` identifies a random initiator address.
    pub initiator_random: bool,
    /// Data channel access address.
    pub access_address: u32,
    /// Data channel CRC initialization value in the low 24 bits.
    pub crc_init: u32,
    /// Initial transmit window size in 1.25 ms units.
    pub window_size: u8,
    /// Initial transmit window offset in 1.25 ms units.
    pub window_offset: u16,
    /// Time between connection events in 1.25 ms units.
    pub interval: u16,
    /// Maximum number of consecutive events the peripheral may skip.
    pub latency: u16,
    /// Supervision timeout in 10 ms units.
    pub supervision_timeout: u16,
    /// Data channel map, least-significant channel first.
    pub channel_map: [u8; 5],
    /// Channel Selection Algorithm #1 hop increment.
    pub hop: u8,
    /// Three-bit central sleep clock accuracy code.
    pub sca: u8,
}

impl<const WIDE: bool> ConnectionRequest<WIDE> {
    /// Decodes a `CONNECT_IND` addressed to this static-random advertiser.
    ///
    /// Both receiver address bytes and `RxAdd` must match. The local
    /// advertiser offers CSA1, so the incoming `ChSel` bit is ignored.
    ///
    /// # Errors
    ///
    /// Returns a corresponding error for an incompatible header, destination,
    /// transmit window, interval, supervision setting, map or hop.
    pub fn decode(
        header: u16,
        payload: &[u8; 34],
        advertiser: [u8; 6],
    ) -> Result<Self, ConnectError> {
        let [flags, length] = header.to_le_bytes();
        if flags & 0x8f != 0x85 || length != 34 {
            return Err(ConnectError::Header);
        }
        if payload[6..12] != advertiser {
            return Err(ConnectError::Advertiser);
        }
        let window_size = payload[19];
        let window_offset = u16::from_le_bytes([payload[20], payload[21]]);
        let interval = u16::from_le_bytes([payload[22], payload[23]]);
        let latency = u16::from_le_bytes([payload[24], payload[25]]);
        let supervision_timeout = u16::from_le_bytes([payload[26], payload[27]]);
        validate_timing(
            window_size,
            window_offset,
            interval,
            latency,
            supervision_timeout,
        )?;
        let channel_map = [
            payload[28],
            payload[29],
            payload[30],
            payload[31],
            payload[32],
        ];
        let hop = payload[33] & 0x1f;
        validate_channel_plan(channel_map, hop)?;
        Ok(Self {
            initiator: [
                payload[0], payload[1], payload[2], payload[3], payload[4], payload[5],
            ],
            initiator_random: flags & 0x40 != 0,
            access_address: u32::from_le_bytes([
                payload[12],
                payload[13],
                payload[14],
                payload[15],
            ]),
            crc_init: u32::from_le_bytes([payload[16], payload[17], payload[18], 0]),
            window_size,
            window_offset,
            interval,
            latency,
            supervision_timeout,
            channel_map,
            hop,
            sca: payload[33] >> 5,
        })
    }

    /// Encode the legacy LE 1M request header and payload for a central using
    /// channel selection algorithm #1. The address bytes are in link-layer order.
    ///
    /// The caller obtains a fresh random access address and CRC initialization
    /// value for the attempt. Transmit on the same channel as the accepted
    /// connectable advertisement and use the actual end of transmission as the
    /// reference for scheduling the first data window.
    ///
    /// # Errors
    /// Rejects invalid timing, channel plan, access address, CRC length or SCA.
    pub fn encode_csa1(
        self,
        advertiser: [u8; 6],
        advertiser_random: bool,
    ) -> Result<(u16, [u8; 34]), ConnectError> {
        validate_timing(
            self.window_size,
            self.window_offset,
            self.interval,
            self.latency,
            self.supervision_timeout,
        )?;
        self.validate_link_parameters()?;

        let flags =
            0x05 | (u8::from(self.initiator_random) << 6) | (u8::from(advertiser_random) << 7);
        let mut payload = [0; 34];
        payload[..6].copy_from_slice(&self.initiator);
        payload[6..12].copy_from_slice(&advertiser);
        payload[12..16].copy_from_slice(&self.access_address.to_le_bytes());
        payload[16..19].copy_from_slice(&self.crc_init.to_le_bytes()[..3]);
        payload[19] = self.window_size;
        payload[20..22].copy_from_slice(&self.window_offset.to_le_bytes());
        payload[22..24].copy_from_slice(&self.interval.to_le_bytes());
        payload[24..26].copy_from_slice(&self.latency.to_le_bytes());
        payload[26..28].copy_from_slice(&self.supervision_timeout.to_le_bytes());
        payload[28..33].copy_from_slice(&self.channel_map);
        payload[33] = self.sca << 5 | self.hop;
        Ok((u16::from_le_bytes([flags, 34]), payload))
    }

    pub(crate) fn validate_link_parameters(self) -> Result<(), ConnectError> {
        validate_channel_plan(self.channel_map, self.hop)?;
        validate_data_access_address(self.access_address)?;
        if self.crc_init > 0x00ff_ffff {
            return Err(ConnectError::CrcInit);
        }
        if self.sca > 7 {
            return Err(ConnectError::SleepClockAccuracy);
        }
        Ok(())
    }

    /// Prepare the matching `FR802x` hardware initiator from a validated request.
    ///
    /// # Errors
    /// Returns the request validation error, `Header` for an unsupported local
    /// address type, or `Window` for an unsupported hardware window template.
    #[cfg(feature = "radio-initiator")]
    pub fn direct_initiator(
        self,
        scan: super::scanner::PassiveScanWindow,
        peer: [u8; 6],
        peer_random: bool,
    ) -> Result<super::initiator::DirectInitiator, ConnectError> {
        let (header, payload) = self.encode_csa1(peer, peer_random)?;
        if !self.initiator_random || self.initiator[5] & 0xc0 != 0xc0 {
            return Err(ConnectError::Header);
        }
        super::initiator::DirectInitiator::new(scan, header, payload).ok_or(ConnectError::Window)
    }

    /// Schedule the central's first data TX from the actual end of `CONNECT_IND`.
    ///
    /// Use the effective on-air window offset and the selected phase within that
    /// window, both obtained independently of the initiator scheduler hint.
    ///
    /// # Errors
    /// Rejects invalid link timing, an invalid fine counter or a phase outside
    /// the transmitted window.
    #[cfg(feature = "radio-initiator")]
    pub fn first_central_anchor(
        self,
        tx_end: PacketTime,
        effective_window_offset: u16,
        phase_half_us: u16,
    ) -> Result<PacketTime, ConnectError> {
        validate_timing(
            self.window_size,
            effective_window_offset,
            self.interval,
            self.latency,
            self.supervision_timeout,
        )?;
        let phase_half_us = i64::from(phase_half_us);
        if tx_end.fine_countdown > LAST_FINE_COUNT
            || phase_half_us >= i64::from(self.window_size) * HALF_US_PER_CONN_UNIT
        {
            return Err(ConnectError::Window);
        }

        let elapsed_half_us =
            (i64::from(effective_window_offset) + 1) * HALF_US_PER_CONN_UNIT + phase_half_us;
        Ok(tx_end.shift_half_us(elapsed_half_us))
    }

    /// Schedules event 0 from the received `CONNECT_IND` descriptor timestamp.
    #[must_use]
    pub fn first_event(self, received: PacketTime) -> ConnectionEvent {
        let window_half_us = i64::from(self.window_size) * HALF_US_PER_CONN_UNIT;
        let window_start_half_us = CONNECT_IND_AIRTIME_HALF_US
            + (i64::from(self.window_offset) + 1) * HALF_US_PER_CONN_UNIT;
        ConnectionEvent::open_window::<WIDE>(
            received.data_anchor(),
            window_start_half_us,
            window_half_us,
            self.sca,
        )
    }

    /// Schedules a subsequent event after the most recent measured data anchor.
    ///
    /// The elapsed interval count includes missed events. The caller enforces
    /// supervision expiry and programs the event counter for the chosen event.
    #[must_use]
    pub fn event_after(self, anchor: PacketTime, intervals: u16) -> ConnectionEvent {
        let elapsed_half_us =
            i64::from(self.interval) * i64::from(intervals) * HALF_US_PER_CONN_UNIT;
        ConnectionEvent::open_window::<WIDE>(anchor, elapsed_half_us, 0, self.sca)
    }

    /// Encodes the initial control words for the single LE 1M peripheral link.
    ///
    /// Pass the matching hardware link ID and the word-aligned byte offset
    /// of the first TX descriptor in Packet RAM.
    #[must_use]
    pub fn control_words(self, link_id: u8, tx_offset: u16, event: ConnectionEvent) -> [u16; 74] {
        // Allow the four ROM programming half-slots and two extra half-slots.
        super::records::LinkControl {
            access_address: self.access_address,
            crc_init: self.crc_init,
            channel_map: self.channel_map,
            hop: self.hop,
            event_limit: self.interval.saturating_mul(2).saturating_sub(3),
            receive_window: event.receive_window,
            link_id,
            tx_offset,
        }
        .encode()
    }
}

/// Peripheral timing from a legacy `LL_CONNECTION_UPDATE_IND`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ConnectionUpdate<const WIDE: bool = false> {
    /// Connection event counter at which the new timing applies.
    pub instant: u16,
    /// New connection interval in 1.25 ms units.
    pub interval: u16,
    /// New maximum number of connection events the peripheral may skip.
    pub latency: u16,
    /// New supervision timeout in 10 ms units.
    pub supervision_timeout: u16,
    window_size: u8,
    window_offset: u16,
}

impl<const WIDE: bool> ConnectionUpdate<WIDE> {
    /// Decodes the complete control PDU using the last completed event counter.
    ///
    /// # Errors
    ///
    /// Returns a corresponding error for the wrong opcode or length, invalid
    /// link timing or an instant that is outside the forward counter range.
    pub fn decode(indication: &[u8], counter: u16) -> Result<Self, ConnectError> {
        let &[
            0,
            size,
            wo0,
            wo1,
            int0,
            int1,
            lat0,
            lat1,
            to0,
            to1,
            evt0,
            evt1,
        ] = indication
        else {
            return Err(ConnectError::Header);
        };
        let instant = u16::from_le_bytes([evt0, evt1]);
        let distance = instant.wrapping_sub(counter);
        if !(1..0x7fff).contains(&distance) {
            return Err(ConnectError::Instant);
        }
        let window_offset = u16::from_le_bytes([wo0, wo1]);
        let interval = u16::from_le_bytes([int0, int1]);
        let latency = u16::from_le_bytes([lat0, lat1]);
        let supervision_timeout = u16::from_le_bytes([to0, to1]);
        validate_timing(size, window_offset, interval, latency, supervision_timeout)?;
        Ok(Self {
            instant,
            interval,
            latency,
            supervision_timeout,
            window_size: size,
            window_offset,
        })
    }

    /// Schedules the updated receive window from the most recent measured data anchor.
    ///
    /// The old interval and elapsed old intervals locate the event's original
    /// anchor. The update window offset starts at that anchor.
    #[must_use]
    pub fn event_at(
        self,
        anchor: PacketTime,
        old_interval: u16,
        elapsed_old_intervals: u16,
        sca: u8,
    ) -> ConnectionEvent {
        let nominal_delay = (i64::from(old_interval) * i64::from(elapsed_old_intervals)
            + i64::from(self.window_offset))
            * HALF_US_PER_CONN_UNIT;
        let width = i64::from(self.window_size) * HALF_US_PER_CONN_UNIT;
        ConnectionEvent::open_window::<WIDE>(anchor, nominal_delay, width, sca)
    }
}

fn validate_channel_plan(channel_map: [u8; 5], hop: u8) -> Result<(), ConnectError> {
    if channel_map[4] & 0xe0 != 0
        || channel_map
            .iter()
            .map(|byte| byte.count_ones())
            .sum::<u32>()
            < 2
    {
        return Err(ConnectError::ChannelMap);
    }
    if !(5..=16).contains(&hop) {
        return Err(ConnectError::Hop);
    }
    Ok(())
}

fn validate_data_access_address(address: u32) -> Result<(), ConnectError> {
    const ADVERTISING_ADDRESS: u32 = 0x8e89_bed6;
    let [first, second, third, fourth] = address.to_le_bytes();
    // Bit i marks a transition between bits i and i+1. A six-bit
    // window without a transition corresponds to seven consecutive equal bits.
    let transitions = (address ^ (address >> 1)) & 0x7fff_ffff;
    if (address ^ ADVERTISING_ADDRESS).count_ones() <= 1
        || [second, third, fourth] == [first; 3]
        || transitions.count_ones() > 24
        || (transitions >> 26).count_ones() < 2
        || (0..=25).any(|shift| (transitions >> shift).trailing_zeros() >= 6)
    {
        return Err(ConnectError::AccessAddress);
    }
    Ok(())
}

fn validate_timing(
    window_size: u8,
    window_offset: u16,
    interval: u16,
    latency: u16,
    supervision_timeout: u16,
) -> Result<(), ConnectError> {
    if !(6..=3200).contains(&interval) {
        return Err(ConnectError::Interval);
    }
    if !(1..=8).contains(&window_size)
        || u16::from(window_size) >= interval
        || window_offset > interval
    {
        return Err(ConnectError::Window);
    }
    if latency > 499
        || !(10..=3200).contains(&supervision_timeout)
        || u32::from(supervision_timeout) * 8 <= (u32::from(latency) + 1) * u32::from(interval) * 2
    {
        return Err(ConnectError::Supervision);
    }
    Ok(())
}

/// FR802x native timestamp, wrapping every 2²⁸ coarse ticks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PacketTime {
    /// Coarse time in 312.5 us ticks, low 28 bits.
    pub coarse: u32,
    /// Fine countdown within the tick in half-microseconds, 624 down to 0.
    pub fine_countdown: u16,
}

impl PacketTime {
    /// Last fine-counter value at the start of a coarse tick.
    pub const FINE_AT_BOUNDARY: u16 = LAST_FINE_COUNT;

    /// Elapsed half-microseconds since the last coarse tick boundary.
    #[must_use]
    pub const fn elapsed_half_us(self) -> u16 {
        LAST_FINE_COUNT.saturating_sub(self.fine_countdown)
    }

    /// Corrects a 1M data RX timestamp to the central's packet-start anchor.
    ///
    /// Pass the first CRC-valid data PDU timestamp for the connection event.
    #[must_use]
    pub fn data_anchor(self) -> Self {
        self.data_anchor_for_phy(false)
    }

    /// Corrects the first valid data timestamp for the RX PHY of this event.
    /// LE 2M receives the preamble and access address in 24 us, plus 6 us RX delay.
    #[must_use]
    pub fn data_anchor_for_phy(self, rx_two_m: bool) -> Self {
        self.shift_half_us(if rx_two_m {
            -60
        } else {
            -RX_TIMESTAMP_DELAY_HALF_US
        })
    }

    fn shift_half_us(self, half_us: i64) -> Self {
        let fine_elapsed = i64::from(LAST_FINE_COUNT) - i64::from(self.fine_countdown) + half_us;
        let coarse = (i64::from(self.coarse) + fine_elapsed.div_euclid(HALF_US_PER_TICK))
            & i64::from(CLOCK_MASK);
        let [a, b, c, d, ..] = coarse.to_le_bytes();
        Self {
            coarse: u32::from_le_bytes([a, b, c, d]),
            fine_countdown: LAST_FINE_COUNT
                - low_halfword(fine_elapsed.rem_euclid(HALF_US_PER_TICK)),
        }
    }
}

/// Maximum data PDU fitting a direction's negotiated octets, time and current PHY.
/// The link runs unencrypted. The scheduler reserves up to four extra MIC
/// octets within the time bound, as the FR8029D ROM event allocator does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataAirtime {
    octets: u8,
    microseconds: u16,
}

impl DataAirtime {
    /// Computes the bound for LE 1M (one preamble octet) or LE 2M (two).
    #[must_use]
    pub fn new(octets: u16, time: u16, two_m: bool) -> Self {
        let (overhead, us_per_octet) = if two_m { (11, 4) } else { (10, 8) };
        let fits = (time / us_per_octet).saturating_sub(overhead);
        let octets = octets.min(fits).min(251);
        Self {
            octets: octets.to_le_bytes()[0],
            microseconds: time.min((octets + overhead + 4) * us_per_octet),
        }
    }

    /// Maximum data payload octets on this PHY.
    #[must_use]
    pub const fn octets(self) -> u8 {
        self.octets
    }
}

/// Timing for a single receive-first connection event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ConnectionEvent {
    /// When the baseband starts the event and opens RX.
    pub start: PacketTime,
    /// Encoded receive window for control offset 0x1e.
    pub receive_window: u16,
    duration_half_us: i64,
}

impl ConnectionEvent {
    fn open_window<const WIDE: bool>(
        anchor: PacketTime,
        nominal_delay: i64,
        nominal_width: i64,
        sca: u8,
    ) -> Self {
        let ppm = LOCAL_SCA_PPM + CENTRAL_SCA_PPM[usize::from(sca & 7)];
        let elapsed = nominal_delay + nominal_width / 2;
        let receive_guard = if WIDE { 2_048 } else { 64 };
        let guard = receive_guard + (elapsed * ppm + 999_999) / 1_000_000;
        let width = nominal_width + 2 * guard;
        Self {
            start: anchor.shift_half_us(nominal_delay - guard),
            receive_window: receive_window_word(width + RECEIVE_TAIL_HALF_US),
            duration_half_us: EVENT_BASE_HALF_US + width,
        }
    }

    /// Shifts this receive window by one interval in 1.25 ms units.
    ///
    /// Preserves the window when no packet has supplied a new anchor.
    #[must_use]
    pub fn one_interval_later(self, interval: u16) -> Self {
        Self {
            start: self
                .start
                .shift_half_us(i64::from(interval) * HALF_US_PER_CONN_UNIT),
            ..self
        }
    }

    /// Replaces the two legacy 328 us data PDUs in the slot reservation.
    /// The anchor-listen window and inter-frame turnaround remain unchanged.
    #[must_use]
    pub fn with_data_airtime(self, rx: DataAirtime, tx: DataAirtime) -> Self {
        Self {
            duration_half_us: self.duration_half_us
                + 2 * (i64::from(rx.microseconds) + i64::from(tx.microseconds) - 2 * 328),
            ..self
        }
    }

    /// Encodes the scheduler slot for the connection's control record.
    ///
    /// Pass the word-aligned byte offset of the control record in Packet RAM.
    #[must_use]
    pub fn slot_words(self, control_offset: u16) -> [u16; 8] {
        let duration = if self.duration_half_us < 0x8000 {
            low_halfword((self.duration_half_us + 1) / 2)
        } else {
            0x8000 | low_halfword((self.duration_half_us + HALF_US_PER_TICK) / HALF_US_PER_TICK)
        };
        super::records::connection_slot(
            self.start.coarse,
            self.start.fine_countdown,
            control_offset,
            duration,
        )
    }
}

fn receive_window_word(half_us: i64) -> u16 {
    if half_us + 1 < 0x8000 {
        low_halfword((half_us + 3) / 4)
    } else {
        let microseconds = (half_us + 1) / 2;
        0x8000 | low_halfword((microseconds + 624) / 625)
    }
}

fn low_halfword(value: i64) -> u16 {
    let [lo, hi, ..] = value.to_le_bytes();
    u16::from_le_bytes([lo, hi])
}
