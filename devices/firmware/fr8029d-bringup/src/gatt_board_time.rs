//! Foreground execution and board clock for the experimental GATT image.

use fr8029d_bringup::advertising::CLOCK_MASK;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
enum ClockFault {
    LatchTimeout = 1,
    Discontinuity = 2,
}

#[derive(Debug)]
struct CoarseTime {
    previous: Option<u32>,
    ticks: u64,
    fault: Option<ClockFault>,
}

impl CoarseTime {
    const fn new() -> Self {
        Self {
            previous: None,
            ticks: 0,
            fault: None,
        }
    }

    fn rebase(&mut self, reading: u32) {
        if self.previous.replace(reading).is_some() {
            // The last fine reading may have been near the end of its tick.
            self.ticks = self.ticks.saturating_add(1);
        }
    }

    fn sample(&mut self, reading: Option<u32>) -> u64 {
        if self.fault.is_none() {
            match (self.previous, reading) {
                (None, sample) => self.previous = sample,
                (Some(previous), Some(raw)) => {
                    let elapsed = raw.wrapping_sub(previous) & CLOCK_MASK;
                    if elapsed <= CLOCK_MASK / 2 {
                        self.ticks = self.ticks.saturating_add(u64::from(elapsed));
                        self.previous = Some(raw);
                    } else {
                        self.fault = Some(ClockFault::Discontinuity);
                    }
                }
                (Some(_), None) => self.fault = Some(ClockFault::LatchTimeout),
            }
        }
        // Two coarse ticks are exactly 625 microseconds. Convert the total
        // to retain the half microsecond across any number of samples.
        (self.ticks / 2)
            .saturating_mul(625)
            .saturating_add((self.ticks % 2) * 312)
    }
}

#[cfg(target_arch = "arm")]
pub(super) use arm::{rebase_clock, run};

#[cfg(all(target_arch = "arm", feature = "ble-dual-role"))]
#[path = "gatt_board_dual.rs"]
mod dual;

#[cfg(all(
    target_arch = "arm",
    any(feature = "ble-dual-role", feature = "ble-peripheral-signed")
))]
#[path = "gatt_board_ota.rs"]
mod ota_board;

#[cfg(target_arch = "arm")]
mod arm {
    use super::{ClockFault, CoarseTime};
    #[cfg(not(feature = "ble-gatt-event-driven"))]
    use crate::clock;
    use crate::diagnostic;
    use ble_controller::{ControllerError, HciError, LinkBackend, RandomAddress, Version};
    use ble_host_trouble::host::prelude::BleHostError;
    use core::{
        arch::asm,
        cell::RefCell,
        future::Future,
        hint::spin_loop,
        pin::pin,
        task::{Context, Poll, Waker},
    };
    use critical_section::Mutex;
    use embassy_time_driver::Driver;
    #[cfg(not(feature = "ble-gatt-event-driven"))]
    use fr8029d_bringup::gatt_runner::run as run_gatt;
    #[cfg(all(
        feature = "ble-gatt-event-driven",
        not(any(
            feature = "fr8026d-maintenance",
            feature = "ble-gatt-ota",
            feature = "ble-gatt-ota-ab",
            feature = "mic1-acquisition",
            feature = "touchkey-feedback"
        ))
    ))]
    use fr8029d_bringup::gatt_runner::run_event_driven as run_gatt;
    use fr8029d_bringup::gatt_runner::{GattIdentity, GattReport, GattRunError, Resources};
    #[cfg(feature = "ble-gatt-event-driven")]
    use {
        crate::gatt_board_wake as wake,
        core::cell::Cell,
        fr8029d_bringup::{
            connection::PacketTime,
            wake::{RadioDeadline, next_delay_us},
        },
    };

    #[cfg(any(feature = "wearable-secure-probe", feature = "fr8026d-maintenance"))]
    mod smp_entropy {
        use chacha20::{
            ChaCha12Rng,
            rand_core::{Rng as _, SeedableRng},
        };
        use core::cell::RefCell;
        use critical_section::Mutex;
        use embassy_crypto::driver::Rng;
        #[cfg(feature = "fr8026d-backend")]
        use fr8026d_chip::trng;
        #[cfg(not(feature = "fr8026d-backend"))]
        use fr8029d_chip::trng;

        // Embassy's synchronous RNG callback cannot report a hardware timeout.
        // Seed once before starting the Host so a failed TRNG prevents advertising.
        static GENERATOR: Mutex<RefCell<Option<ChaCha12Rng>>> = Mutex::new(RefCell::new(None));

        pub(super) fn initialize() -> Result<(), trng::Error> {
            let mut seed = [0; 32];
            trng::fill(&mut seed)?;
            critical_section::with(|cs| {
                GENERATOR
                    .borrow(cs)
                    .replace(Some(ChaCha12Rng::from_seed(seed)));
            });
            Ok(())
        }

        struct BoardRng;
        impl Rng for BoardRng {
            fn fill_bytes(bytes: &mut [u8]) {
                critical_section::with(|cs| {
                    let mut generator = GENERATOR.borrow(cs).borrow_mut();
                    match generator.as_mut() {
                        Some(rng) => rng.fill_bytes(bytes),
                        None => panic!("SMP entropy requested before initialization"),
                    }
                });
            }
        }
        embassy_crypto::rng_impl!(BoardRng);
    }

    struct SingleCore;
    critical_section::set_impl!(SingleCore);

    // SAFETY: The probe uses one Cortex-M33 core. PRIMASK masks configurable
    // exceptions and restores the prior state for nested critical sections.
    unsafe impl critical_section::Impl for SingleCore {
        unsafe fn acquire() -> critical_section::RawRestoreState {
            let previous: u32;
            // SAFETY: The startup keeps this probe in privileged Thread mode.
            // The absence of nomem keeps protected memory inside the boundary.
            unsafe {
                asm!("mrs {old}, PRIMASK", "cpsid i", old = out(reg) previous,
                    options(nostack, preserves_flags));
            }
            previous & 1 != 0
        }

        unsafe fn release(previous: critical_section::RawRestoreState) {
            // SAFETY: The matching acquire supplied the previous PRIMASK bit.
            unsafe {
                asm!("msr PRIMASK, {old}", old = in(reg) u32::from(previous),
                    options(nostack, preserves_flags));
            }
        }
    }

    struct ForegroundTime(Mutex<RefCell<CoarseTime>>);
    embassy_time_driver::time_driver_impl!(
        static TIME: ForegroundTime = ForegroundTime(Mutex::new(RefCell::new(CoarseTime::new())))
    );
    #[cfg(feature = "ble-gatt-event-driven")]
    static HOST_DEADLINE: Mutex<Cell<Option<u64>>> = Mutex::new(Cell::new(None));

    pub(crate) fn rebase_clock(reading: u32) {
        critical_section::with(|cs| TIME.0.borrow(cs).borrow_mut().rebase(reading));
    }

    impl ForegroundTime {
        #[cfg(feature = "ble-gatt-event-driven")]
        fn sample_precise(&self, reading: Option<PacketTime>) -> (u64, Option<ClockFault>) {
            critical_section::with(|cs| {
                let mut state = self.0.borrow(cs).borrow_mut();
                let coarse_us = state.sample(reading.map(|now| now.coarse));
                let fine_half_us = reading.map_or(0, PacketTime::elapsed_half_us);
                // Respect the half microsecond of the extended tick count.
                let fine_us = u64::midpoint(u64::from(fine_half_us), state.ticks % 2);
                let time = coarse_us.saturating_add(fine_us);
                (time, state.fault)
            })
        }

        fn sample(&self) -> (u64, Option<ClockFault>) {
            #[cfg(feature = "ble-gatt-event-driven")]
            return self.sample_precise(wake::snapshot());
            #[cfg(not(feature = "ble-gatt-event-driven"))]
            critical_section::with(|cs| {
                let mut state = self.0.borrow(cs).borrow_mut();
                let time = state.sample(clock());
                (time, state.fault)
            })
        }
    }

    impl Driver for ForegroundTime {
        fn now(&self) -> u64 {
            self.sample().0
        }

        fn schedule_wake(&self, at: u64, waker: &Waker) {
            #[cfg(feature = "ble-gatt-event-driven")]
            critical_section::with(|cs| {
                // One executor polls every lane on each wake. All timers in
                // this image share its waker, so only the earliest is needed.
                let deadline = HOST_DEADLINE.borrow(cs);
                deadline.set(Some(deadline.get().map_or(at, |earliest| earliest.min(at))));
            });
            #[cfg(not(feature = "ble-gatt-event-driven"))]
            waker.wake_by_ref();
            let _ = (at, waker);
        }
    }

    #[cfg(feature = "touchkey-feedback")]
    use fr8029d_bringup::touch_feedback::TouchFeedback;
    #[cfg(feature = "m4-peripherals")]
    use fr8029d_bringup::{
        buzzer_feedback::BuzzerFeedback,
        capture_demo::DemoCapture,
        m4_session::{M4Session, PanelReport},
        touch_panel::TouchPanel,
    };
    #[cfg(all(feature = "touchkey-feedback", not(feature = "m4-peripherals")))]
    use fr8029d_evb::TOUCH_KEYS;
    #[cfg(feature = "touchkey-feedback")]
    use fr8029d_evb::{LED_ACTIVE_HIGH, LED_PIN, gpio, touchkey};

    // Words 8..=12 are unused by the GATT probe's radio diagnostics.
    #[cfg(feature = "touchkey-feedback")]
    fn service_keys(state: &mut TouchFeedback, scan: touchkey::Scan, now_us: u32) -> u8 {
        let raw = match scan {
            touchkey::Scan::Complete(raw) => {
                super::super::increment(9);
                diagnostic(10, u32::from(raw[0]) | (u32::from(raw[1]) << 16));
                Some(raw)
            }
            touchkey::Scan::Pending => None,
            touchkey::Scan::Fault => Some([0; 2]),
        };
        let pressed = state.update(raw, now_us);
        if matches!(scan, touchkey::Scan::Complete(_)) {
            diagnostic(11, state.packed_baseline());
        }
        // SAFETY: LED_PIN is the dedicated output initialized by this owner.
        unsafe { gpio::set_output(LED_PIN, (pressed != 0) == LED_ACTIVE_HIGH) };
        diagnostic(12, u32::from(pressed));
        pressed
    }

    #[cfg(all(feature = "touchkey-feedback", not(feature = "m4-peripherals")))]
    #[inline(never)]
    fn service_touch(state: &mut TouchFeedback, now_us: u32) {
        // SAFETY: The foreground initialized and owns the TouchKey/GPIO pins.
        service_keys(state, unsafe { touchkey::sample() }, now_us);
    }

    #[cfg(feature = "m4-peripherals")]
    struct M4Panel {
        panel: TouchPanel,
        buzzer: BuzzerFeedback,
    }

    #[cfg(feature = "m4-peripherals")]
    impl M4Panel {
        fn new() -> Self {
            Self {
                panel: TouchPanel::default(),
                buzzer: BuzzerFeedback::default(),
            }
        }

        #[inline(never)]
        fn service(&mut self, touch: &mut TouchFeedback, report: &Cell<PanelReport>, now_us: u32) {
            // SAFETY: Initialization owns the eight electrodes and PWM4/PA4.
            let (scan, raw) = match unsafe { touchkey::sample_panel() } {
                touchkey::Scan::Complete([tk2, tk6, left, middle, right, first, second, third]) => {
                    (
                        touchkey::Scan::Complete([tk2, tk6]),
                        Some([left, middle, right, first, second, third]),
                    )
                }
                touchkey::Scan::Pending => (touchkey::Scan::Pending, None),
                touchkey::Scan::Fault => (touchkey::Scan::Fault, Some([0; 6])),
            };
            let keys = service_keys(touch, scan, now_us);
            let position = self.panel.update(raw, now_us);
            let buzzer = self.buzzer.update(keys, now_us);
            let previous = report.get();
            let mut pulses = previous.pulses;
            if buzzer != previous.buzzer {
                // SAFETY: This foreground initialized and owns PWM4 and PA4.
                unsafe { fr8029d_chip::pwm::set_pa4(buzzer) };
                if buzzer {
                    pulses = pulses.saturating_add(1);
                    diagnostic(14, pulses);
                }
            }
            report.set(PanelReport {
                ready: true,
                keys,
                position,
                buzzer,
                pulses,
            });
        }
    }

    #[cfg(feature = "i2c0-probe")]
    #[inline(never)]
    fn probe_i2c0() {
        use fr8029d_evb::{I2C0_PINS, I2c0};
        use moteframe_i2c::{
            NormalAddress7,
            controller::{Controller, ControllerError},
        };

        const I2C_PROBE_RESULT: usize = 13;
        // SAFETY: The probe is the sole user of I2C0 and J7 PA0/PA1. The
        // opt-in image is for a board wired with external I2C pull-ups and
        // native USB disconnected. The probe runs before radio scheduling.
        let mut i2c = unsafe { I2c0::new(I2C0_PINS) };
        if i2c.recover().is_err() {
            diagnostic(I2C_PROBE_RESULT, 1);
            return;
        }
        for raw_address in [0x76, 0x77] {
            let Ok(address) = NormalAddress7::new(raw_address) else {
                continue;
            };
            let mut id = [0];
            match i2c.write_read(address, &[0xd0], &mut id) {
                Ok(()) => {
                    diagnostic(
                        I2C_PROBE_RESULT,
                        (u32::from(raw_address) << 8) | u32::from(id[0]),
                    );
                    return;
                }
                Err(ControllerError::AddressNack) => {}
                Err(_) => {
                    diagnostic(I2C_PROBE_RESULT, 3);
                    return;
                }
            }
        }
        diagnostic(I2C_PROBE_RESULT, 2);
    }

    // Leave the board's existing diagnostic ABI intact. Only terminal codes
    // enter the optional trace, never handles or payload words.
    fn report_fault(index: usize, code: u32) {
        diagnostic(index, code);
        #[cfg(any(feature = "logging", feature = "diagnostics"))]
        moteframe_services::BOOT.fail(if index == CLOCK_FAULT {
            0x4000 | code
        } else {
            code
        });
    }

    const PHASE: usize = 40;
    const WRITES: usize = 41;
    const VALUE_LOW: usize = 42;
    const VALUE_HIGH: usize = 43;
    const VALUE_HANDLE: usize = 44;
    const DISCONNECTS: usize = 45;
    const APP_FAULT: usize = 46;
    const CLOCK_FAULT: usize = 47;
    const DIAGNOSTIC_VERSION: usize = 63;
    const FAULTED: u32 = 0x8000_0000;
    #[cfg(not(feature = "ble-gatt-ota-ab"))]
    #[cfg(not(feature = "fr8026d-maintenance"))]
    const MAC_PROBE: bool = cfg!(all(
        feature = "ble-gatt-mac-probe",
        not(feature = "ble-gatt-xip")
    ));
    #[cfg(feature = "fr8026d-maintenance")]
    const IDENTITY: (&str, &[u8]) = ("FR26-MAIN", b"\x02\x01\x06\x0a\x09FR26-MAIN");
    #[cfg(not(any(feature = "ble-gatt-ota-ab", feature = "fr8026d-maintenance")))]
    const IDENTITY: (&str, &[u8]) = if cfg!(feature = "fr8026d-radio") {
        if cfg!(feature = "ble-gatt-freertos") {
            ("FR26-RTOS", b"\x02\x01\x06\x0a\x09FR26-RTOS")
        } else {
            ("FR26-GATT", b"\x02\x01\x06\x0a\x09FR26-GATT")
        }
    } else if cfg!(feature = "wearable-secure-probe") {
        #[cfg(feature = "wearable-secure-probe")]
        {
            const CREDENTIAL: &[u8; 38] = include_bytes!(env!("FR29_WEARABLE_CREDENTIAL_FILE"));
            const MARKER: [u8; 14] = {
                let mut bytes = *b"\x02\x01\x06\x0a\xff\xff\xff\x02\0\0\0\0\0\0";
                let mut i = 0;
                while i < 6 {
                    bytes[8 + i] = CREDENTIAL[i];
                    i += 1;
                }
                bytes
            };
            ("FR29-SMP", &MARKER)
        }
        #[cfg(not(feature = "wearable-secure-probe"))]
        unreachable!()
    } else if cfg!(feature = "wearable-guest-probe") {
        // Unassigned vendor ID, revision 2 and the six-byte bench D in wire order.
        const MARKER: [u8; 14] = {
            let mut bytes = *b"\x02\x01\x06\x0a\xff\xff\xff\x02\x00\x80\x29\x01\x25\xc3";
            bytes[8] = crate::gatt_board_radio::GATT_ADDRESS[0];
            bytes
        };
        let name = if cfg!(feature = "ble-gatt-freertos") {
            "FR29-RTOS"
        } else if cfg!(feature = "ble-gatt-xip") {
            "FR29-XN01"
        } else {
            "FR29-GAT2"
        };
        (name, &MARKER)
    } else if cfg!(feature = "ble-gatt-freertos") {
        let advertising_data = if MAC_PROBE {
            b"\x02\x01\x06\x0a\xff\xff\xffMFR29R1"
        } else {
            b"\x02\x01\x06\x0a\x09FR29-RTOS"
        };
        ("FR29-RTOS", advertising_data)
    } else if cfg!(feature = "ble-gatt-xip") {
        ("FR29-XN01", b"\x02\x01\x06\x0a\x09FR29-XN01")
    } else {
        let advertising_data = if MAC_PROBE {
            b"\x02\x01\x06\x0a\xff\xff\xffMFR29A1"
        } else {
            b"\x02\x01\x06\x0a\x09FR29-GAT2"
        };
        ("FR29-GAT2", advertising_data)
    };
    #[cfg(feature = "ble-gatt-ota-ab")]
    const IDENTITY: (&str, &[u8]) = (
        if cfg!(feature = "ble-gatt-freertos") {
            "FR29-RTOS"
        } else {
            "FR29-XN01"
        },
        crate::gatt_board_radio::OTA_ADVERTISING_DATA,
    );

    // Local SWD observations only. Word order is specified by OtaObservation;
    // no subscriber, proof, key, frame or image data is recorded.
    #[cfg(feature = "wearable-secure-probe")]
    #[unsafe(no_mangle)]
    static FR29_WEARABLE_OBSERVATIONS: [core::sync::atomic::AtomicU32; 5] =
        [const { core::sync::atomic::AtomicU32::new(0) }; 5];

    #[derive(Default)]
    struct Report {
        writes: u32,
        disconnects: u32,
    }

    impl Report {
        fn record(&mut self, event: GattReport) {
            let phase = match event {
                #[cfg(feature = "wearable-secure-probe")]
                GattReport::Wearable(event) => {
                    FR29_WEARABLE_OBSERVATIONS[event as usize]
                        .fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                    return;
                }
                GattReport::Advertising => 2,
                GattReport::Connected => 3,
                GattReport::Committed(value) => {
                    let bytes = value.bytes;
                    diagnostic(
                        VALUE_LOW,
                        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
                    );
                    diagnostic(
                        VALUE_HIGH,
                        u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
                    );
                    diagnostic(VALUE_HANDLE, u32::from(value.handle));
                    self.writes = self.writes.saturating_add(1);
                    diagnostic(WRITES, self.writes);
                    4
                }
                GattReport::Disconnected => {
                    self.disconnects = self.disconnects.saturating_add(1);
                    diagnostic(DISCONNECTS, self.disconnects);
                    5
                }
            };
            diagnostic(PHASE, phase);
        }
    }

    fn app_fault(error: &GattRunError<u32>) -> u32 {
        match error {
            GattRunError::Gap(_) => 2,
            GattRunError::Profile => 3,
            GattRunError::Host(BleHostError::Controller(error)) => {
                if let HciError::Controller(ControllerError::Backend(code)) = error {
                    diagnostic(39, *code);
                }
                4
            }
            GattRunError::Host(BleHostError::BleHost(_)) => 5,
            GattRunError::Gatt(_) => 6,
            GattRunError::WriteDelivery(_) => 7,
            GattRunError::MissingWrite => 8,
            GattRunError::HostStopped => 9,
        }
    }

    #[inline(never)]
    #[allow(
        clippy::too_many_lines,
        reason = "Keep the controller and application future pinned in the foreground stack frame"
    )]
    pub(crate) fn run<B: LinkBackend<Error = u32>>(
        backend: B,
        #[cfg(feature = "fr8026d-maintenance")]
        board: &fr8026d_bringup::product::hardware::Maintenance,
    ) -> ! {
        for index in PHASE..=CLOCK_FAULT {
            diagnostic(index, 0);
        }
        diagnostic(DIAGNOSTIC_VERSION, 1);
        diagnostic(PHASE, 1);
        #[cfg(any(feature = "wearable-secure-probe", feature = "fr8026d-maintenance"))]
        if smp_entropy::initialize().is_err() {
            report_fault(APP_FAULT, 10);
            diagnostic(PHASE, FAULTED);
            loop {
                spin_loop();
            }
        }
        #[cfg(feature = "i2c0-probe")]
        probe_i2c0();

        if let Ok(address) = RandomAddress::new(crate::gatt_board_radio::gatt_address()) {
            let identity = GattIdentity {
                address,
                version: Version::new(
                    if crate::gatt_board_radio::ADAPTIVE_PHY {
                        0x09
                    } else {
                        0x08
                    },
                    0xffff,
                    1,
                ),
                name: IDENTITY.0,
                advertising_data: IDENTITY.1,
            };
            let mut resources = Resources::new();
            let mut report = Report::default();
            #[cfg(feature = "ble-gatt-event-driven")]
            wake::init();
            #[cfg(feature = "touchkey-feedback")]
            let mut touch = TouchFeedback::default();
            #[cfg(all(feature = "touchkey-feedback", not(feature = "m4-peripherals")))]
            // SAFETY: The EVB assigns PC2/PC3 and PA5 to this foreground.
            let touch_ready = unsafe {
                gpio::configure_output(LED_PIN, !LED_ACTIVE_HIGH);
                touchkey::initialize(TOUCH_KEYS)
            };
            #[cfg(feature = "m4-peripherals")]
            // SAFETY: The DEV0.2 M4 firmware owns the panel, PA4/PWM4 and PA5.
            let touch_ready = unsafe {
                gpio::configure_output(LED_PIN, !LED_ACTIVE_HIGH);
                fr8029d_chip::pwm::initialize_pa4();
                touchkey::initialize_panel(fr8029d_evb::TOUCH_PANEL)
            };
            #[cfg(feature = "m4-peripherals")]
            let mut m4_panel = M4Panel::new();
            #[cfg(feature = "m4-peripherals")]
            let panel_report = Cell::new(PanelReport {
                ready: touch_ready,
                ..PanelReport::default()
            });
            #[cfg(feature = "m4-peripherals")]
            let capture = DemoCapture::new();
            #[cfg(feature = "m4-peripherals")]
            diagnostic(14, 0);
            #[cfg(feature = "touchkey-feedback")]
            {
                for index in 9..=12 {
                    diagnostic(index, 0);
                }
                diagnostic(
                    8,
                    if touch_ready {
                        0x544f_5543
                    } else {
                        0x544b_4552
                    },
                );
            }
            #[cfg(feature = "ble-gatt-ota")]
            // SAFETY: This maintenance image exclusively owns QSPI; acquisition is disabled.
            let Ok(mut ota) = (unsafe { crate::qspi_slots::ota_receiver() }) else {
                report_fault(APP_FAULT, 8);
                loop {
                    spin_loop();
                }
            };
            #[cfg(all(
                feature = "ble-gatt-ota-ab",
                not(any(feature = "ble-dual-role", feature = "ble-peripheral-signed"))
            ))]
            let mut ota = {
                use fr8029d_bringup::{boot_policy::Slot, ota::Receiver, ota_ab_flash::SlotFlash};
                let running = if cfg!(feature = "boot-slot-a") {
                    Slot::A
                } else {
                    Slot::B
                };
                // SAFETY: Startup checked the linked entry. The BLE foreground
                // is the sole writer and confirms its slot before any request.
                let flash = unsafe { SlotFlash::new(running) };
                Receiver::new_ab(
                    flash,
                    running,
                    *include_bytes!(concat!(env!("OUT_DIR"), "/ota-manifest.bin")),
                )
            };
            #[cfg(all(feature = "ble-gatt-ota", not(feature = "wearable-secure-probe")))]
            let mut receive = |frame: Option<&[u8]>| {
                if let Some(frame) = frame {
                    ota.receive(frame).is_ok()
                } else {
                    ota.suspend();
                    true
                }
            };
            #[cfg(all(
                not(any(feature = "ble-dual-role", feature = "ble-peripheral-signed")),
                any(feature = "ble-gatt-ota-ab", feature = "wearable-secure-probe")
            ))]
            let mut ota_wait_from = None;
            #[cfg(all(
                not(any(feature = "ble-dual-role", feature = "ble-peripheral-signed")),
                any(feature = "ble-gatt-ota-ab", feature = "wearable-secure-probe")
            ))]
            let mut receive = |request: Option<(&[u8], &Waker)>| {
                use fr8029d_bringup::gatt_runner::OtaReply;
                use fr8029d_bringup::wake::{OtaWindowAction, ota_window_action};

                let Some((frame, waker)) = request else {
                    ota.suspend();
                    ota_wait_from = None;
                    return Poll::Ready(OtaReply::Accepted);
                };
                let mut blocked = None;
                let step = ota.poll_receive_with_budget(frame, |budget_us| {
                    let radio = wake::radio_deadline();
                    let now = wake::snapshot();
                    if now.is_some_and(|now| {
                        fr8029d_bringup::wake::connection_work_fits(now, radio, budget_us)
                    }) {
                        return true;
                    }
                    blocked = Some((now, radio));
                    false
                });
                match ota_window_action(&mut ota_wait_from, blocked) {
                    OtaWindowAction::WaitForRadio => return Poll::Pending,
                    OtaWindowAction::Retry => {
                        ota.suspend();
                        return Poll::Ready(OtaReply::Retry);
                    }
                    OtaWindowAction::Continue => {}
                }
                if step.is_pending() {
                    waker.wake_by_ref();
                }
                step.map(|result| {
                    if result.is_ok() {
                        OtaReply::Accepted
                    } else {
                        OtaReply::Rejected
                    }
                })
            };
            #[cfg(all(feature = "ble-gatt-ota", not(feature = "wearable-secure-probe")))]
            let mut app = pin!(fr8029d_bringup::gatt_runner::run_event_driven_ota(
                backend,
                &mut resources,
                identity,
                |event| report.record(event),
                &mut receive
            ));
            #[cfg(all(
                not(any(feature = "ble-dual-role", feature = "ble-peripheral-signed")),
                any(feature = "ble-gatt-ota-ab", feature = "wearable-secure-probe")
            ))]
            let mut app = pin!(fr8029d_bringup::gatt_runner::run_event_driven_stepped_ota(
                backend,
                &mut resources,
                identity,
                |event| report.record(event),
                &mut receive
            ));
            #[cfg(feature = "ble-peripheral-signed")]
            let mut app = pin!(super::ota_board::run_peripheral(
                backend,
                &mut resources,
                identity,
                |event| report.record(event),
            ));
            #[cfg(feature = "ble-dual-role")]
            let mut app = pin!(super::dual::run(
                backend,
                &mut resources,
                identity,
                |event| report.record(event),
            ));
            #[cfg(not(any(
                feature = "ble-gatt-ota",
                feature = "ble-gatt-ota-ab",
                feature = "mic1-acquisition",
                feature = "touchkey-feedback"
            )))]
            #[cfg(not(feature = "fr8026d-maintenance"))]
            let mut app = pin!(run_gatt(backend, &mut resources, identity, |event| {
                report.record(event);
            }));
            #[cfg(all(
                feature = "touchkey-feedback",
                not(feature = "m4-peripherals"),
                not(any(
                    feature = "ble-gatt-ota",
                    feature = "ble-gatt-ota-ab",
                    feature = "mic1-acquisition"
                ))
            ))]
            let mut app = pin!(
                fr8029d_bringup::gatt_runner::run_event_driven_with_application(
                    backend,
                    &mut resources,
                    identity,
                    |event| report.record(event),
                    None,
                    (),
                )
            );
            #[cfg(feature = "fr8026d-maintenance")]
            let mut app = pin!(crate::fr26_maintenance::run(
                backend,
                &mut resources,
                identity,
                |event| report.record(event),
                board
            ));
            #[cfg(feature = "m4-peripherals")]
            let mut app = pin!(
                fr8029d_bringup::gatt_runner::run_event_driven_with_application(
                    backend,
                    &mut resources,
                    identity,
                    |event| report.record(event),
                    None,
                    M4Session::new(&capture, &panel_report, || TIME.now()),
                )
            );
            #[cfg(feature = "mic1-acquisition")]
            // SAFETY: This runner owns SARADC on the FR8029D EVB. In the
            // layout-v1 image, reset has copied the SRAM commands, both
            // config slots are dedicated to this session, and QSPI is
            // reserved before advertising and after a confirmed disconnect.
            // The image forbids OTA and requires no competing DMA or debugger.
            let mic1 = unsafe { fr8029d_bringup::mic_session::MicSession::new() };
            #[cfg(feature = "mic1-acquisition")]
            let mut app = pin!(
                fr8029d_bringup::gatt_runner::run_event_driven_with_application(
                    backend,
                    &mut resources,
                    identity,
                    |event| report.record(event),
                    None,
                    mic1,
                )
            );
            #[cfg(feature = "ble-gatt-event-driven")]
            let waker = wake::waker();
            #[cfg(feature = "ble-gatt-event-driven")]
            let mut context = Context::from_waker(&waker);
            #[cfg(not(feature = "ble-gatt-event-driven"))]
            let mut context = Context::from_waker(Waker::noop());
            loop {
                #[cfg(feature = "ble-gatt-event-driven")]
                {
                    wake::begin_pass();
                    critical_section::with(|cs| HOST_DEADLINE.borrow(cs).set(None));
                }
                if let Poll::Ready(error) = app.as_mut().poll(&mut context) {
                    report_fault(APP_FAULT, app_fault(&error));
                    break;
                }
                // Also sample when the idle Host performs no time queries.
                #[cfg(feature = "ble-gatt-event-driven")]
                let snapshot = wake::snapshot();
                #[cfg(feature = "ble-gatt-event-driven")]
                let (now_us, fault) = TIME.sample_precise(snapshot);
                #[cfg(not(feature = "ble-gatt-event-driven"))]
                let (_, fault) = TIME.sample();
                if let Some(fault) = fault {
                    report_fault(CLOCK_FAULT, fault as u32);
                    break;
                }
                #[cfg(feature = "touchkey-feedback")]
                if touch_ready {
                    // The TouchKey lease uses wrapping subtraction in a 32-bit clock.
                    #[allow(clippy::cast_possible_truncation)]
                    let touch_now_us = now_us as u32;
                    #[cfg(not(feature = "m4-peripherals"))]
                    service_touch(&mut touch, touch_now_us);
                    #[cfg(feature = "m4-peripherals")]
                    m4_panel.service(&mut touch, &panel_report, touch_now_us);
                }
                #[cfg(feature = "m4-peripherals")]
                capture.poll(now_us);
                #[cfg(feature = "ble-gatt-event-driven")]
                if let Some(now) = snapshot {
                    let radio = wake::radio_deadline();
                    let host = critical_section::with(|cs| HOST_DEADLINE.borrow(cs).get());
                    let delay = next_delay_us(now, now_us, radio, host);
                    #[cfg(feature = "mic1-acquisition")]
                    let delay = fr8029d_bringup::mic_session::acquisition_wake_delay(delay);
                    #[cfg(feature = "m4-peripherals")]
                    let delay = match (delay, capture.delay_us(now_us)) {
                        (Some(ble), Some(sample)) => Some(ble.min(sample)),
                        (ble, sample) => ble.or(sample),
                    };
                    #[cfg(feature = "touchkey-feedback")]
                    let delay = if touch_ready {
                        let period = touchkey::SCAN_INTERVAL_US;
                        Some(delay.unwrap_or(period).min(period))
                    } else {
                        delay
                    };
                    wake::wait(
                        delay,
                        matches!(radio, Some(RadioDeadline::Completion { .. })),
                    );
                }
            }
            #[cfg(feature = "touchkey-feedback")]
            // SAFETY: This foreground owns the LED output until it stops.
            unsafe {
                gpio::set_output(LED_PIN, !LED_ACTIVE_HIGH);
            }
            #[cfg(feature = "m4-peripherals")]
            // SAFETY: This foreground initialized PWM4 and owns PA4.
            unsafe {
                fr8029d_chip::pwm::set_pa4(false);
            }
        } else {
            report_fault(APP_FAULT, 1);
        }
        diagnostic(PHASE, FAULTED);
        loop {
            spin_loop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ClockFault, CoarseTime};

    #[test]
    fn test_should_extend_the_coarse_clock_across_wrap_with_half_tick_precision() {
        let mut time = CoarseTime::new();
        assert_eq!(time.sample(None), 0);
        assert_eq!(time.sample(Some(0x0fff_fffe)), 0);
        assert_eq!(time.sample(Some(0x0fff_ffff)), 312);
        assert_eq!(time.sample(Some(0)), 625);
        assert_eq!(time.sample(Some(1)), 937);
        assert_eq!(time.sample(Some(2)), 1250);
        assert_eq!(time.fault, None);
    }

    #[test]
    fn test_should_hold_time_on_a_backward_clock_sample() {
        let mut time = CoarseTime::new();
        assert_eq!(time.sample(Some(32)), 0);
        assert_eq!(time.sample(Some(35)), 937);
        assert_eq!(time.sample(Some(34)), 937);
        assert_eq!(time.fault, Some(ClockFault::Discontinuity));
        assert_eq!(time.sample(Some(36)), 937);
    }

    #[test]
    fn test_should_hold_time_on_a_latch_timeout_after_the_first_sample() {
        let mut time = CoarseTime::new();
        assert_eq!(time.sample(Some(12)), 0);
        assert_eq!(time.sample(Some(14)), 625);
        assert_eq!(time.sample(None), 625);
        assert_eq!(time.fault, Some(ClockFault::LatchTimeout));
    }

    #[test]
    fn time_keeps_progress_after_the_baseband_clock_restarts() {
        let mut time = CoarseTime::new();
        assert_eq!(time.sample(Some(1_000)), 0);
        assert_eq!(time.sample(Some(1_004)), 1_250);
        time.rebase(2);
        assert_eq!(time.sample(Some(2)), 1_562);
        assert_eq!(time.sample(Some(3)), 1_875);
        assert_eq!(time.fault, None);
    }
}
