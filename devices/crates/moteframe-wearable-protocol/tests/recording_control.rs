//! Minimum-MTU wearer controls and scope-bound prompt vectors.
#![cfg(feature = "archive")]
use moteframe_wearable_protocol::{
    Status,
    archive::{
        Scope,
        control::{Action, Command, Mode, State},
    },
};

const SCOPE: Scope = Scope {
    device: [7; 6],
    generation: 0x0102_0304,
    binding: 9,
    recording: 0x0506_0708,
};
#[test]
fn minimum_mtu_control_values_roundtrip_and_reject_malformed_inputs() {
    for m in [Mode::Daily, Mode::Exercise, Mode::Sleep] {
        for cmd in [
            Command::Prepare(SCOPE.device, m, 1),
            Command::Decline(m, SCOPE),
            Command::Consent(m, SCOPE),
            Command::Apply(Action::Manual, SCOPE, 0x0102_0304),
            Command::Apply(Action::Stop, SCOPE, 15),
            Command::Apply(Action::Revoke, SCOPE, 1),
        ] {
            let bytes = cmd.encode();
            assert!(bytes.as_slice().len() <= 20);
            assert_eq!(
                Command::parse(bytes.as_slice(), SCOPE.device, SCOPE.binding, Some(SCOPE)),
                Ok(cmd)
            );
            assert!(
                Command::parse(
                    &bytes.as_slice()[..bytes.as_slice().len() - 1],
                    SCOPE.device,
                    SCOPE.binding,
                    Some(SCOPE)
                )
                .is_err()
            );
        }
        for state in [
            State::Idle(None),
            State::Idle(Some(1)),
            State::Offered(m, SCOPE, Some(2)),
            State::Recording(m, SCOPE, Some(u32::MAX)),
        ] {
            assert_eq!(
                State::parse(state.encode().as_slice(), SCOPE.device),
                Ok(state)
            );
        }
    }
    assert_eq!(
        Command::parse(&[0, 255], SCOPE.device, SCOPE.binding, Some(SCOPE)),
        Err(Status::Format)
    );
    assert!(State::parse(&[0, 1], SCOPE.device).is_err());
    let mut wrong = SCOPE;
    wrong.device = [8; 6];
    let consent = Command::Consent(Mode::Sleep, wrong).encode();
    assert_eq!(
        Command::parse(consent.as_slice(), SCOPE.device, SCOPE.binding, Some(SCOPE)),
        Err(Status::Forbidden)
    );
}

#[test]
fn wear_prompt_is_bound_to_full_recording_supply_observation_and_serial() {
    use moteframe_wearable_protocol::archive::control::WearToken;
    let prompt = WearToken::for_scope(SCOPE, 4, 99);
    assert_eq!(prompt.as_bytes().len(), 20);
    assert!(WearToken::from_bytes(*prompt.as_bytes()).matches_scope(SCOPE));
    let another = Scope {
        binding: SCOPE.binding + 1,
        ..SCOPE
    };
    assert!(!prompt.matches_scope(another));
    assert_ne!(prompt, WearToken::for_scope(SCOPE, 5, 99));
    assert_ne!(prompt, WearToken::for_scope(SCOPE, 4, 100));
}

#[test]
fn replay_against_another_binding_with_equal_generation_and_recording_is_denied() {
    let other = Scope {
        binding: SCOPE.binding + 1,
        ..SCOPE
    };
    let cmd = Command::Apply(Action::Stop, SCOPE, 1).encode();
    assert!(Command::parse(cmd.as_slice(), other.device, other.binding, Some(other)).is_err());
}

#[test]
fn cross_implementation_cmac_and_little_endian_vectors() {
    use moteframe_wearable_protocol::archive::control::WearToken;
    // OpenSSL AES-128-CMAC with the specified all-zero public correlation key.
    assert_eq!(
        Command::Apply(Action::Stop, SCOPE, 15).encode().as_slice(),
        &[
            4, 15, 0, 0, 0, 0x55, 0x99, 0xa6, 0xe9, 0xe6, 0x31, 0x98, 0x68, 0x95, 0xdf, 0x8a, 0x8d,
            0x23, 0x9b, 0xc8
        ]
    );
    assert_eq!(
        WearToken::for_scope(SCOPE, 4, 99).as_bytes(),
        &[
            99, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0x5f, 0xe3, 0x15, 0x60, 0x09, 0x12, 0xf3, 0xd4
        ]
    );
}
