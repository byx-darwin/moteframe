//! Boot-time checks for the read-only transaction model. No physical Flash access.
use core::hint::black_box;
use mh1902t_chip::peripherals::qspi::{BASE, Error, Geometry, Model, Probe, Profile, Wait};

pub(super) fn exercise() {
    let profile = Profile {
        jedec: [0xef, 0x40, 0x13],
        geometry: Geometry {
            capacity: 524_288,
            page: 256,
            sector: 4096,
        },
        status: [0x04, 0x02],
        protected: &[BASE + 4096..BASE + 65_536, BASE + 196_608..BASE + 524_288],
    };
    // The replay changes this bit in the synthetic payload to prove that the
    // target consumed the status byte and rejected the mismatched protection.
    let observed = [black_box(&super::LAYOUT_PAYLOAD)[0] & 4, 2];
    let id = profile.jedec;
    let status = profile.status;
    for (model, expected) in [
        (Model::new(id, observed, 2), None),
        (
            Model::new([0xc8, 0x40, 0x13], status, 0),
            Some(Error::Identity),
        ),
        (Model::new(id, [0, 2], 0), Some(Error::Status)),
        (
            Model::new(id, status, u32::MAX),
            Some(Error::Timeout(Wait::Flash)),
        ),
    ] {
        let Ok(mut probe) = Probe::new(model, profile, 0, 64, 64) else {
            panic!()
        };
        let mut finished = false;
        for now in 0..=64 {
            match probe.step(now) {
                Ok(None) => continue,
                Ok(Some(found)) => {
                    assert!(expected.is_none() && now == 12);
                    assert!(found.geometry() == profile.geometry);
                    let start = BASE + 65_536;
                    assert!(found.offset(start, 131_072) == Ok(65_536));
                    assert!(found.address(65_536, 131_072) == Ok(start));
                    assert!(found.offset(start - 1, 2) == Err(Error::Protected));
                    assert!(found.address(65_536, 131_073) == Err(Error::Protected));
                    assert!(found.offset(BASE + 524_288, 1) == Err(Error::Bounds));
                }
                Err(error) => {
                    assert!(matches!(probe.step(now + 1), Err(next) if next == error));
                    if expected.is_none() && error == Error::Status {
                        super::exit(c"FAIL QSPI status\n", false);
                    }
                    assert!(expected == Some(error));
                }
            }
            finished = true;
            break;
        }
        assert!(finished);
    }
}
