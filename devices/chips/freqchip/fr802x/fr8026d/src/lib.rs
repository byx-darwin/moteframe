//! FR8026D QFN32 chip support.
#![no_std]
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

#[cfg(feature = "jedec")]
pub mod flash;

#[cfg(feature = "factory-trim")]
pub use fr802x_common::factory_trim;

#[cfg(all(feature = "i2c", target_arch = "arm"))]
pub mod i2c {
    //! I²C masters on the fixed QFN32 port B routes.
    pub use fr802x_common::i2c::{I2c0Pb0Pb1 as I2c0, I2c1Pb2Pb3 as I2c1};
}

#[cfg(all(feature = "trng", target_arch = "arm"))]
pub use fr802x_common::trng;

#[cfg(feature = "pmu-pins")]
pub mod pmu_pins;

#[cfg(feature = "gpio")]
pub mod gpio;

#[cfg(feature = "pwm")]
pub mod pwm;

#[cfg(feature = "timer0")]
/// TIMER0 at a 24 MHz reference with the FR8026D APB0 bridge enabled.
pub mod timer0 {
    pub use fr802x_common::timer0::{IRQ_NUMBER, reload};
    #[cfg(target_arch = "arm")]
    pub use fr802x_common::timer0::{
        acknowledge_update, arm, initialize_with_apb0 as initialize, stop,
    };
}

#[cfg(feature = "touchkey")]
pub mod touchkey;

#[cfg(feature = "pc1-adc")]
pub mod pc1_adc;

#[cfg(feature = "battery")]
pub use fr802x_common::battery;

#[cfg(feature = "saradc")]
pub mod saradc {
    pub use fr802x_common::saradc::{Bias, Input, MicrophoneConfig, SAMPLE_RATE_HZ};
    #[cfg(target_arch = "arm")]
    pub use fr802x_common::saradc::{init_with_apb0 as init, poll_sample, stop, take_overflow};
}

#[cfg(feature = "radio")]
pub mod radio;

#[cfg(feature = "qspi")]
pub mod qspi;

#[cfg(all(feature = "boot-watchdog", target_arch = "arm"))]
pub use fr802x_common::boot_watchdog;
