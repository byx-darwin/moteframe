#![cfg(any(feature = "ble-gatt-peripheral", feature = "ble-gatt-dual"))]

use core::{cell::Cell, num::NonZeroU32};
use fr8029dp_bringup::board_work::WorkWindow;

const COST: NonZeroU32 = NonZeroU32::new(120).unwrap();

#[test]
fn samples_each_admission_and_runs_at_most_one_operation() {
    let budget = Cell::new(119);
    let samples = Cell::new(0);
    let sample = || {
        samples.set(samples.get() + 1);
        budget.get()
    };
    let mut window = WorkWindow::new(&sample);

    assert_eq!(
        window.run(COST, || panic!("insufficient budget")),
        None::<()>
    );
    budget.set(120);
    let value = window.run(COST, || Err::<(), _>("SPI timeout"));
    assert_eq!(value, Some(Err("SPI timeout")));
    budget.set(140);
    assert_eq!(
        window.run(COST, || panic!("one operation already attempted")),
        None::<()>
    );
    assert_eq!(samples.get(), 2);
}

#[test]
fn blocked_runner_does_not_sample_the_radio_or_call_board() {
    let sample = || panic!("busy runner must not probe a work window");
    WorkWindow::offer(false, &sample, |_| {
        panic!("busy runner must not run board work")
    });
    WorkWindow::offer(true, &|| 0, |mut window| {
        assert_eq!(
            window.run(COST, || panic!("idle radio has no connected window")),
            None::<()>
        );
    });
}

#[test]
fn board_time_is_available_even_when_radio_budget_is_exhausted() {
    let sample = || 0;
    let mut window = WorkWindow::new(&sample).with_time(0x1_0000_00a5);
    assert_eq!(window.now_us(), Some(0x1_0000_00a5));
    assert_eq!(window.run(COST, || ()), None);
    assert_eq!(window.now_us(), Some(0x1_0000_00a5));
    assert_eq!(WorkWindow::new(&sample).now_us(), None);
    assert_eq!(WorkWindow::new(&sample).with_time(0).now_us(), Some(0));
}
