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

thread_local! {
    static RAM: RefCell<[u8; 0x4000]> = const { RefCell::new([0; 0x4000]) };
    static EVENT_CLOCK: Cell<Option<u32>> = const { Cell::new(None) };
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

    pub(super) fn submit_slot(slot: u32, words: &[u16; 8]) {
        write_record(exchange_slot(slot), words);
        write32(SUBMIT, 0x8000_0000 | slot);
    }

    pub(super) fn set_rx_queue(_: u16) {}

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
        payload: [0; 34],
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
