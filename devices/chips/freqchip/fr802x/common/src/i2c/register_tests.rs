extern crate std;

use self::std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    rc::Rc,
    vec::Vec,
};
use super::*;
use moteframe_i2c::controller::{Controller, ControllerError};

#[derive(Default)]
struct Chip {
    words: BTreeMap<usize, u32>,
    writes: Vec<(usize, u32)>,
    scripted_reads: BTreeMap<usize, VecDeque<u32>>,
    counter: u32,
    // External low levels independent of the GPIO output enable.
    held_low_b: u32,
    sticky_locks_b: u32,
}

#[derive(Clone, Default)]
struct RegisterFile(Rc<RefCell<Chip>>);

impl RegisterFile {
    fn word(&self, address: usize) -> u32 {
        self.0.borrow().words.get(&address).copied().unwrap_or(0)
    }
}

impl Registers for RegisterFile {
    fn read(&mut self, address: usize) -> u32 {
        let mut chip = self.0.borrow_mut();
        if let Some(value) = chip
            .scripted_reads
            .get_mut(&address)
            .and_then(VecDeque::pop_front)
        {
            return value;
        }
        match address {
            0xe00c_0004 => {
                chip.counter = chip.counter.wrapping_sub(5);
                chip.counter
            }
            0x5011_0004 => chip.words[&0x5011_0000] & !chip.held_low_b,
            0x5003_0018 | 0x5013_0018 => 0x6000, // both controller lines high
            _ => chip.words.get(&address).copied().unwrap_or(0),
        }
    }
    fn write(&mut self, address: usize, value: u32) {
        let mut chip = self.0.borrow_mut();
        chip.writes.push((address, value));
        let locks_b = chip.words.get(&0x5011_0018).copied().unwrap_or(0) & 0xffff;
        let value = match address {
            0x5011_0018 if value & 0x10000 == 0 => return,
            0x5011_0018 => value | chip.sticky_locks_b,
            0x5011_0000 => {
                let old = chip.words.get(&address).copied().unwrap_or(0);
                (old & locks_b) | (value & !locks_b)
            }
            0x5011_0014 => {
                let latch = chip.words.entry(0x5011_0008).or_default();
                *latch &= !(value & !locks_b);
                value
            }
            _ => value,
        };
        chip.words.insert(address, value);
    }
    fn update(&mut self, address: usize, clear: u32, set: u32) {
        let updated = (self.read(address) & !clear) | set;
        self.write(address, updated);
    }
}

#[test]
fn initialization_uses_each_instances_gates_pad_bank_and_controller() {
    let regs = RegisterFile::default();
    regs.0.borrow_mut().words.extend([
        (0xe005_204c, 0xdead_beef), // PB4..7 belong to other peripherals
        (0xe005_2038, 0xffff),      // pull enable
        (0xe005_205c, 0xffff),      // pad open-drain override
        (0x5011_001c, 0xffff),      // GPIO interrupts
    ]);
    let _ = initialize(regs.clone(), Pb0Pb1);
    assert_eq!(regs.word(0xe005_3024), 0x10);
    assert_eq!(regs.word(0xe005_3030), 0x04);
    assert_eq!(regs.word(0xe005_3014), 0x400);
    assert_eq!(regs.word(0xe005_204c), 0xdead_be22);
    assert_eq!(regs.word(0x5003_002c) & 1, 1);
    let _ = initialize(regs.clone(), Pb2Pb3);
    assert_eq!(regs.word(0xe005_3030), 0x24);
    assert_eq!(regs.word(0xe005_204c), 0xdead_2222);
    assert_eq!(regs.word(0x5013_002c) & 1, 1);
    assert_eq!(regs.word(0xe005_2038), 0xfff0);
    assert_eq!(regs.word(0xe005_205c), 0xfff0);
    assert_eq!(regs.word(0x5011_001c), 0xfff0);
    assert_eq!(regs.word(0xe005_2058), 0x0f);
    assert_eq!(regs.word(0x5011_0000), 0x0f);
    assert_eq!(regs.word(0xe005_201c), 0);
    let _ = initialize(regs.clone(), I2c0Pins::Pa0Pa1);
    assert_eq!(regs.word(0xe005_3024), 0x12);
    assert_eq!(regs.word(0xe005_201c), 0x22);
    assert_eq!(regs.word(0xe005_204c), 0xdead_2222);
}

#[test]
fn recovery_pulses_only_the_selected_pins_and_preserves_the_other_controller() {
    let regs = RegisterFile::default();
    let mut first = initialize(regs.clone(), Pb0Pb1);
    let mut second = initialize(regs.clone(), Pb2Pb3);
    // Strand PB3, the second target's SDA. PB0/PB1 remain high.
    regs.0.borrow_mut().held_low_b = 0x08;
    regs.0.borrow_mut().writes.clear();
    assert_eq!(second.recover(), Err(ControllerError::BusStuck));
    let chip = regs.0.borrow();
    let writes = &chip.writes;
    assert_eq!(
        writes
            .iter()
            .filter(|&&(a, v)| a == 0x5011_0000 && v == 0x0b)
            .count(),
        9
    );
    assert!(
        writes
            .iter()
            .filter(|&&(a, _)| a == 0x5011_0000)
            .all(|&(_, v)| v & 3 == 3)
    );
    assert!(
        writes
            .iter()
            .all(|&(a, _)| !(0x5003_0000..0x5003_0030).contains(&a))
    );
    assert!(
        writes
            .iter()
            .filter(|&&(a, _)| a == 0x5011_0014)
            .all(|&(_, v)| v == 0x0c)
    );
    assert!(writes.iter().all(|&(a, _)| a != 0x5011_0010)); // never set a high latch
    drop(chip);
    assert_eq!(regs.word(0xe005_204c), 0x0022);
    assert_eq!(regs.word(0x5011_0000), 0x0f);
    first.recover().unwrap();
    assert_eq!(regs.word(0xe005_204c), 0x0022);
    regs.0.borrow_mut().held_low_b = 0;
    second.recover().unwrap();
    assert_eq!(regs.word(0xe005_204c), 0x2222);
    // Now strand PB1 and ensure the first controller cannot reset I²C1.
    regs.0.borrow_mut().held_low_b = 2;
    regs.0.borrow_mut().writes.clear();
    assert_eq!(first.recover(), Err(ControllerError::BusStuck));
    assert_eq!(regs.word(0xe005_204c), 0x2200);
    let chip = regs.0.borrow();
    assert_eq!(
        chip.writes
            .iter()
            .filter(|&&(a, v)| a == 0x5011_0000 && v == 0x0e)
            .count(),
        9
    );
    assert!(
        chip.writes
            .iter()
            .all(|&(a, _)| !(0x5013_0000..0x5013_0030).contains(&a))
    );
}

#[test]
fn locked_pins_are_released_before_mux_without_unlocking_the_neighbor_bus() {
    let regs = RegisterFile::default();
    regs.0.borrow_mut().words.extend([
        (0x5011_0018, 0xffff),
        (0x5011_0008, 0xffff),
        (0xe005_204c, 0xaaaa_aa22),
    ]);
    let mut second = initialize(regs.clone(), Pb2Pb3);
    assert_eq!(regs.word(0x5011_0018) & 0xffff, 0xfff3);
    assert_eq!(regs.word(0x5011_0008), 0xfff3);
    assert_eq!(regs.word(0x5011_0000), 0x0c);
    let first_mux = regs
        .0
        .borrow()
        .writes
        .iter()
        .position(|&(a, _)| a == 0xe005_204c)
        .unwrap();
    assert!(regs.0.borrow().writes[..first_mux].contains(&(0x5011_0014, 0x0c)));

    regs.0.borrow_mut().words.insert(0x5011_0018, 0xffff);
    regs.0.borrow_mut().held_low_b = 8;
    regs.0.borrow_mut().writes.clear();
    assert_eq!(second.recover(), Err(ControllerError::BusStuck));
    assert_eq!(regs.word(0x5011_0018) & 0xffff, 0xfff3);
    let chip = regs.0.borrow();
    assert_eq!(
        chip.writes
            .iter()
            .filter(|&&(a, v)| a == 0x5011_0000 && v == 8)
            .count(),
        9
    );
    assert_eq!(regs.word(0xe005_204c) & 0xff, 0x22);
}

#[test]
fn failed_unlock_leaves_mux_alone_and_blocks_traffic_until_recovery() {
    let regs = RegisterFile::default();
    regs.0
        .borrow_mut()
        .words
        .extend([(0x5011_0018, 0xf), (0xe005_204c, 0x7722)]);
    regs.0.borrow_mut().sticky_locks_b = 8;
    let mut second = initialize(regs.clone(), Pb2Pb3);
    assert!(second.needs_recovery());
    let address = moteframe_i2c::NormalAddress7::new(0x68).unwrap();
    assert_eq!(
        second.write(address, &[1]),
        Err(ControllerError::RecoveryRequired)
    );
    assert_eq!(second.recover(), Err(ControllerError::BusStuck));
    assert_eq!(regs.word(0xe005_204c), 0x7722);
    assert!(regs.0.borrow().writes.iter().all(|&(a, _)| a != 0xe005_204c
        && a != 0x5011_0000
        && a != 0x5011_0014
        && a != 0x5013_001c));
    regs.0.borrow_mut().sticky_locks_b = 0;
    second.recover().unwrap();
    assert!(!second.needs_recovery());
    assert_eq!(regs.word(0xe005_204c), 0x2222);
    assert_eq!(regs.word(0x5011_0018) & 0xffff, 3);
}

#[test]
fn transfers_address_and_exchange_data_only_at_the_selected_controller() {
    use moteframe_i2c::{NormalAddress7, SpecialAddress7, controller::SpecialAddressController};

    let regs = RegisterFile::default();
    let mut first = initialize(regs.clone(), Pb0Pb1);
    let mut second = initialize(regs.clone(), Pb2Pb3);
    let mut chip = regs.0.borrow_mut();
    // Idle, address ACK, FIFO ready, transfer complete, idle.
    chip.scripted_reads
        .insert(0x5003_0018, [0x6000, 0x8008, 0, 0x0600, 0x6000].into());
    chip.scripted_reads.insert(0x5003_0024, [0].into());
    chip.scripted_reads
        .insert(0x5013_0018, [0x6000, 0x8008, 0, 0x0201, 0x6000].into());
    chip.scripted_reads.insert(0x5013_0024, [0].into());
    chip.scripted_reads.insert(0x5013_0020, [0x74].into());
    drop(chip);
    first
        .write(NormalAddress7::new(0x68).unwrap(), &[0xaa])
        .unwrap();
    let mut rx = [0];
    second
        .read_special(SpecialAddress7::new(0x03).unwrap(), &mut rx)
        .unwrap();
    assert_eq!(rx, [0x74]);
    assert_eq!(regs.word(0x5003_001c), 0x68);
    assert_eq!(regs.word(0x5013_001c), 0x03);
    assert_eq!(regs.word(0x5003_0020), 0xaa);
}

#[test]
fn each_route_enables_its_apb_bridges_before_first_peripheral_access() {
    fn check<P: Route>(route: P, expected: u32) {
        let regs = RegisterFile::default();
        // Simulate all APB clocks off, SRAM and ROM clocks already running.
        regs.0.borrow_mut().words.insert(0xe005_300c, 0x0f);
        let _ = initialize(regs.clone(), route);
        let chip = regs.0.borrow();
        assert_eq!(chip.writes.first(), Some(&(0xe005_300c, expected)));
    }
    check(I2c0Pins::Pa0Pa1, 0x4f);
    check(Pb0Pb1, 0xcf);
    check(Pb2Pb3, 0x8f);
}
