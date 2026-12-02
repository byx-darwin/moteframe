//! Exercise the production cold sequence at a byte-addressable MMIO boundary.
#![cfg(feature = "radio-registers")]
use fr802x_common::radio::{self, PACKET_RAM, trim::RadioTrim};
use std::cell::RefCell;
use std::collections::BTreeMap;

#[path = "../src/radio/cold.rs"]
mod cold;

const BASEBAND: usize = 0x4000_0000;
const MODEM: usize = 0x500a_0000;
const SOC_CLOCK: usize = 0xe005_300c;
const CLOCK_GATES: [usize; 5] = [
    SOC_CLOCK,
    0xe005_3024,
    0xe005_5000,
    0xe005_5004,
    0xe005_5008,
];
#[derive(Default)]
struct Bus {
    bytes: BTreeMap<usize, u8>,
    writes: Vec<usize>,
}
thread_local! { static BUS: RefCell<Bus> = RefCell::default(); }
fn check_clock(bus: &Bus, address: usize) {
    if (MODEM..MODEM + 0x400).contains(&address) {
        assert_ne!(
            bus.bytes.get(&SOC_CLOCK).copied().unwrap_or_default() & 0x40,
            0,
            "modem access with parent APB0 gate closed"
        );
    }
}

fn read8(address: usize) -> u8 {
    BUS.with_borrow(|bus| {
        check_clock(bus, address);
        bus.bytes.get(&address).copied().unwrap_or_default()
    })
}
fn read32(address: usize) -> u32 {
    u32::from_le_bytes(core::array::from_fn(|i| read8(address + i)))
}
fn write8(address: usize, value: u8) {
    BUS.with_borrow_mut(|bus| {
        check_clock(bus, address);
        bus.writes.push(address);
        bus.bytes.insert(address, value);
    });
}
fn write32(address: usize, value: u32) {
    // The fixture models the core acknowledging its reset.
    let value = if address == BASEBAND && value == 1 << 31 {
        0
    } else {
        value
    };
    for (i, b) in value.to_le_bytes().into_iter().enumerate() {
        write8(address + i, b);
    }
}
fn unit() -> RadioTrim {
    RadioTrim {
        kvco: 3,
        synthesizer_trim: 0x12,
        rx_bias_trim: 0x11,
        rx_dc: [0x21; 32],
        tx_modulation_scale: 0x800,
        tx_modulation_current: 32,
        tx_power_steps: [1; 16],
    }
}
fn seed(id: u32, pa: u8, bridge: u32) {
    BUS.replace(Bus::default());
    for (reg, value) in CLOCK_GATES.into_iter().zip([bridge, 4, 0x48, 8, 0x10]) {
        write32(reg, value);
    }
    write32(BASEBAND + 4, id);
    BUS.with_borrow_mut(|bus| {
        bus.bytes.insert(MODEM + 0x5f, pa);
        bus.writes.clear();
    });
}

#[test]
fn unsupported_frontend_leaves_clock_tree_and_modem_as_found() {
    for (id, pa, error) in [(0x1949_1000, 0, 14), (0x1949_1001, 0x80, 17)] {
        for bridge in [2, 0x42] {
            seed(id, pa, bridge);
            assert_eq!(cold::start::<true>(&unit(), 0x012a_00c0), Err(error));
            assert_eq!(CLOCK_GATES.map(read32), [bridge, 4, 0x48, 8, 0x10]);
            assert!(BUS.with_borrow(|bus| bus.writes.iter().all(|a| *a >= 0xe000_0000)));
        }
    }
}

#[test]
fn accepted_frontend_installs_both_banks_unit_offsets_and_board_timing() {
    seed(0x1949_1001, 0, 2);
    assert_eq!(cold::start::<true>(&unit(), 0x012a_00c0), Ok(()));
    assert_eq!(read32(BASEBAND + 0xe0), 0x012a_00c0);
    assert_eq!((read8(MODEM + 0x19c), read8(MODEM + 0x62)), (0x33, 0x11));
    assert_eq!((read8(MODEM + 0x1a7), read8(MODEM + 0x1af)), (32, 32));
    assert_eq!(read32(MODEM + 0x1b0) & 0xffff, 0x44f);
    assert_eq!(read32(MODEM + 0x1c0) & 0xffff, 0x87e);
    assert_eq!((read8(MODEM + 0x247), read8(MODEM + 0x266)), (0x21, 0x21));
    assert_eq!(read8(PACKET_RAM + 0x100 + 39), 78);
    assert_eq!(read32(BASEBAND), 0x0010_0707);
}
