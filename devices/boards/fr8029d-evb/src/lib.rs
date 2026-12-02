//! Wiring and analog configuration for the FR8029D DEV0.2 evaluation board.
#![no_std]

#[cfg(all(feature = "gpio", target_arch = "arm"))]
pub use fr8029d_chip::gpio;
#[cfg(all(feature = "i2c0", target_arch = "arm"))]
pub use fr8029d_chip::i2c::I2c0;
#[cfg(feature = "mic1")]
pub use fr8029d_chip::saradc;
#[cfg(feature = "touchkey")]
pub use fr8029d_chip::touchkey;

/// MIC1 is AC-coupled through C45/C46 to `MIC_INP`/`MIC_INN` on pins 46/47.
/// R71 supplies `MIC_BIAS` from pin 60. PC14/PC15 are the separate ASP input.
#[cfg(feature = "mic1")]
pub const MIC1: saradc::MicrophoneConfig = saradc::MicrophoneConfig {
    input: saradc::Input::DedicatedDifferential,
    bias: saradc::Bias::Volts0_8,
};

/// DEV0.2 schematic labels TK2 and TK6 wired through R56 and R58.
#[cfg(feature = "touchkey")]
pub const TOUCH_KEYS: [touchkey::Electrode; 2] =
    [touchkey::Electrode::Pc2, touchkey::Electrode::Pc3];

/// DEV0.2 scan order: two keys, three slider pads, then three wheel pads.
#[cfg(feature = "touchkey")]
pub const TOUCH_PANEL: [touchkey::Electrode; 8] = [
    TOUCH_KEYS[0],
    TOUCH_KEYS[1],
    touchkey::Electrode::Pc7,
    touchkey::Electrode::Pc8,
    touchkey::Electrode::Pc9,
    touchkey::Electrode::Pb14,
    touchkey::Electrode::Pc0,
    touchkey::Electrode::Pb15,
];

/// Port A output connected to the red user LED D7 via R52.
pub const LED_PIN: u8 = 5;

/// D7 is wired from PA5 through R52 to ground.
pub const LED_ACTIVE_HIGH: bool = true;

/// J7 pin 1 is PA0 (SCL), pin 2 is PA1 (SDA). Disconnect native USB OTG.
#[cfg(all(feature = "i2c0", target_arch = "arm"))]
pub const I2C0_PINS: fr8029d_chip::i2c::I2c0Pins = fr8029d_chip::i2c::I2c0Pins::Pa0Pa1;
