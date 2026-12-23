//! Reference wiring only. Enabling a feature opts into its startup probe.
#[cfg(any(feature = "spi", feature = "i2c", feature = "adc"))]
use super::{AtomicU32, Relaxed};
use super::{Bus, fail, hw};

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
    #[cfg(any(feature = "i2c", feature = "spi", feature = "pwm"))]
    {
        use mh1902t_chip::{PinPlan, Route};
        let mut pins = PinPlan::default();
        for route in [
            Route::Uart0,
            Route::Jtag,
            #[cfg(feature = "i2c")]
            Route::I2c0,
            #[cfg(feature = "spi")]
            Route::Spi0,
            #[cfg(feature = "pwm")]
            Route::Pwm4Pa4,
        ] {
            if pins.reserve(route).is_err() {
                fail(30)
            }
        }
    }
    #[cfg(any(
        feature = "i2c",
        feature = "spi",
        feature = "pwm",
        feature = "watchdog"
    ))]
    let clocks = hw::Clocks::read(&mut Bus).unwrap_or_else(|_| fail(12));
    #[cfg(feature = "i2c")]
    {
        use hw::i2c::{Controller, I2c, NormalAddress7};
        let mut io = Bus;
        let mut bus = I2c::new(&mut io, clocks, 16384).unwrap_or_else(|_| fail(31));
        let mut data = [0; 2];
        let address = NormalAddress7::new(0x48).unwrap_or_else(|_| fail(31));
        if bus.read(address, &mut data).is_err() {
            fail(31)
        }
        I2C_SAMPLE.store(u32::from(u16::from_be_bytes(data)), Relaxed);
    }
    #[cfg(feature = "spi")]
    {
        use hw::spi::{Spi, SpiDevice};
        let mut io = Bus;
        let mut dev = Spi::new(&mut io, clocks, 1_000_000, 16384, |ns| {
            // Conservative lower bound of one core cycle per spin.
            for _ in 0..(u64::from(ns) * u64::from(clocks.core_hz())).div_ceil(1_000_000_000) {
                core::hint::spin_loop();
            }
        })
        .unwrap_or_else(|_| fail(32));
        let mut data = [0xff];
        if dev.transfer_in_place(&mut data).is_err() {
            fail(32)
        }
        SPI_SAMPLE.store(u32::from(data[0]), Relaxed);
    }
    #[cfg(feature = "adc")]
    {
        let sample = hw::adc::sample_vbat(&mut Bus, 16384).unwrap_or_else(|_| fail(35));
        ADC_SAMPLE.store(u32::from(sample), Relaxed);
    }
    #[cfg(feature = "pwm")]
    if hw::pwm::start(&mut Bus, clocks, 1000, 250).is_err() {
        fail(33)
    }
    Devices {
        #[cfg(feature = "watchdog")]
        dog: hw::watchdog::start(&mut Bus, clocks, 3000).unwrap_or_else(|_| fail(34)),
    }
}

#[cfg(feature = "sdk-replay")]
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
