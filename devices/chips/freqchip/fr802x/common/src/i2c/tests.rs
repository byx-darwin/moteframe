extern crate std;

use self::std::{vec, vec::Vec};
use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Fault {
    #[default]
    None,
    AddressNack,
    FinalDataNack,
    ArbitrationLost,
    StallAddress,
    StallData,
    StallStop,
    ShortRead,
}

#[derive(Default)]
struct Model {
    now: u32,
    clock_reads: usize,
    freeze_clock: bool,
    address: u32,
    control: u32,
    status: u32,
    remaining: u32,
    writes: Vec<u32>,
    phases: Vec<u32>,
    resets: usize,
    fault: Fault,
    hold_sda_on_stop: bool,
    hold_busy_on_handoff: bool,
    gpio: bool,
    driven_low: u8,
    sda_release_after: u8,
    scl_stuck: bool,
    pulses: u8,
    edges: Vec<(Line, bool)>,
}

impl Bus for Model {
    fn read(&mut self, register: Register) -> u32 {
        match register {
            Register::Status => {
                let scl = u32::from(self.high(Line::Scl)) << 13;
                let sda = u32::from(self.high(Line::Sda)) << 14;
                self.status | scl | sda
            }
            Register::Control => self.remaining << 16,
            Register::Data => {
                self.remaining -= 1;
                if self.remaining == 0 {
                    self.status |= FIFO_EMPTY;
                }
                0x60 + self.remaining
            }
            other => panic!("unexpected read: {other:?}"),
        }
    }

    fn write(&mut self, register: Register, value: u32) {
        match register {
            Register::Address => self.address = value,
            Register::Control => self.control = value,
            Register::Status => self.status &= !value,
            Register::Data => {
                self.writes.push(value);
                self.remaining -= 1;
                if self.remaining == 0 {
                    self.status |= COMPLETE;
                    if self.fault != Fault::FinalDataNack {
                        self.status |= ACK;
                    }
                    if self.control & STOP != 0 && self.fault != Fault::StallStop {
                        self.status &= !BUS_BUSY;
                    }
                }
            }
            Register::Command => match value {
                TRANSACTION => {
                    self.phases.push(self.control);
                    if self.hold_sda_on_stop && self.control & STOP != 0 {
                        self.sda_release_after = 1;
                    }
                    self.remaining = self.control >> 16;
                    self.status = match self.fault {
                        Fault::StallAddress => BUS_BUSY,
                        Fault::ArbitrationLost => ARBITRATION_LOST | COMPLETE | ADDRESS_SENT,
                        _ if self.control == STOP => 0,
                        Fault::AddressNack => {
                            ADDRESS_SENT
                                | COMPLETE
                                | if self.control & STOP == 0 {
                                    BUS_BUSY
                                } else {
                                    0
                                }
                        }
                        Fault::StallData => ADDRESS_SENT | ADDRESS_HIT | BUS_BUSY | FIFO_FULL,
                        Fault::ShortRead => ADDRESS_SENT | ADDRESS_HIT | COMPLETE | FIFO_EMPTY,
                        _ if self.control & RECEIVE != 0 => ADDRESS_SENT | ADDRESS_HIT | COMPLETE,
                        _ => ADDRESS_SENT | ADDRESS_HIT | BUS_BUSY,
                    };
                }
                RESET => {
                    self.status = 0;
                    self.resets += 1;
                }
                RESET_FIFO => {}
                _ => panic!("unexpected command"),
            },
        }
    }

    fn now_us(&mut self) -> u32 {
        self.clock_reads += 1;
        if !self.freeze_clock {
            self.now = self.now.wrapping_add(1);
        }
        self.now
    }

    fn select_gpio(&mut self) -> Result<(), ControllerError> {
        self.gpio = true;
        self.driven_low = 0;
        Ok(())
    }

    fn select_controller(&mut self) {
        self.gpio = false;
        if self.hold_busy_on_handoff {
            self.status |= BUS_BUSY;
        }
    }

    fn high(&mut self, line: Line) -> bool {
        if self.driven_low & line as u8 != 0 {
            return false;
        }
        match line {
            Line::Scl => !self.scl_stuck,
            Line::Sda => self.pulses >= self.sda_release_after,
        }
    }

    fn pull_low(&mut self, line: Line, low: bool) {
        assert!(self.gpio);
        self.edges.push((line, low));
        if low {
            self.driven_low |= line as u8;
        } else {
            if line == Line::Scl && self.driven_low & line as u8 != 0 && !self.scl_stuck {
                self.pulses += 1;
            }
            self.driven_low &= !(line as u8);
        }
    }
}

fn address() -> NormalAddress7 {
    NormalAddress7::new(0x76).unwrap()
}

#[test]
fn writes_reads_and_issues_repeated_start_without_intermediate_stop() {
    let mut i2c = Engine::from_bus(Model::default());
    i2c.write(address(), &[0x10, 0x2a]).unwrap();
    assert_eq!(i2c.bus.address, 0x76);
    assert_eq!(i2c.bus.writes, [0x10, 0x2a]);

    let mut data = [0; 2];
    i2c.read(address(), &mut data).unwrap();
    assert_eq!(data, [0x61, 0x60]);
    i2c.write_read(address(), &[0xd0], &mut data).unwrap();
    assert_eq!(data, [0x61, 0x60]);
    assert_eq!(
        i2c.bus.phases,
        [
            (2 << 16) | START_ADDRESS_DATA | STOP,
            (2 << 16) | START_ADDRESS_DATA | RECEIVE | STOP,
            (1 << 16) | START_ADDRESS_DATA,
            (2 << 16) | START_ADDRESS_DATA | RECEIVE | STOP,
        ],
    );
    assert_eq!(i2c.bus.writes, [0x10, 0x2a, 0xd0]);
}

#[test]
fn validates_both_phases_before_sending_and_accepts_maximum_length() {
    let mut i2c = Engine::from_bus(Model::default());
    assert_eq!(
        i2c.write(address(), &[]),
        Err(ControllerError::InvalidLength)
    );
    assert_eq!(
        i2c.write_read(address(), &[0x10], &mut [0; MAX_PHASE_BYTES + 1]),
        Err(ControllerError::InvalidLength)
    );
    assert!(i2c.bus.phases.is_empty());
    i2c.write(address(), &[0x5a; MAX_PHASE_BYTES]).unwrap();
    assert_eq!(i2c.bus.writes, vec![0x5a; MAX_PHASE_BYTES]);
}

#[test]
fn nack_stops_the_bus_and_allows_a_fresh_transfer() {
    let mut i2c = Engine::from_bus(Model {
        fault: Fault::AddressNack,
        ..Model::default()
    });
    assert_eq!(
        i2c.write_read(address(), &[0xd0], &mut [0; 1]),
        Err(ControllerError::AddressNack)
    );
    assert_eq!(i2c.bus.phases, [(1 << 16) | START_ADDRESS_DATA, STOP]);
    assert!(i2c.bus.writes.is_empty());
    assert_eq!(i2c.nack_release_error(), None);
    i2c.bus.fault = Fault::FinalDataNack;
    assert_eq!(
        i2c.write(address(), &[0x11]),
        Err(ControllerError::DataNack)
    );
    i2c.bus.fault = Fault::None;
    i2c.write(address(), &[0x22]).unwrap();
    assert_eq!(i2c.bus.writes, [0x11, 0x22]);
}

#[test]
fn nack_survives_a_failed_stop_until_explicit_recovery() {
    for (fault, expected) in [
        (Fault::AddressNack, ControllerError::AddressNack),
        (Fault::FinalDataNack, ControllerError::DataNack),
    ] {
        let mut i2c = Engine::from_bus(Model {
            fault,
            hold_sda_on_stop: true,
            ..Model::default()
        });
        let result = if fault == Fault::AddressNack {
            i2c.write_read(address(), &[0x10], &mut [0])
        } else {
            i2c.write(address(), &[0x42])
        };
        assert_eq!(result, Err(expected));
        assert!(i2c.needs_recovery());
        assert_eq!(i2c.nack_release_error(), Some(ControllerError::Timeout));
        assert_eq!(
            i2c.write(address(), &[0xff]),
            Err(ControllerError::RecoveryRequired)
        );
        let writes: &[u32] = if fault == Fault::AddressNack {
            &[]
        } else {
            &[0x42]
        };
        assert_eq!(i2c.bus.writes, writes);
        i2c.bus.scl_stuck = true;
        assert_eq!(i2c.recover(), Err(ControllerError::BusStuck));
        assert_eq!(i2c.nack_release_error(), Some(ControllerError::Timeout));
        i2c.bus.scl_stuck = false;
        i2c.recover().unwrap();
        assert!(!i2c.needs_recovery());
        assert_eq!(i2c.nack_release_error(), None);
        i2c.bus.fault = Fault::None;
        i2c.bus.hold_sda_on_stop = false;
        i2c.write(address(), &[0x22]).unwrap();
    }
}

#[test]
fn transfer_timeouts_are_bounded_across_wrap_and_require_explicit_recovery() {
    for fault in [Fault::StallAddress, Fault::StallData, Fault::StallStop] {
        let mut i2c = Engine::from_bus(Model {
            now: u32::MAX - 4,
            fault,
            ..Model::default()
        });
        assert_eq!(i2c.write(address(), &[1]), Err(ControllerError::Timeout));
        assert!(i2c.bus.now < TIMEOUT_US + 10);
        assert_eq!(i2c.bus.resets, 2); // Initialization and failed transfer.
        assert!(i2c.bus.gpio);
        assert_eq!(i2c.bus.driven_low, 0);
        assert_eq!(
            i2c.write(address(), &[2]),
            Err(ControllerError::RecoveryRequired)
        );
        assert_eq!(i2c.bus.phases.len(), 1);
        i2c.recover().unwrap();
        assert!(i2c.bus.edges.is_empty());
        i2c.bus.fault = Fault::None;
        i2c.write(address(), &[3]).unwrap();
    }
}

#[test]
fn frozen_timebase_still_times_out() {
    let mut i2c = Engine::from_bus(Model {
        freeze_clock: true,
        fault: Fault::StallAddress,
        ..Model::default()
    });
    assert_eq!(i2c.write(address(), &[1]), Err(ControllerError::Timeout));
}

#[test]
fn short_read_and_arbitration_are_reported_without_replaying_or_driving_stop() {
    let mut i2c = Engine::from_bus(Model {
        fault: Fault::ShortRead,
        ..Model::default()
    });
    assert_eq!(
        i2c.read(address(), &mut [0; 1]),
        Err(ControllerError::IncompleteRead)
    );
    i2c.recover().unwrap();
    i2c.bus.fault = Fault::ArbitrationLost;
    assert_eq!(
        i2c.write(address(), &[1]),
        Err(ControllerError::ArbitrationLost)
    );
    assert_eq!(i2c.bus.phases.len(), 2);
    assert!(i2c.bus.writes.is_empty());
    assert!(i2c.bus.edges.is_empty());
}

#[test]
fn recovery_clocks_stuck_data_then_issues_an_open_drain_stop() {
    let mut i2c = Engine::from_bus(Model {
        sda_release_after: 3,
        ..Model::default()
    });
    assert_eq!(
        i2c.read(address(), &mut [0; 1]),
        Err(ControllerError::Timeout)
    );
    assert!(i2c.bus.phases.is_empty());
    i2c.recover().unwrap();
    assert!(!i2c.bus.gpio);
    assert_eq!(i2c.bus.edges.len(), 10);
    assert_eq!(
        &i2c.bus.edges[6..],
        &[
            (Line::Scl, true),
            (Line::Sda, true),
            (Line::Scl, false),
            (Line::Sda, false)
        ]
    );
    i2c.read(address(), &mut [0; 1]).unwrap();
}

#[test]
fn recovery_leaves_stranded_lines_released_and_can_be_retried() {
    let mut i2c = Engine::from_bus(Model {
        sda_release_after: 10,
        ..Model::default()
    });
    assert_eq!(i2c.recover(), Err(ControllerError::BusStuck));
    assert_eq!(i2c.bus.pulses, 9);
    assert_eq!(i2c.bus.driven_low, 0);
    i2c.bus.scl_stuck = true;
    assert_eq!(i2c.recover(), Err(ControllerError::BusStuck));
    assert_eq!(i2c.bus.pulses, 9);
    assert!(i2c.bus.gpio);
    assert_eq!(
        i2c.write(address(), &[1]),
        Err(ControllerError::RecoveryRequired)
    );
    i2c.bus.scl_stuck = false;
    i2c.bus.sda_release_after = 0;
    i2c.recover().unwrap();
    i2c.write(address(), &[1]).unwrap();
}

#[test]
fn special_target_uses_the_unshifted_address_and_the_same_transaction_limits() {
    let special = SpecialAddress7::new(0x03).unwrap();
    let mut i2c = Engine::from_bus(Model::default());
    let mut read = [0; 1];
    assert_eq!(
        i2c.write_read_special(special, &[1], &mut []),
        Err(ControllerError::InvalidLength)
    );
    assert!(i2c.bus.phases.is_empty());
    i2c.write_special(special, &[0xa1]).unwrap();
    assert_eq!(i2c.bus.address, 3);
    i2c.read_special(special, &mut read).unwrap();
    assert_eq!(read, [0x60]);
    i2c.write_read_special(special, &[0xd0], &mut read).unwrap();
    assert_eq!(
        i2c.bus.phases,
        [
            (1 << 16) | START_ADDRESS_DATA | STOP,
            (1 << 16) | START_ADDRESS_DATA | RECEIVE | STOP,
            (1 << 16) | START_ADDRESS_DATA,
            (1 << 16) | START_ADDRESS_DATA | RECEIVE | STOP,
        ]
    );
    i2c.bus.fault = Fault::ArbitrationLost;
    assert_eq!(
        i2c.read_special(special, &mut read),
        Err(ControllerError::ArbitrationLost)
    );
    assert_eq!(
        i2c.write(address(), &[0x77]),
        Err(ControllerError::RecoveryRequired)
    );
    assert_eq!(
        i2c.write_special(special, &[0x88]),
        Err(ControllerError::RecoveryRequired)
    );
}

#[test]
fn caller_budget_bounds_combined_transfer_and_preserves_independent_recovery() {
    use crate::i2c::TransferBudget;
    use core::num::NonZeroU32;

    let mut i2c = Engine::from_bus(Model::default());
    i2c.set_transfer_budget(TransferBudget::new(
        NonZeroU32::new(7).unwrap(),
        NonZeroU32::new(100).unwrap(),
    ));
    let mut destination = [0x77; 3];
    assert_eq!(
        i2c.write_read(address(), &[1], &mut destination),
        Err(ControllerError::Timeout)
    );
    assert_eq!(i2c.bus.now, 8);
    assert_eq!(i2c.bus.phases.len(), 2);
    assert_eq!(destination, [0x62, 0x77, 0x77]);
    assert!(i2c.needs_recovery());
    assert_eq!(
        i2c.write(address(), &[2]),
        Err(ControllerError::RecoveryRequired)
    );
    assert_eq!(i2c.bus.phases.len(), 2);

    i2c.bus.sda_release_after = 1;
    i2c.recover().unwrap();
    assert!(!i2c.needs_recovery());
    assert_eq!(
        i2c.bus.edges,
        [
            (Line::Scl, true),
            (Line::Scl, false), // One bus-clear pulse.
            (Line::Scl, true),
            (Line::Sda, true),
            (Line::Scl, false),
            (Line::Sda, false),
        ]
    );
    assert!(i2c.bus.now > 15);
    i2c.write(address(), &[3]).unwrap();
}

#[test]
fn tighter_poll_limit_bounds_the_transaction_when_the_counter_stops() {
    use crate::i2c::TransferBudget;
    use core::num::NonZeroU32;

    let mut i2c = Engine::from_bus(Model {
        freeze_clock: true,
        fault: Fault::StallAddress,
        ..Model::default()
    });
    i2c.set_transfer_budget(TransferBudget::new(
        NonZeroU32::MAX,
        NonZeroU32::new(3).unwrap(),
    ));
    assert_eq!(i2c.write(address(), &[1]), Err(ControllerError::Timeout));
    assert_eq!(i2c.bus.clock_reads, 4);
    assert_eq!(i2c.bus.phases.len(), 1);
    assert!(i2c.needs_recovery());
}

#[test]
fn recovery_uses_a_small_deadline_across_wrap_and_can_retry_without_replaying() {
    use core::num::NonZeroU32;

    let mut i2c = Engine::from_bus(Model {
        now: u32::MAX - 6,
        scl_stuck: true,
        ..Model::default()
    });
    let short = TransferBudget::new(NonZeroU32::new(20).unwrap(), NonZeroU32::MAX);
    let start = i2c.bus.now;
    assert_eq!(
        i2c.recover_with_budget(short),
        Err(ControllerError::BusStuck)
    );
    assert_eq!(i2c.bus.now.wrapping_sub(start), 21);
    assert!(i2c.needs_recovery() && i2c.bus.gpio);
    assert_eq!(i2c.bus.driven_low, 0);
    assert_eq!(
        i2c.write(address(), &[1]),
        Err(ControllerError::RecoveryRequired)
    );
    assert!(i2c.bus.phases.is_empty());

    i2c.bus.scl_stuck = false;
    i2c.bus.sda_release_after = 2;
    let full = TransferBudget::new(NonZeroU32::new(160).unwrap(), NonZeroU32::new(200).unwrap());
    i2c.bus.hold_busy_on_handoff = true;
    let start = i2c.bus.clock_reads;
    assert_eq!(i2c.recover_with_budget(full), Err(ControllerError::Timeout));
    assert_eq!(i2c.bus.clock_reads - start, 161);
    assert!(i2c.needs_recovery() && i2c.bus.gpio);
    assert_eq!(i2c.bus.driven_low, 0);
    assert!(i2c.bus.phases.is_empty());
    assert_eq!(
        &i2c.bus.edges[4..],
        &[
            (Line::Scl, true),
            (Line::Sda, true),
            (Line::Scl, false),
            (Line::Sda, false)
        ]
    );
    i2c.bus.hold_busy_on_handoff = false;
    i2c.recover_with_budget(full).unwrap();
    assert!(!i2c.needs_recovery() && !i2c.bus.gpio);
    i2c.write(address(), &[2]).unwrap();
    assert_eq!(i2c.bus.writes, [2]);
}

#[test]
fn recovery_poll_budget_releases_gpio_mid_pulse_and_retains_the_nack_error() {
    use core::num::NonZeroU32;

    let mut i2c = Engine::from_bus(Model {
        fault: Fault::AddressNack,
        hold_sda_on_stop: true,
        ..Model::default()
    });
    let small = TransferBudget::new(NonZeroU32::new(40).unwrap(), NonZeroU32::new(4).unwrap());
    i2c.set_transfer_budget(TransferBudget::new(
        NonZeroU32::new(20).unwrap(),
        NonZeroU32::new(100).unwrap(),
    ));
    assert_eq!(
        i2c.write(address(), &[1]),
        Err(ControllerError::AddressNack)
    );
    assert_eq!(i2c.nack_release_error(), Some(ControllerError::Timeout));

    i2c.bus.freeze_clock = true;
    let start = i2c.bus.clock_reads;
    assert_eq!(
        i2c.recover_with_budget(small),
        Err(ControllerError::Timeout)
    );
    assert_eq!(i2c.bus.clock_reads - start, 5);
    assert_eq!(i2c.bus.edges, [(Line::Scl, true)]);
    assert!(i2c.needs_recovery() && i2c.bus.gpio);
    assert_eq!(i2c.bus.driven_low, 0);
    assert_eq!(i2c.nack_release_error(), Some(ControllerError::Timeout));
    assert_eq!(i2c.bus.phases.len(), 1);

    i2c.bus.freeze_clock = false;
    i2c.recover().unwrap();
    assert_eq!(i2c.nack_release_error(), None);
}

#[test]
fn stop_timeout_after_payload_never_replays_during_recovery() {
    let mut i2c = Engine::from_bus(Model {
        fault: Fault::StallStop,
        ..Model::default()
    });
    assert_eq!(
        i2c.write(address(), &[0x10, 0xaa]),
        Err(ControllerError::Timeout)
    );
    assert_eq!(i2c.bus.writes, [0x10, 0xaa]);
    let other = NormalAddress7::new(0x77).unwrap();
    i2c.bus.scl_stuck = true;
    assert_eq!(i2c.recover(), Err(ControllerError::BusStuck));
    assert!(i2c.needs_recovery());
    assert_eq!(
        i2c.write(address(), &[0x10, 0xaa]),
        Err(ControllerError::RecoveryRequired)
    );
    assert_eq!(
        i2c.read(other, &mut [0]),
        Err(ControllerError::RecoveryRequired)
    );
    assert_eq!(i2c.bus.phases.len(), 1);
    i2c.bus.scl_stuck = false;
    i2c.bus.fault = Fault::None;
    i2c.recover().unwrap();
    assert!(!i2c.needs_recovery());
    i2c.write(other, &[0xbb]).unwrap();
    assert_eq!(i2c.bus.phases.len(), 2);
    assert_eq!(i2c.bus.writes, [0x10, 0xaa, 0xbb]);
}
