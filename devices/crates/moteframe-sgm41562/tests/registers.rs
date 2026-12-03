// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0

//! Register-level transactions on a closed bus with the default OTP address.

use moteframe_i2c::controller::{Controller, ControllerError, SpecialAddressController};
use moteframe_i2c::{NormalAddress7, SpecialAddress7};
use moteframe_sgm41562::{ChargeState, Error, Sgm41562b};

#[derive(Clone, Copy)]
enum Step {
    Read(u8, Result<u8, ControllerError>),
    Write([u8; 2], Result<(), ControllerError>),
}

use Step::{Read, Write};

struct Bus<'a>(&'a [Step]);

impl Bus<'_> {
    fn next(&mut self, address: SpecialAddress7) -> Step {
        assert_eq!(address.get(), 0x03);
        let Some((step, rest)) = self.0.split_first() else {
            panic!("unexpected extra transaction")
        };
        self.0 = rest;
        *step
    }
}

impl Controller for Bus<'_> {
    fn write(&mut self, _: NormalAddress7, _: &[u8]) -> Result<(), ControllerError> {
        panic!("unexpected ordinary address")
    }

    fn read(&mut self, _: NormalAddress7, _: &mut [u8]) -> Result<(), ControllerError> {
        panic!("unexpected ordinary address")
    }

    fn write_read(
        &mut self,
        _: NormalAddress7,
        _: &[u8],
        _: &mut [u8],
    ) -> Result<(), ControllerError> {
        panic!("unexpected ordinary address")
    }

    fn recover(&mut self) -> Result<(), ControllerError> {
        panic!("unexpected recovery")
    }
}

impl SpecialAddressController for Bus<'_> {
    fn write_special(
        &mut self,
        address: SpecialAddress7,
        data: &[u8],
    ) -> Result<(), ControllerError> {
        let Write(expected, result) = self.next(address) else {
            panic!("expected register read")
        };
        assert_eq!(data, expected);
        result
    }

    fn read_special(&mut self, _: SpecialAddress7, _: &mut [u8]) -> Result<(), ControllerError> {
        panic!("unexpected read without register pointer")
    }

    fn write_read_special(
        &mut self,
        address: SpecialAddress7,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<(), ControllerError> {
        let Read(register, result) = self.next(address) else {
            panic!("expected register write")
        };
        assert_eq!(write, [register]);
        assert_eq!(read.len(), 1);
        read[0] = result?;
        Ok(())
    }
}

fn charger() -> Sgm41562b {
    let Ok(address) = SpecialAddress7::new(0x03) else {
        panic!("invalid default charger address")
    };
    Sgm41562b::new(address)
}

#[test]
fn charge_disable_changes_only_ceb_and_confirms_it_at_the_special_address() {
    for (original, expected) in [(0xf7, 0xff), (0x00, 0x08), (0xac, 0xac)] {
        let steps = [
            Read(0x0b, Ok(0x00)),
            Read(0x01, Ok(original)),
            Write([0x01, expected], Ok(())),
            Read(0x01, Ok(expected)),
        ];
        let mut bus = Bus(&steps);
        assert_eq!(charger().disable_charging(&mut bus), Ok(()));
        assert!(bus.0.is_empty());
    }
}

#[test]
fn a_variant_is_rejected_before_power_control_is_touched() {
    let mut bus = Bus(&[Read(0x0b, Ok(0x02))]);
    assert_eq!(
        charger().disable_charging(&mut bus),
        Err(Error::UnexpectedDeviceId(0x02))
    );
    assert!(bus.0.is_empty());
}

#[test]
fn clear_ceb_on_readback_means_disable_is_unconfirmed() {
    let mut bus = Bus(&[
        Read(0x0b, Ok(0)),
        Read(0x01, Ok(0x53)),
        Write([0x01, 0x5b], Ok(())),
        Read(0x01, Ok(0x53)),
    ]);
    assert_eq!(
        charger().disable_charging(&mut bus),
        Err(Error::ChargeDisableNotConfirmed)
    );
    assert!(bus.0.is_empty());
}

#[test]
fn first_failed_transfer_aborts_charge_disable_without_replay() {
    let complete = [
        Read(0x0b, Ok(0)),
        Read(0x01, Ok(0x01)),
        Write([0x01, 0x09], Ok(())),
        Read(0x01, Ok(0x09)),
    ];
    for (index, failure) in [
        ControllerError::AddressNack,
        ControllerError::Timeout,
        ControllerError::DataNack,
        ControllerError::RecoveryRequired,
    ]
    .into_iter()
    .enumerate()
    {
        let mut steps = complete;
        steps[index] = match steps[index] {
            Read(register, _) => Read(register, Err(failure)),
            Write(data, _) => Write(data, Err(failure)),
        };
        let mut bus = Bus(&steps[..=index]);
        assert_eq!(
            charger().disable_charging(&mut bus),
            Err(Error::Bus(failure))
        );
        assert!(bus.0.is_empty());
    }
}

#[test]
fn status_decodes_charge_phase_input_power_and_faults_including_watchdog() {
    for (reg08, reg09, state, pg, fault) in [
        (0x65, 0xc0, ChargeState::NotCharging, false, false),
        (0x0a, 0x00, ChargeState::Precharge, true, false),
        (0x90, 0xc0, ChargeState::Charging, false, true),
        (0x1a, 0x20, ChargeState::ChargeDone, true, true),
        (0x00, 0x10, ChargeState::NotCharging, false, true),
        (0x00, 0x08, ChargeState::NotCharging, false, true),
        (0x00, 0x04, ChargeState::NotCharging, false, true),
        (0x00, 0x02, ChargeState::NotCharging, false, true),
        (0x00, 0x01, ChargeState::NotCharging, false, true),
    ] {
        let steps = [Read(0x08, Ok(reg08)), Read(0x09, Ok(reg09))];
        let mut bus = Bus(&steps);
        let Ok(status) = charger().status(&mut bus) else {
            panic!("unexpected status failure")
        };
        assert_eq!((status.raw_status(), status.raw_fault()), (reg08, reg09));
        assert_eq!(
            (
                status.charge_state(),
                status.power_good(),
                status.has_fault()
            ),
            (state, pg, fault)
        );
        assert!(bus.0.is_empty());
    }
}

#[test]
fn first_status_error_stops_before_reading_reg09() {
    let error = ControllerError::IncompleteRead;
    let steps = [Read(0x08, Err(error))];
    let mut bus = Bus(&steps);
    assert_eq!(charger().status(&mut bus), Err(Error::Bus(error)));
    assert!(bus.0.is_empty());
}

#[test]
fn failed_fault_read_preserves_read_once_status_and_its_watchdog_flag() {
    let error = ControllerError::AddressNack;
    let steps = [Read(0x08, Ok(0x97)), Read(0x09, Err(error))];
    let mut bus = Bus(&steps);
    assert_eq!(
        charger().status(&mut bus),
        Err(Error::FaultRead {
            status: 0x97,
            source: error,
        })
    );
    assert!(bus.0.is_empty());
}

#[test]
fn watchdog_disable_preserves_other_timer_controls_and_writes_even_if_zero() {
    for (before, after) in [(0x7a, 0x1a), (0xff, 0x9f), (0x05, 0x05), (0x40, 0x00)] {
        let steps = [
            Read(0x0b, Ok(0x00)),
            Read(0x05, Ok(before)),
            Write([0x05, after], Ok(())),
            Read(0x05, Ok(after)),
        ];
        let mut bus = Bus(&steps);
        assert_eq!(charger().disable_watchdog(&mut bus), Ok(()));
        assert!(bus.0.is_empty());
    }
}

#[test]
fn watchdog_disable_rejects_wrong_id_and_refuses_active_readback() {
    let id = [Read(0x0b, Ok(0x02))];
    let unconfirmed = [
        Read(0x0b, Ok(0x00)),
        Read(0x05, Ok(0xff)),
        Write([0x05, 0x9f], Ok(())),
        Read(0x05, Ok(0xbf)),
    ];
    for (steps, error) in [
        (id.as_slice(), Error::UnexpectedDeviceId(2)),
        (unconfirmed.as_slice(), Error::WatchdogDisableNotConfirmed),
    ] {
        let mut bus = Bus(steps);
        assert_eq!(charger().disable_watchdog(&mut bus), Err(error));
        assert!(bus.0.is_empty());
    }
}

#[test]
fn watchdog_disable_stops_after_any_failed_transfer() {
    let complete = [
        Read(0x0b, Ok(0)),
        Read(0x05, Ok(0x60)),
        Write([0x05, 0x00], Ok(())),
        Read(0x05, Ok(0x00)),
    ];
    for (index, step) in complete.iter().enumerate() {
        let error = ControllerError::Timeout;
        let mut steps = complete;
        steps[index] = match *step {
            Read(reg, _) => Read(reg, Err(error)),
            Write(data, _) => Write(data, Err(error)),
        };
        let mut bus = Bus(&steps[..=index]);
        assert_eq!(charger().disable_watchdog(&mut bus), Err(Error::Bus(error)));
        assert!(bus.0.is_empty());
    }
}

fn checked_profile() -> moteframe_sgm41562::ChargeProfile {
    moteframe_sgm41562::ChargeProfile::from_registers([0x92, 2, 0x21, 0x9a, 0x3a, 0x80, 0x96, 4])
        .unwrap_or_else(|_| panic!("valid supervised profile"))
}
const PROFILE_REGS: [(u8, u8); 8] = [
    (0, 0x92),
    (2, 2),
    (3, 0x21),
    (4, 0x9a),
    (5, 0x3a),
    (6, 0x80),
    (7, 0x96),
    (10, 4),
];
fn profile_steps() -> Vec<Step> {
    let mut steps = vec![Read(11, Ok(0)), Read(1, Ok(0xac))];
    for (reg, val) in PROFILE_REGS {
        steps.push(Read(reg, Ok(if reg == 10 { val | 0x60 } else { val })));
    }
    steps
}

#[test]
fn applies_each_supervised_setting_only_while_inhibited_and_reads_back() {
    use moteframe_sgm41562::ProfileError;
    let profile = checked_profile();
    let mut steps = vec![Read(11, Ok(0)), Read(1, Ok(0xac))];
    for (reg, val) in PROFILE_REGS {
        steps.push(Write([reg, val], Ok(())));
        steps.push(Read(reg, Ok(if reg == 10 { val | 0x60 } else { val })));
    }
    let mut bus = Bus(&steps);
    assert_eq!(charger().apply_profile(&mut bus, &profile), Ok(()));
    assert!(bus.0.is_empty());
    let mut bus = Bus(&[Read(11, Ok(0)), Read(1, Ok(0xa4))]);
    assert_eq!(
        charger().apply_profile(&mut bus, &profile),
        Err(ProfileError::InhibitRequired)
    );
}

#[test]
fn final_enable_uses_one_fresh_status_and_checks_the_live_interlock() {
    use moteframe_sgm41562::ProfileError;
    let p = checked_profile();
    for (reg8, reg9, permit) in [(0, 0, true), (2, 4, true), (2, 0, false), (2, 0, true)] {
        let mut steps = profile_steps();
        steps.extend([Read(8, Ok(reg8)), Read(9, Ok(reg9))]);
        if permit && reg8 == 2 && reg9 == 0 {
            steps.extend([
                Read(1, Ok(0xac)),
                Write([1, 0xa4], Ok(())),
                Read(1, Ok(0xa4)),
            ]);
        }
        let mut bus = Bus(&steps);
        let result = charger().enable_verified(&mut bus, &p, || permit);
        if permit {
            assert_eq!(
                result.map(|s| (s.raw_status(), s.raw_fault())),
                Ok((reg8, reg9))
            );
        } else {
            assert!(matches!(result, Err(ProfileError::GateChanged)));
        }
        assert!(bus.0.is_empty());
    }
}

#[test]
fn reject_unsafe_commands_and_do_not_feed_a_changed_current_setting() {
    use moteframe_sgm41562::{ChargeProfile, ProfileError};
    for (i, v) in [
        (1, 0x80),
        (1, 0x40),
        (1, 60),
        (2, 0),
        (4, 0x39),
        (4, 0x18),
        (5, 0),
        (5, 0xa0),
        (6, 0xc7),
        (6, 0x17),
        (7, 0x10),
        (7, 2),
    ] {
        let mut image = PROFILE_REGS.map(|(_, v)| v);
        image[i] = v;
        assert_eq!(
            ChargeProfile::from_registers(image),
            Err(ProfileError::InvalidProfile)
        );
    }
    let mut bus = Bus(&[Read(11, Ok(0)), Read(2, Ok(3))]);
    assert_eq!(
        charger().feed_watchdog(&mut bus, &checked_profile(), || true),
        Err(ProfileError::Readback { register: 2 })
    );
    let mut bus = Bus(&[
        Read(11, Ok(0)),
        Read(2, Ok(2)),
        Write([2, 0x42], Err(ControllerError::DataNack)),
    ]);
    assert_eq!(
        charger().feed_watchdog(&mut bus, &checked_profile(), || true),
        Err(ProfileError::Device(Error::Bus(ControllerError::DataNack)))
    );
    assert!(bus.0.is_empty());
}

#[test]
fn gate_change_during_control_read_or_after_write_is_reported_without_replay() {
    use moteframe_sgm41562::ProfileError;
    for withdraw_at in [2, 3] {
        let mut steps = profile_steps();
        steps.extend([Read(8, Ok(2)), Read(9, Ok(0)), Read(1, Ok(0xac))]);
        if withdraw_at == 3 {
            steps.extend([Write([1, 0xa4], Ok(())), Read(1, Ok(0xa4))]);
        }
        let mut bus = Bus(&steps);
        let mut calls = 0;
        assert_eq!(
            charger().enable_verified(&mut bus, &checked_profile(), || {
                calls += 1;
                calls < withdraw_at
            }),
            Err(ProfileError::GateChanged)
        );
        assert!(bus.0.is_empty());
    }
}

#[test]
fn partial_profile_never_replays_or_touches_a_later_register() {
    use moteframe_sgm41562::ProfileError;
    let mut done = vec![Read(11, Ok(0)), Read(1, Ok(8))];
    for (reg, val) in PROFILE_REGS {
        for write_failure in [false, true] {
            let mut steps = done.clone();
            let expected = if write_failure {
                steps.push(Write([reg, val], Err(ControllerError::DataNack)));
                ProfileError::Device(Error::Bus(ControllerError::DataNack))
            } else {
                steps.extend([Write([reg, val], Ok(())), Read(reg, Ok(val ^ 1))]);
                ProfileError::Readback { register: reg }
            };
            let mut bus = Bus(&steps);
            assert_eq!(
                charger().apply_profile(&mut bus, &checked_profile()),
                Err(expected)
            );
            assert!(bus.0.is_empty());
        }
        done.extend([Write([reg, val], Ok(())), Read(reg, Ok(val))]);
    }
}

#[test]
fn withdrawn_feed_permission_at_either_edge_never_replays_the_watchdog_write() {
    use moteframe_sgm41562::ProfileError;
    for at in [1, 2] {
        let mut steps = vec![Read(11, Ok(0)), Read(2, Ok(2))];
        if at == 2 {
            steps.push(Write([2, 0x42], Ok(())));
        }
        let mut bus = Bus(&steps);
        let mut calls = 0;
        assert_eq!(
            charger().feed_watchdog(&mut bus, &checked_profile(), || {
                calls += 1;
                calls < at
            }),
            Err(ProfileError::GateChanged)
        );
        assert!(bus.0.is_empty());
    }
}
