//! Reference wiring only. Enabling a feature opts into its startup probe.
#[cfg(not(feature = "uart1-rx-diag"))]
use super::fail;
use super::{AtomicU32, Bus, Relaxed, hw};

// Startup has a single owner. A terminal interrupt can preempt any stage.
// One-shot I2C and ADC already disable themselves on returning from a transfer.
// SPI and PWM stay owned across later stages. Never relinquish the static route.
#[unsafe(no_mangle)]
static OPTIONAL_STAGE: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
pub(super) static CLEANUP: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "i2c")]
const I2C: u32 = 1;
#[cfg(feature = "spi")]
const SPI: u32 = 2;
#[cfg(feature = "adc")]
const ADC: u32 = 3;
#[cfg(feature = "pwm")]
const PWM: u32 = 4;
const ARMED: u32 = 5;

// Bit 8 applies only to the current SPI or PWM stage. Publishing it before
// MMIO prevents a terminal interrupt from issuing a second uncertain stop.
#[cfg(any(feature = "spi", feature = "pwm"))]
const VERIFY_ONLY: u32 = 1 << 8;
#[cfg(any(feature = "spi", feature = "pwm"))]
#[inline(never)]
pub(super) fn switching(value: u32) {
    let stage = OPTIONAL_STAGE.load(Relaxed) & 0xff;
    OPTIONAL_STAGE.store(stage | if value == 0 { VERIFY_ONLY } else { 0 }, Relaxed);
}

pub(super) fn interrupted() {
    let stage = OPTIONAL_STAGE.load(Relaxed) & 0xff;
    CLEANUP.fetch_or(0x8000_0000 | (stage << 16), Relaxed);
}

/// Interrupts are masked and the interrupted owner can never resume.
/// Bits 0..7 record cleanup failures, bits 8..15 record residual resources.
/// A live or possibly live WDT is retained, never fed or disabled here.
pub(super) fn shutdown() {
    #[cfg(all(feature = "sdk-replay", feature = "pwm", feature = "watchdog"))]
    super::replay::SHUTDOWNS.fetch_add(1, Relaxed);
    let owner = OPTIONAL_STAGE.load(Relaxed);
    let stage = owner & 0xff;
    if stage == 0 {
        return;
    }
    // Keep the active owner until cleanup completes so a nested exception
    // can always report the interrupted stage.
    let prior = CLEANUP.load(Relaxed);
    #[cfg(any(feature = "i2c", feature = "spi", feature = "pwm", feature = "adc"))]
    let mut failed = 0u32;
    #[cfg(not(any(feature = "i2c", feature = "spi", feature = "pwm", feature = "adc")))]
    let failed = 0u32;
    #[cfg(feature = "pwm")]
    if stage >= PWM {
        let stopped = if owner == (PWM | VERIFY_ONLY) {
            hw::pwm::check_stopped(&mut Bus)
        } else {
            hw::pwm::stop(&mut Bus)
        };
        if stopped.is_err() {
            failed |= 8;
        }
        // Reference wiring only. Disconnect ALT2 even if the timer is stuck.
        if hw::Registers::read(&mut Bus, hw::Register::Gate) & (1 << 20) == 0
            || hw::gpio_input(&mut Bus, hw::Port::A, 4, false).is_err()
        {
            failed |= 32;
        }
    }
    #[cfg(feature = "adc")]
    if stage == ADC && !hw::adc::stopped(&mut Bus) {
        failed |= 4;
    }
    #[cfg(feature = "spi")]
    if stage >= SPI && hw::spi::shutdown(&mut Bus, owner == (SPI | VERIFY_ONLY)).is_err() {
        failed |= 2;
    }
    #[cfg(feature = "i2c")]
    if stage == I2C && !hw::i2c::disabled(&mut Bus) {
        failed |= 1;
    }
    let residual = failed | if stage == ARMED { 16 } else { 0 };
    CLEANUP.store(prior | failed | (residual << 8), Relaxed);
    OPTIONAL_STAGE.store(0, Relaxed);
}

pub(super) struct Devices {
    #[cfg(feature = "watchdog")]
    dog: hw::watchdog::Watchdog,
}

#[cfg(feature = "watchdog")]
impl Devices {
    pub(super) fn feed(&self) {
        if self.dog.feed(&mut Bus).is_err() {
            fail(36)
        }
    }
}

#[cfg(feature = "i2c")]
#[unsafe(no_mangle)]
static I2C_SAMPLE: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "spi")]
#[unsafe(no_mangle)]
static SPI_SAMPLE: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "adc")]
#[unsafe(no_mangle)]
static ADC_SAMPLE: AtomicU32 = AtomicU32::new(0);

pub(super) fn start() -> Devices {
    #[cfg(any(
        feature = "i2c",
        feature = "spi",
        feature = "pwm",
        feature = "uart1",
        feature = "uart2"
    ))]
    {
        use mh1902t_chip::{PinPlan, Route};
        let mut pins = PinPlan::default();
        #[cfg(feature = "uart2")]
        if pins.reserve_uart2_pc10().is_err() {
            fail(30)
        }
        for route in [
            Route::Uart0,
            Route::Jtag,
            #[cfg(feature = "uart1")]
            Route::Uart1,
            #[cfg(feature = "i2c")]
            Route::I2c0,
            #[cfg(feature = "spi")]
            Route::Spi0,
            #[cfg(feature = "pwm")]
            Route::Pwm4Pa4,
        ] {
            if pins.reserve(route).is_err() {
                #[cfg(feature = "uart1-rx-diag")]
                {
                    super::uart1::stop_start(*b"PINS");
                    return Devices {};
                }
                #[cfg(not(feature = "uart1-rx-diag"))]
                fail(30)
            }
        }
    }
    #[cfg(all(
        not(feature = "uart1-rx-diag"),
        any(
            feature = "i2c",
            feature = "spi",
            feature = "pwm",
            feature = "watchdog",
            feature = "uart1",
            feature = "uart2"
        )
    ))]
    let clocks = hw::Clocks::read(&mut Bus).unwrap_or_else(|_| fail(12));
    #[cfg(feature = "uart1-rx-diag")]
    let Ok(clocks) = hw::Clocks::read(&mut Bus) else {
        super::uart1::stop_start(*b"CLKS");
        return Devices {};
    };
    #[cfg(feature = "uart1")]
    super::uart1::start(clocks);
    #[cfg(feature = "uart2")]
    super::uart2::start(clocks);
    #[cfg(feature = "i2c")]
    {
        use hw::i2c::{Controller, I2c, NormalAddress7};
        let mut io = Bus;
        OPTIONAL_STAGE.store(I2C, Relaxed);
        let mut bus = I2c::new(&mut io, clocks, 16384).unwrap_or_else(|_| fail(31));
        let mut data = [0; 2];
        let address = NormalAddress7::new(0x48).unwrap_or_else(|_| fail(31));
        if bus.read(address, &mut data).is_err() {
            CLEANUP.store(u32::from(bus.disable_failed()), Relaxed);
            fail(31)
        }
        I2C_SAMPLE.store(u32::from(u16::from_be_bytes(data)), Relaxed);
    }
    #[cfg(feature = "spi")]
    {
        use hw::spi::{Spi, SpiDevice};
        let mut io = Bus;
        OPTIONAL_STAGE.store(SPI | VERIFY_ONLY, Relaxed);
        let mut dev = Spi::new(&mut io, clocks, 1_000_000, 16384, |ns| {
            // Conservative lower bound of one core cycle per spin.
            for _ in 0..(u64::from(ns) * u64::from(clocks.core_hz())).div_ceil(1_000_000_000) {
                core::hint::spin_loop();
            }
        })
        .unwrap_or_else(|_| fail(32));
        let mut data = [0xff];
        if dev.transfer_in_place(&mut data).is_err() {
            if dev.release_failed() {
                CLEANUP.store(2, Relaxed);
            }
            fail(32)
        }
        SPI_SAMPLE.store(u32::from(data[0]), Relaxed);
    }
    #[cfg(feature = "adc")]
    {
        OPTIONAL_STAGE.store(ADC, Relaxed);
        let sample = hw::adc::sample_vbat_tracked(&mut Bus, 16384, || CLEANUP.store(4, Relaxed))
            .unwrap_or_else(|_| fail(35));
        ADC_SAMPLE.store(u32::from(sample), Relaxed);
    }
    #[cfg(feature = "pwm")]
    {
        OPTIONAL_STAGE.store(PWM | VERIFY_ONLY, Relaxed);
        if hw::pwm::start(&mut Bus, clocks, 1000, 250).is_err() {
            fail(33)
        }
    }
    Devices {
        #[cfg(feature = "watchdog")]
        dog: hw::watchdog::start_tracked(&mut Bus, clocks, 3000, || {
            OPTIONAL_STAGE.store(ARMED, Relaxed)
        })
        .unwrap_or_else(|_| fail(34)),
    }
}

#[cfg(all(
    feature = "sdk-replay",
    any(
        feature = "i2c",
        feature = "spi",
        feature = "pwm",
        feature = "adc",
        feature = "watchdog"
    )
))]
pub(super) fn check_samples() {
    #[cfg(feature = "i2c")]
    if I2C_SAMPLE.load(Relaxed) != 0x1234 {
        fail(37)
    }
    #[cfg(feature = "spi")]
    if SPI_SAMPLE.load(Relaxed) != 0xa5 {
        fail(37)
    }
    #[cfg(feature = "adc")]
    if ADC_SAMPLE.load(Relaxed) != 513 {
        fail(37)
    }
}
