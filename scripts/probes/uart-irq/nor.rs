//! Synthetic scratch only, outside the target image. Runs before scheduler start.
use core::{
    hint::black_box,
    sync::atomic::{AtomicBool, Ordering},
};
use mh1902t_chip::peripherals::qspi::{
    BASE, Identification,
    offline::{Budget, Edge, Error, Fault, Image, Request, Uart, Window},
};

use super::SCRATCH;

pub(super) const EXCLUDED: &[core::ops::Range<u32>] = &[
    BASE + 4096..BASE + 65_536,
    BASE + 196_608..SCRATCH,
    SCRATCH + 4096..BASE + 524_288,
];

pub(super) fn exercise(id: Identification<'_>) {
    static TAKEN: AtomicBool = AtomicBool::new(false);
    static mut NOR: Image<4096> = Image::new(SCRATCH, SCRATCH..SCRATCH + 4096);
    assert!(!TAKEN.swap(true, Ordering::SeqCst));
    // SAFETY: private synthetic storage, acquired once at boot by the checked
    // swap above. Never referenced by handlers, tasks or subsequent entries.
    let image = unsafe { &mut *core::ptr::addr_of_mut!(NOR) };
    let budget = Budget {
        resident: true,
        independent_clock: true,
        program_us: 25,
        erase_us: 500,
        overhead_us: 10,
        tick_us: 940,
        monitor_us: 5000,
        watchdog_us: 7000,
        uart: [Uart::Receiving {
            baud: 115_200,
            free: 16,
        }; 2],
        edges: [Edge::Live {
            spacing_us: 2000,
            pending: false,
        }; 2],
    };
    let mut w = Window::new(black_box(budget));
    assert!(matches!(
        image.begin(id, Request::Program(SCRATCH + 4095, &[0, 0])),
        Err(Error::Denied)
    ));
    let Ok(mut erase) = image.begin(id, Request::Erase(SCRATCH..SCRATCH + 4096)) else {
        panic!()
    };
    assert!(erase.step(&mut w, Fault::None).is_ok() && erase.complete());
    let data = black_box(&super::LAYOUT_PAYLOAD);
    let Ok(mut p) = image.begin(id, Request::Program(SCRATCH + 255, &data[..258])) else {
        panic!()
    };
    for len in [1, 256, 1] {
        let fault = if data[1] == 0 && len == 256 {
            Fault::Corrupt(255)
        } else {
            Fault::None
        };
        match p.step(&mut w, fault) {
            Ok(span) => assert!(span.len == len),
            Err(Error::Uncertain(_, Fault::Corrupt(255))) => {
                super::exit(c"FAIL QSPI readback\n", false)
            }
            _ => panic!(),
        }
    }
    assert!(p.complete() && p.verified() == 258 && w.spent_us() == 615);
    assert!(image.bytes()[255..513] == data[..258] && image.bytes()[513] == 255);
    let Ok(mut cut) = image.begin(id, Request::Program(SCRATCH + 513, &[1, 2])) else {
        panic!()
    };
    let err = cut.step(&mut w, Fault::PowerCut(2));
    assert!(matches!(err, Err(Error::Uncertain(_, Fault::PowerCut(2)))));
    assert!(cut.step(&mut w, Fault::None) == err);
    assert!(
        image
            .begin(id, Request::Erase(SCRATCH..SCRATCH + 4096))
            .err()
            == err.err()
    );
    assert!(image.issued() == 5 && image.bytes()[513..515] == [1, 2]);
}
