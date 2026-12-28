//! Exercises the board transport with a scripted baseband register boundary.
#![cfg(feature = "ble-gatt-probe")]

use ble_controller::{
    Advertisement, AdvertisingData, AdvertisingParameters, LinkBackend, RandomAddress,
};
use fr8029d_bringup::advertising::status_slot;
use fr8029d_bringup::connection::PacketTime;
use std::cell::{Cell, RefCell};

#[path = "../src/connect_probe.rs"]
mod connect_probe;
#[allow(
    dead_code,
    reason = "The standalone link probe is not part of the GATT backend"
)]
#[path = "../src/connect_radio.rs"]
mod connect_radio;
#[path = "../src/gatt_board_radio.rs"]
mod gatt_board_radio;

const CLOCK_MASK: u32 = fr8029d_bringup::advertising::CLOCK_MASK;
const SLOT_LEAD_TICKS: u32 = 12;
const PACKET_RAM: usize = 0x4001_0000;
const SUBMIT: usize = 0x4000_0110;
const IRQ_STATUS: usize = 0x4000_001c;
const IRQ_ACK: usize = 0x4000_0020;
const EVENT_STATUS: usize = 0x4000_0024;
const IRQ_EVENT_END: u32 = 1 << 15;

#[cfg(feature = "ble-gatt-dle")]
static DLE_SESSION: std::sync::Mutex<()> = std::sync::Mutex::new(());

thread_local! {
    // Packet RAM is per test thread, but the SWD counters in the real transport
    // are shared. Keep their lease across reconnects, through the last ACK read.
    #[cfg(feature = "ble-gatt-dle")]
    static DLE_LEASE: std::sync::MutexGuard<'static, ()> =
        DLE_SESSION.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    static RAM: RefCell<[u8; 0x4000]> = const { RefCell::new([0; 0x4000]) };
    static EVENT_CLOCK: Cell<Option<u32>> = const { Cell::new(None) };
    static PREPARED_AT: Cell<Option<(usize, u32)>> = const { Cell::new(None) };
    static COMPLETED_SLOT: Cell<Option<u32>> = const { Cell::new(None) };
    #[cfg(feature = "fr8026d-backend")]
    static COLD_STARTS: Cell<u32> = const { Cell::new(0) };
    static SUBMITTED_SLOTS: Cell<u32> = const { Cell::new(0) };
    static DIAGNOSTICS: Cell<[u32; 64]> = const { Cell::new([0; 64]) };
}

#[allow(
    clippy::unnecessary_wraps,
    reason = "Matches the hardware clock interface"
)]
fn clock() -> Option<u32> {
    Some(EVENT_CLOCK.get().unwrap_or(0))
}

fn read32(address: usize) -> u32 {
    if address >= PACKET_RAM {
        return u32::from(test_halfword(address)) | (u32::from(test_halfword(address + 2)) << 16);
    }
    if EVENT_CLOCK.get().is_some() {
        return match (address, COMPLETED_SLOT.get()) {
            (IRQ_STATUS, Some(_)) => IRQ_EVENT_END,
            (EVENT_STATUS, Some(slot)) => 2 | (slot << 24),
            _ => 0,
        };
    }
    // A slot with no completion still owns the scheduler until reset.
    u32::from(address == 0x4000_0010 && SUBMITTED_SLOTS.get() > 1) << 16
}

fn write32(address: usize, _: u32) {
    if address == IRQ_ACK {
        COMPLETED_SLOT.set(None);
    }
    if address == SUBMIT {
        SUBMITTED_SLOTS.set(SUBMITTED_SLOTS.get() + 1);
    }
}
fn write8(address: usize, value: u8) {
    RAM.with_borrow_mut(|ram| ram[address - PACKET_RAM] = value);
}
fn read8(address: usize) -> u8 {
    RAM.with_borrow(|ram| ram[address - PACKET_RAM])
}
fn test_halfword(address: usize) -> u16 {
    u16::from_le_bytes([read8(address), read8(address + 1)])
}
fn test_set_halfword(address: usize, value: u16) {
    let [low, high] = value.to_le_bytes();
    write8(address, low);
    write8(address + 1, high);
}
fn write_record(address: usize, words: &[u16]) {
    if let Some((record, now)) = PREPARED_AT.get()
        && address == record
    {
        PREPARED_AT.set(None);
        EVENT_CLOCK.set(Some(now));
    }
    for (i, word) in words.iter().enumerate() {
        test_set_halfword(address + i * 2, *word);
    }
}
fn diagnostic(index: usize, value: u32) {
    let mut words = DIAGNOSTICS.get();
    words[index] = value;
    DIAGNOSTICS.set(words);
}
fn increment(index: usize) {
    diagnostic(index, DIAGNOSTICS.get()[index].saturating_add(1));
}

fn exchange_slot(slot: u32) -> usize {
    PACKET_RAM + slot as usize * 16
}

mod radio_hardware {
    use super::{
        EVENT_STATUS, IRQ_ACK, IRQ_EVENT_END, IRQ_STATUS, PACKET_RAM, SUBMIT, exchange_slot, read8,
        read32, test_halfword, test_set_halfword, write_record, write8, write32,
    };

    pub(super) fn packet_byte(address: usize) -> u8 {
        read8(address)
    }

    pub(super) fn packet_word(address: usize) -> u32 {
        read32(address)
    }

    pub(super) fn packet_halfword(address: usize) -> u16 {
        test_halfword(address)
    }

    pub(super) fn set_packet_byte(address: usize, value: u8) {
        write8(address, value);
    }

    pub(super) fn set_packet_halfword(address: usize, value: u16) {
        test_set_halfword(address, value);
    }

    pub(super) fn set_phy(control: u16, rates: u8) {
        let address = PACKET_RAM + usize::from(control) + 6;
        test_set_halfword(
            address,
            fr8029d_chip::radio::phy_control_word(test_halfword(address), rates),
        );
    }

    pub(super) fn scheduler_fault() -> Option<u32> {
        (read32(0x4000_0010) & (1 << 16) != 0).then(|| read32(0x4000_0060))
    }

    pub(super) fn take_event_end() -> Option<u32> {
        if read32(IRQ_STATUS) & IRQ_EVENT_END == 0 {
            return None;
        }
        let status = read32(EVENT_STATUS);
        write32(IRQ_ACK, IRQ_EVENT_END);
        Some(status)
    }

    #[cfg(feature = "ble-central-board")]
    pub(super) fn arm_slot(slot: u32) {
        write32(SUBMIT, 0x8000_0000 | slot);
    }

    pub(super) fn submit_slot(slot: u32, words: &[u16; 8]) {
        write_record(exchange_slot(slot), words);
        write32(SUBMIT, 0x8000_0000 | slot);
    }

    #[cfg(feature = "ble-central-board")]
    pub(super) struct CentralTx(usize);

    #[cfg(feature = "ble-central-board")]
    pub(super) fn central_transmit(header: u8, payload: &[u8]) -> Option<CentralTx> {
        use fr8029d_chip::radio::records::*;
        let offset = (test_halfword(PACKET_RAM + usize::from(CONNECTION_CONTROL) + LINK_TX_HEAD)
            & TX_LINK_MASK)
            * 4;
        let descriptor = PACKET_RAM + usize::from(offset);
        let state = test_halfword(descriptor);
        if !matches!(offset, TX_OFFSET | SCAN_TX_OFFSET) || state & TX_DONE == 0 {
            return None;
        }
        for (i, byte) in payload.iter().copied().enumerate() {
            write8(PACKET_RAM + usize::from(TX_PAYLOAD_OFFSET) + i, byte);
        }
        test_set_halfword(
            descriptor + TX_HEADER,
            u16::from_le_bytes([header, u8::try_from(payload.len()).ok()?]),
        );
        test_set_halfword(descriptor + TX_PAYLOAD, TX_PAYLOAD_OFFSET);
        test_set_halfword(descriptor, state & !TX_DONE);
        Some(CentralTx(descriptor))
    }

    #[cfg(feature = "ble-central-board")]
    pub(super) fn central_acknowledged(tx: &CentralTx) -> bool {
        test_halfword(tx.0) & fr8029d_chip::radio::records::TX_DONE != 0
    }

    #[cfg(feature = "ble-central-board")]
    #[allow(
        clippy::unnecessary_wraps,
        reason = "Matches the fallible hardware entropy interface"
    )]
    pub(super) fn central_random(seed: &mut [u8; 8]) -> Result<(), u32> {
        *seed = [0x70, 0x83, 0x32, 0x9a, 0x9a, 0x78, 0x56, 6];
        Ok(())
    }

    pub(super) fn set_rx_queue(_: u16) {
        // Receiver::start installs the ring before any Link::start can reset DLE.
        #[cfg(feature = "ble-gatt-dle")]
        super::DLE_LEASE.with(|_| {});
    }

    #[allow(clippy::unnecessary_wraps, reason = "Mocks the fallible radio startup")]
    pub(super) fn initialize() -> Result<(), u32> {
        #[cfg(feature = "fr8026d-backend")]
        super::COLD_STARTS.set(super::COLD_STARTS.get() + 1);
        Ok(())
    }

    #[allow(
        clippy::unnecessary_wraps,
        reason = "Mocks the fallible baseband reset"
    )]
    pub(super) fn configure_baseband() -> Result<(), u32> {
        super::SUBMITTED_SLOTS.set(0);
        Ok(())
    }
}

mod gatt_board_time {
    pub(super) fn rebase_clock(_: u32) {}
}

#[cfg(feature = "ble-gatt-event-driven")]
mod gatt_board_wake {
    use fr8029d_bringup::wake::RadioDeadline;

    pub(super) fn set_radio_deadline(_: Option<RadioDeadline>) {}
    pub(super) fn record_connection_lead(_: u32) {}
}

#[test]
fn board_offers_two_m_unless_explicitly_fixed_to_one_m() {
    assert_eq!(
        gatt_board_radio::Radio::new().supports_two_m(),
        !cfg!(feature = "ble-gatt-1m-only")
    );
}

#[test]
#[allow(clippy::unwrap_used, reason = "Unexpected radio fixture failure")]
fn reset_recovers_the_radio_after_an_advertising_slot_never_completes() {
    let mut radio = gatt_board_radio::Radio::new();
    let advertisement = Advertisement::new(
        RandomAddress::new(gatt_board_radio::GATT_ADDRESS).unwrap(),
        AdvertisingParameters::new(160, 160, 7).unwrap(),
        AdvertisingData::new(b"\x02\x01\x06\x0a\x09FR29-GAT2").unwrap(),
        AdvertisingData::new(&[]).unwrap(),
    );
    radio.reset().unwrap();
    radio.advertise(&advertisement).unwrap();
    assert!(radio.poll().unwrap().is_none());

    assert_eq!(radio.reset(), Ok(()));
    assert_eq!(radio.advertise(&advertisement), Ok(()));
    assert!(radio.poll().unwrap().is_none());
    assert!(radio.poll().unwrap().is_none());
}

#[test]
fn connect_request_diagnostics_distinguish_hardware_and_decoder_rejections() {
    let advertiser = gatt_board_radio::GATT_ADDRESS;
    let mut packet = connect_probe::Packet {
        header: 0x2285,
        status: 1,
        time: PacketTime {
            coarse: 50,
            fine_countdown: 400,
        },
        link_id: 0,
        #[cfg(feature = "ble-central-board")]
        phy: 0,
        payload: [0; connect_probe::PACKET_BYTES],
    };
    packet.payload[6..12].copy_from_slice(&advertiser);
    packet.payload[19] = 3;
    packet.payload[22] = 24;
    packet.payload[26] = 72;
    packet.payload[28] = 3;
    packet.payload[33] = 5;

    assert!(connect_probe::Receiver::inspect_advertisement(&packet, advertiser).is_none());
    assert_eq!(&DIAGNOSTICS.get()[36..39], &[1, 0, 1]);
    packet.status = 0;
    packet.payload[6] ^= 1;
    assert!(connect_probe::Receiver::inspect_advertisement(&packet, advertiser).is_none());
    assert_eq!(&DIAGNOSTICS.get()[36..39], &[1, 1, 0x8000_0002]);
    packet.payload[6] ^= 1;
    assert!(connect_probe::Receiver::inspect_advertisement(&packet, advertiser).is_some());
    assert_eq!(DIAGNOSTICS.get()[17], 1);
}

#[cfg(all(feature = "ble-gatt-mac-probe", not(feature = "ble-gatt-freertos")))]
#[test]
fn bare_mac_probe_uses_the_full_legacy_data_payload() {
    assert_eq!(gatt_board_radio::Radio::new().max_acl_fragment_len(), 27);
}

#[cfg(feature = "ble-gatt-dle")]
#[test]
#[allow(clippy::unwrap_used, reason = "Propagate fixture and worker failures")]
fn parallel_links_cannot_reset_another_radios_dle_observations() {
    use connect_probe::Receiver;

    // Keep the first fixture alive until the second observes contention.
    // Join the second only after the first test thread has released the bank.
    let first = std::thread::spawn(|| {
        let _radio = Receiver::start();
        let (send, recv) = std::sync::mpsc::channel();
        let next = std::thread::spawn(move || {
            let busy = matches!(
                DLE_SESSION.try_lock(),
                Err(std::sync::TryLockError::WouldBlock)
            );
            send.send(busy).unwrap();
            let _radio = Receiver::start();
        });
        let busy = recv.recv().unwrap();
        (next, busy)
    });
    let (next, busy) = first.join().unwrap();
    next.join().unwrap();
    assert!(busy);
}

#[cfg(feature = "ble-gatt-dle")]
#[test]
fn board_offers_full_length_only_when_enabled_and_keeps_rx_queue_compact() {
    assert!(gatt_board_radio::Radio::new().supports_data_length());
    assert_eq!(gatt_board_radio::Radio::new().max_acl_fragment_len(), 27);
    assert!(size_of::<gatt_board_radio::Radio>() < 1024);
}

#[cfg(all(
    feature = "mic1-acquisition",
    feature = "ble-gatt-freertos",
    feature = "ble-gatt-xip",
    not(feature = "ble-gatt-dle")
))]
#[test]
fn short_mic1_rtos_xip_uses_the_sram_trial_link_profile() {
    assert_eq!(gatt_board_radio::Radio::new().max_acl_fragment_len(), 15);
    assert_eq!(
        gatt_board_radio::Radio::new().supports_two_m(),
        !cfg!(feature = "ble-gatt-1m-only")
    );
}

#[cfg(feature = "fr8026d-backend")]
#[test]
fn hci_resets_preserve_the_radio_initialized_before_host_startup() -> Result<(), u32> {
    radio_hardware::initialize()?;
    let mut radio = gatt_board_radio::Radio::after_cold_start();
    for _ in 0..2 {
        radio.reset()?;
    }
    assert_eq!(COLD_STARTS.get(), 1);
    // This fixture's identity must install the FR26 advertiser on all 3 channels.
    let parameters = AdvertisingParameters::new(160, 160, 7).map_err(|_| 100_u32)?;
    let data = AdvertisingData::new(b"\x02\x01\x06\x0a\x09FR26-GATT").map_err(|_| 101_u32)?;
    let scan = AdvertisingData::new(&[]).map_err(|_| 102_u32)?;
    let mut address = gatt_board_radio::GATT_ADDRESS;
    address[2] = 0x26;
    let address = RandomAddress::new(address).map_err(|_| 103_u32)?;
    radio.advertise(&Advertisement::new(address, parameters, data, scan))?;
    assert_eq!(test_halfword(PACKET_RAM + 0x150 + 10) & 0xff, 0x26);
    Ok(())
}

#[cfg(feature = "ble-central-board")]
#[allow(clippy::unwrap_used, reason = "Unexpected HCI fixture failure")]
mod central_hci {
    use super::*;
    use ble_controller::{Controller, HciController, Version};
    use bt_hci::{
        ControllerToHostPacket,
        controller::Controller as _,
        data::{AclBroadcastFlag, AclPacket, AclPacketBoundary},
        event::EventKind,
        param::ConnHandle,
    };
    use fr8029d_chip::radio::records::{
        CONNECTION_CONTROL, LINK_TX_HEAD, RX_COARSE, RX_FINE_AND_LINK, RX_HEADER, RX_PAYLOAD,
        RX_READY, RX_STATUS, SCAN_TX_OFFSET, TX_DONE, TX_HEADER, TX_OFFSET, TX_PAYLOAD_OFFSET,
        rx_descriptor_address,
    };
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };

    const LOCAL: [u8; 6] = [1, 2, 3, 4, 5, 0xc6];
    const PEER: [u8; 6] = [7, 8, 9, 10, 11, 0xc7];
    const CREATE: [u8; 25] = [
        40, 0, 20, 0, 0, 1, PEER[0], PEER[1], PEER[2], PEER[3], PEER[4], PEER[5], 1, 24, 0, 24, 0,
        0, 0, 72, 0, 0, 0, 4, 0,
    ];

    fn ready<F: Future>(future: F) -> F::Output {
        let mut future = pin!(future);
        match future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("expected immediate HCI completion"),
        }
    }

    fn receive(index: usize, header: u8, status: u16, time: PacketTime, link: u16, payload: &[u8]) {
        let descriptor = rx_descriptor_address(index);
        test_set_halfword(descriptor + RX_STATUS, status);
        test_set_halfword(
            descriptor + RX_HEADER,
            u16::from_le_bytes([header, u8::try_from(payload.len()).unwrap()]),
        );
        for (byte, value) in time.coarse.to_le_bytes().into_iter().enumerate() {
            write8(descriptor + RX_COARSE + byte, value);
        }
        test_set_halfword(
            descriptor + RX_FINE_AND_LINK,
            link << 11 | time.fine_countdown,
        );
        let start = PACKET_RAM + usize::from(test_halfword(descriptor + RX_PAYLOAD));
        for (index, value) in payload.iter().copied().enumerate() {
            write8(start + index, value);
        }
        test_set_halfword(descriptor, test_halfword(descriptor) | RX_READY);
    }

    fn finish_slot(slot: u32, time: u32) {
        let address = exchange_slot(slot);
        test_set_halfword(address, test_halfword(address) & !0x1c | 0x18);
        COMPLETED_SLOT.set(Some(slot));
        EVENT_CLOCK.set(Some(time));
    }

    fn acknowledge(descriptor: u16, next: u16) {
        let address = PACKET_RAM + usize::from(descriptor);
        test_set_halfword(address, test_halfword(address) | TX_DONE);
        test_set_halfword(
            PACKET_RAM + usize::from(CONNECTION_CONTROL) + LINK_TX_HEAD,
            next / 4,
        );
    }

    fn hci() -> HciController<gatt_board_radio::Radio> {
        EVENT_CLOCK.set(Some(40));
        let hci = HciController::new(Controller::new(
            gatt_board_radio::Radio::new(),
            Version::new(8, 0xffff, 1),
        ));
        hci.command(0x0c03, &[]).unwrap();
        hci.command(0x0c01, &u64::MAX.to_le_bytes()).unwrap();
        hci.command(0x2001, &3_u64.to_le_bytes()).unwrap();
        hci.command(0x2005, &LOCAL).unwrap();
        hci
    }

    fn time(coarse: u32) -> PacketTime {
        PacketTime {
            coarse,
            fine_countdown: 400,
        }
    }

    #[cfg(feature = "ble-gatt-dle")]
    #[test]
    fn dual_scan_preserves_rx_phy_before_releasing_the_descriptor() {
        let mut receiver = connect_probe::Receiver::start();
        let descriptor = rx_descriptor_address(0);
        receive(0, 0x40, 0, time(58), 0, &[0; 37]);
        test_set_halfword(descriptor + 6, 1 << 14);
        let packet = receiver.pop().unwrap().unwrap();
        assert_eq!(packet.phy, 1);
        assert_eq!(test_halfword(descriptor) & RX_READY, 0);
    }

    #[test]
    fn hci_scan_reports_the_legacy_pdu_and_stops_cleanly() {
        let hci = hci();
        hci.command(0x200b, &[0, 40, 0, 20, 0, 1, 0]).unwrap();
        hci.command(0x200c, &[1, 0]).unwrap();
        hci.service().unwrap();
        assert_eq!(test_halfword(PACKET_RAM + 0x150), 0x020a);
        assert_eq!(test_halfword(PACKET_RAM + 0x174), 0);
        let mut payload = [0; 37];
        payload[..6].copy_from_slice(&PEER);
        payload[6..].fill(0xef);
        receive(0, 0x40, 0, time(58), 0, &payload);
        finish_slot(0, 94);
        hci.service().unwrap();
        let mut buffer = hci.alloc_buf().unwrap();
        let ControllerToHostPacket::Event(report) = ready(hci.read(&mut buffer)).unwrap() else {
            panic!("missing advertising report");
        };
        assert_eq!(report.kind, EventKind::Le);
        assert_eq!(report.data[..4], [2, 1, 0, 1]);
        assert_eq!(&report.data[4..10], &PEER);
        assert_eq!(report.data[10], 31);
        assert_eq!(&report.data[11..42], &payload[6..]);
        assert_eq!(report.data[42], 127);
        hci.command(0x200c, &[0, 0]).unwrap();
        assert!(hci.radio_quiet().unwrap());
    }

    #[test]
    fn passive_scan_timeout_discards_stale_rx_and_reports_the_next_peer() {
        let hci = hci();
        hci.command(0x200b, &[0, 40, 0, 20, 0, 1, 0]).unwrap();
        hci.command(0x200c, &[1, 0]).unwrap();
        hci.service().unwrap();
        receive(0, 0x40, 0, time(75), 0, &LOCAL);
        EVENT_CLOCK.set(Some(240));
        hci.service().unwrap();
        hci.service().unwrap();
        assert_eq!(test_halfword(rx_descriptor_address(0)) & RX_READY, 0);
        assert_eq!(test_halfword(PACKET_RAM + 0x150), 0x020a);
        assert_eq!(SUBMITTED_SLOTS.get(), 1);
        receive(0, 0x40, 0, time(276), 0, &PEER);
        finish_slot(0, 315);
        hci.service().unwrap();
        let mut buffer = hci.alloc_buf().unwrap();
        let ControllerToHostPacket::Event(report) = ready(hci.read(&mut buffer)).unwrap() else {
            panic!("missing post-timeout advertising report");
        };
        assert_eq!(report.kind, EventKind::Le);
        assert_eq!(&report.data[4..10], &PEER);
    }

    #[test]
    fn passive_scan_timeout_still_allows_maintenance_advertising() {
        let hci = hci();
        hci.command(0x200b, &[0, 40, 0, 20, 0, 1, 0]).unwrap();
        hci.command(0x200c, &[1, 0]).unwrap();
        hci.service().unwrap();
        EVENT_CLOCK.set(Some(240));
        hci.service().unwrap();
        hci.command(0x200c, &[0, 0]).unwrap();
        assert!(hci.radio_quiet().unwrap());
        enable_peripheral_advertising(&hci);
        assert!(!hci.radio_quiet().unwrap());
    }

    #[test]
    fn expired_initiator_record_is_rebuilt_before_hardware_owns_it() {
        let hci = hci();
        hci.command(0x200d, &CREATE).unwrap();
        // Record preparation runs past the requested start.
        PREPARED_AT.set(Some((PACKET_RAM + usize::from(TX_OFFSET), 90)));
        hci.service().unwrap();
        for _ in 0..3 {
            hci.service().unwrap();
        }
        assert_eq!(SUBMITTED_SLOTS.get(), 1);
        let start = read32(exchange_slot(0) + 2);
        assert!((2..=32).contains(&start.wrapping_sub(90)));
    }

    #[test]
    fn expired_slot_record_is_not_published_to_the_scheduler() {
        let hci = hci();
        hci.command(0x200d, &CREATE).unwrap();
        PREPARED_AT.set(Some((exchange_slot(0), 90)));
        hci.service().unwrap();
        for _ in 0..3 {
            hci.service().unwrap();
        }
        assert_eq!(SUBMITTED_SLOTS.get(), 1);
        let start = read32(exchange_slot(0) + 2);
        assert!((2..=32).contains(&start.wrapping_sub(90)));
    }

    #[test]
    fn first_data_context_is_ready_before_initiating_and_e0_is_armed_on_return() {
        let hci = hci();
        hci.command(0x200d, &CREATE).unwrap();
        hci.service().unwrap();
        let control = PACKET_RAM + usize::from(CONNECTION_CONTROL);
        assert_eq!(test_halfword(control + LINK_TX_HEAD), TX_OFFSET / 4);
        receive(0, 0x40, 0, time(58), 0, &PEER);
        acknowledge(TX_OFFSET, TX_OFFSET);
        finish_slot(0, 90);
        hci.service().unwrap();
        assert_eq!(SUBMITTED_SLOTS.get(), 2);
        assert_eq!(read32(exchange_slot(1) + 2), 96);
    }

    #[test]
    fn central_can_arm_early_enough_for_a_preemptible_host() {
        let hci = hci();
        connect(&hci);
        // At 30 ms interval, the second data event starts at native tick 192.
        EVENT_CLOCK.set(Some(164));
        hci.service().unwrap();
        assert_eq!(SUBMITTED_SLOTS.get(), 3);
        assert_eq!(read32(exchange_slot(2) + 2), 192);
    }

    fn connect(hci: &HciController<gatt_board_radio::Radio>) {
        hci.command(0x200d, &CREATE).unwrap();
        hci.service().unwrap();
        assert_eq!(SUBMITTED_SLOTS.get(), 1);
        receive(0, 0x40, 0, time(58), 0, &PEER);
        acknowledge(TX_OFFSET, TX_OFFSET);
        finish_slot(0, 82);
        hci.service().unwrap();
        EVENT_CLOCK.set(Some(84));
        hci.service().unwrap();
        assert_eq!(read32(exchange_slot(1) + 2), 96);
        receive(1, 1, 0, time(98), 1, &[]);
        finish_slot(1, 104);
        hci.service().unwrap();

        let mut buffer = hci.alloc_buf().unwrap();
        let ControllerToHostPacket::Event(connection) = ready(hci.read(&mut buffer)).unwrap()
        else {
            panic!("missing Central connection event");
        };
        assert_eq!(connection.kind, EventKind::Le);
        assert_eq!(&connection.data[..6], &[1, 0, 1, 0, 0, 1]);
        assert_eq!(&connection.data[6..12], &PEER);
    }

    #[cfg(feature = "ble-gatt-dle")]
    #[test]
    fn central_drops_oversize_and_wrong_phy_without_losing_the_next_legacy_frame() {
        let hci = hci();
        connect(&hci);
        EVENT_CLOCK.set(Some(180));
        hci.service().unwrap();

        // The maintenance role supports 251 bytes, but Central only accepts 1M and 27.
        let mut notification = [0x55; 27];
        notification[..7].copy_from_slice(&[23, 0, 4, 0, 0x1b, 1, 0]);
        receive(2, 2, 0, time(193), 1, &[0xff; 28]);
        receive(3, 2, 0, time(194), 1, &[3, 0, 4, 0, 3, 23, 0]);
        test_set_halfword(rx_descriptor_address(3) + 6, 1 << 14);
        receive(4, 2, 0, time(195), 1, &notification);
        finish_slot(2, 200);
        hci.service().unwrap();
        let mut buffer = hci.alloc_buf().unwrap();
        let ControllerToHostPacket::Acl(packet) = ready(hci.read(&mut buffer)).unwrap() else {
            panic!("expected the valid legacy notification");
        };
        assert_eq!(packet.data(), notification);
        for index in 2..=4 {
            assert_eq!(test_halfword(rx_descriptor_address(index)) & RX_READY, 0);
        }
    }

    #[test]
    fn central_acl_waits_for_baseband_ack_and_disconnect_releases_the_radio() {
        let hci = hci();
        connect(&hci);
        let mut buffer = hci.alloc_buf().unwrap();
        let l2cap_request = [3, 0, 4, 0, 2, 23, 0];
        let l2cap_response = [3, 0, 4, 0, 3, 23, 0];
        ready(hci.write_acl_data(&AclPacket::new(
            ConnHandle::new(1),
            AclPacketBoundary::FirstNonFlushable,
            AclBroadcastFlag::PointToPoint,
            &l2cap_request,
        )))
        .unwrap();
        hci.service().unwrap();
        assert_eq!(
            test_halfword(PACKET_RAM + usize::from(TX_OFFSET) + TX_HEADER),
            0x0702
        );
        let tx_payload = PACKET_RAM + usize::from(TX_PAYLOAD_OFFSET);
        assert_eq!(
            std::array::from_fn(|i| read8(tx_payload + i)),
            l2cap_request
        );
        assert_eq!(
            test_halfword(PACKET_RAM + usize::from(TX_OFFSET)) & TX_DONE,
            0
        );

        {
            let mut read = pin!(hci.read(&mut buffer));
            assert!(
                read.as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending()
            );
        }
        EVENT_CLOCK.set(Some(180));
        hci.service().unwrap();
        assert_eq!(SUBMITTED_SLOTS.get(), 3);
        receive(2, 2, 0x40, time(195), 1, &[0xff]);
        receive(3, 2, 0, time(196), 1, &l2cap_response);
        acknowledge(TX_OFFSET, SCAN_TX_OFFSET);
        finish_slot(2, 200);
        hci.service().unwrap();

        let mut completions = 0;
        let mut responses = 0;
        for _ in 0..2 {
            match ready(hci.read(&mut buffer)).unwrap() {
                ControllerToHostPacket::Event(event) => {
                    assert_eq!(event.kind, EventKind::NumberOfCompletedPackets);
                    completions += 1;
                }
                ControllerToHostPacket::Acl(packet) => {
                    assert_eq!(packet.data(), l2cap_response);
                    responses += 1;
                }
                _ => panic!("unexpected HCI packet"),
            }
        }
        assert_eq!((completions, responses), (1, 1));

        hci.command(0x0406, &[1, 0, 0x13]).unwrap();
        hci.service().unwrap();
        assert_eq!(
            test_halfword(PACKET_RAM + usize::from(SCAN_TX_OFFSET) + TX_HEADER),
            0x0203
        );
        assert_eq!([read8(tx_payload), read8(tx_payload + 1)], [2, 0x13]);
        assert!(!hci.radio_quiet().unwrap());
        EVENT_CLOCK.set(Some(276));
        hci.service().unwrap();
        receive(4, 2, 0, time(290), 1, &l2cap_response);
        acknowledge(SCAN_TX_OFFSET, TX_OFFSET);
        finish_slot(3, 294);
        hci.service().unwrap();
        let mut buffer = hci.alloc_buf().unwrap();
        let ControllerToHostPacket::Event(disconnected) = ready(hci.read(&mut buffer)).unwrap()
        else {
            panic!("missing HCI disconnection");
        };
        assert_eq!(disconnected.kind, EventKind::DisconnectionComplete);
        assert!(hci.radio_quiet().unwrap());
        hci.command(0x200b, &[0, 40, 0, 20, 0, 1, 0]).unwrap();
        hci.command(0x200c, &[1, 0]).unwrap();
        hci.service().unwrap();
        assert_eq!(test_halfword(PACKET_RAM + 0x150), 0x020a);
    }

    #[test]
    fn no_peer_reports_initiation_timeout_and_frees_the_scheduler() {
        let hci = hci();
        hci.command(0x200d, &CREATE).unwrap();
        hci.service().unwrap();
        finish_slot(0, 94);
        hci.service().unwrap();
        EVENT_CLOCK.set(Some(9_640));
        hci.service().unwrap();
        let mut buffer = hci.alloc_buf().unwrap();
        let ControllerToHostPacket::Event(failed) = ready(hci.read(&mut buffer)).unwrap() else {
            panic!("missing initiation timeout");
        };
        assert_eq!(failed.kind, EventKind::Le);
        assert_eq!(failed.data[..2], [1, 0x3e]);
        assert!(hci.radio_quiet().unwrap());
        hci.command(0x200d, &CREATE).unwrap();
    }

    fn enable_peripheral_advertising(hci: &HciController<gatt_board_radio::Radio>) {
        hci.command(0x2005, &gatt_board_radio::gatt_address())
            .unwrap();
        hci.command(0x2006, &[160, 0, 160, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 7, 0])
            .unwrap();
        #[cfg(not(feature = "ble-gatt-ota-ab"))]
        let data = &b"\x02\x01\x06\x0a\x09FR29-GAT2"[..];
        #[cfg(feature = "ble-gatt-ota-ab")]
        let data = &gatt_board_radio::OTA_ADVERTISING_DATA[..];
        let mut hci_data = [0; 32];
        hci_data[0] = u8::try_from(data.len()).unwrap();
        hci_data[1..=data.len()].copy_from_slice(data);
        hci.command(0x2008, &hci_data).unwrap();
        hci.command(0x200a, &[1]).unwrap();
    }

    #[test]
    fn cancelling_create_allows_peripheral_advertising_then_scanning() {
        let hci = hci();
        hci.command(0x200d, &CREATE).unwrap();
        hci.service().unwrap();
        receive(0, 0x40, 0, time(58), 0, &PEER);
        hci.command(0x200e, &[]).unwrap();
        let mut buffer = hci.alloc_buf().unwrap();
        let ControllerToHostPacket::Event(cancelled) = ready(hci.read(&mut buffer)).unwrap() else {
            panic!("missing initiation cancellation");
        };
        assert_eq!(cancelled.kind, EventKind::Le);
        assert_eq!(cancelled.data[..2], [1, 2]);
        assert!(hci.radio_quiet().unwrap());
        enable_peripheral_advertising(&hci);
        assert!(!hci.radio_quiet().unwrap());
        hci.command(0x200a, &[0]).unwrap();
        assert!(hci.radio_quiet().unwrap());

        hci.command(0x200b, &[0, 40, 0, 20, 0, 1, 0]).unwrap();
        hci.command(0x200c, &[1, 0]).unwrap();
        hci.service().unwrap();
        assert_eq!(test_halfword(rx_descriptor_address(0)) & RX_READY, 0);
    }
}
