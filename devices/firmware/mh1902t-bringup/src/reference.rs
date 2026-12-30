//! MH1902T ROM handoff reference. No board-specific LED or product pin assumption.
#![cfg_attr(not(feature = "sdk-replay"), no_std, no_main)]

use core::{
    arch::{asm, global_asm},
    panic::PanicInfo,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};
use mh1902t_chip::peripherals::{self as hw, Register, Registers};

#[cfg(any(
    feature = "i2c",
    feature = "spi",
    feature = "pwm",
    feature = "watchdog",
    feature = "adc"
))]
#[path = "optional.rs"]
mod optional;

#[cfg(feature = "sdk-replay")]
#[path = "replay.rs"]
mod replay;
#[cfg(feature = "sdk-replay")]
use replay::Bus;

#[cfg(not(feature = "sdk-replay"))]
struct Bus;
#[cfg(not(feature = "sdk-replay"))]
impl Registers for Bus {
    #[cfg(any(feature = "spi", feature = "pwm"))]
    #[inline(always)]
    fn write_output(&mut self, register: Register, value: u32) {
        optional::switching(value);
        self.write(register, value);
    }

    #[cfg_attr(
        any(
            feature = "i2c",
            feature = "spi",
            feature = "pwm",
            feature = "watchdog",
            feature = "adc"
        ),
        inline(always)
    )]
    fn read(&mut self, r: Register) -> u32 {
        // SAFETY: the closed register set specifies each alignment and width.
        unsafe {
            match r.access() {
                hw::Access::TrimByte => u32::from((r.address() as *const u8).read_volatile()),
                hw::Access::Halfword => u32::from((r.address() as *const u16).read_volatile()),
                hw::Access::Word => (r.address() as *const u32).read_volatile(),
            }
        }
    }
    #[cfg_attr(
        any(
            feature = "i2c",
            feature = "spi",
            feature = "pwm",
            feature = "watchdog",
            feature = "adc"
        ),
        inline(always)
    )]
    fn write(&mut self, r: Register, v: u32) {
        // SAFETY: startup or the sole task owns these aligned registers.
        unsafe {
            match r.access() {
                hw::Access::TrimByte => fail(39),
                hw::Access::Halfword => (r.address() as *mut u16).write_volatile(v as u16),
                hw::Access::Word => (r.address() as *mut u32).write_volatile(v),
            }
        }
    }
}

const OPTIONAL: bool = cfg!(any(
    feature = "i2c",
    feature = "spi",
    feature = "pwm",
    feature = "watchdog",
    feature = "adc"
));

// SAFETY: reference.x binds the initial MSP, 49 vectors and RAM initialization.
global_asm!(include_str!("reference.s"), optional = const OPTIONAL as u32);
#[unsafe(no_mangle)]
static INITIALIZED: AtomicU32 = AtomicU32::new(0x1902_0001);
#[unsafe(no_mangle)]
static TIMER_EVENTS: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
static DIAGNOSTIC: AtomicU32 = AtomicU32::new(0);
static UNOBSERVED: AtomicU32 = AtomicU32::new(0);
static CORE: AtomicU32 = AtomicU32::new(0);
#[cfg(not(feature = "freertos"))]
static TICKS: AtomicU32 = AtomicU32::new(0);

fn fail(code: u32) -> ! {
    // SAFETY: stop dispatching interrupts before publishing the terminal error.
    unsafe {
        asm!("cpsid i", options(nostack));
    }
    // PRIMASK cannot block NMI or HardFault. Never restart an interrupted
    // cleanup or overwrite the first failure with the second one.
    #[cfg(any(
        feature = "i2c",
        feature = "spi",
        feature = "pwm",
        feature = "watchdog",
        feature = "adc"
    ))]
    if let Err(first) = DIAGNOSTIC.compare_exchange(0, code, Relaxed, Relaxed) {
        optional::interrupted();
        terminal(first);
    }
    #[cfg(not(any(
        feature = "i2c",
        feature = "spi",
        feature = "pwm",
        feature = "watchdog",
        feature = "adc"
    )))]
    DIAGNOSTIC.store(code, Relaxed);
    #[cfg(any(feature = "logging", feature = "diagnostics"))]
    moteframe_services::BOOT.fail(code);
    #[cfg(any(
        feature = "i2c",
        feature = "spi",
        feature = "pwm",
        feature = "watchdog",
        feature = "adc"
    ))]
    {
        optional::shutdown();
        #[cfg(feature = "sdk-replay")]
        if replay::fault() == 21 {
            optional::shutdown();
        }
    }
    terminal(code)
}

fn terminal(_code: u32) -> ! {
    #[cfg(feature = "sdk-replay")]
    replay::exit(_code);
    #[cfg(not(feature = "sdk-replay"))]
    loop {
        // SAFETY: terminal path, never resumes peripheral operations.
        unsafe {
            asm!("wfi", options(nostack));
        }
    }
}
#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    fail(1)
}
#[unsafe(no_mangle)]
extern "C" fn Unexpected() -> ! {
    fail(2)
}
#[unsafe(no_mangle)]
extern "C" fn HardFault() -> ! {
    fail(3)
}
#[cfg(feature = "freertos")]
#[unsafe(no_mangle)]
extern "C" fn KernelAssert() -> ! {
    fail(4)
}
#[cfg(feature = "freertos")]
#[unsafe(no_mangle)]
extern "C" fn SchedulerError() -> ! {
    fail(5)
}
#[cfg(feature = "freertos")]
#[unsafe(no_mangle)]
extern "C" fn StackOverflow() -> ! {
    fail(6)
}
#[cfg(feature = "freertos")]
#[unsafe(no_mangle)]
extern "C" fn mh_core_clock_hz() -> u32 {
    CORE.load(Relaxed)
}
#[cfg(not(feature = "freertos"))]
#[unsafe(no_mangle)]
extern "C" fn Svc() -> ! {
    fail(2)
}
#[cfg(not(feature = "freertos"))]
#[unsafe(no_mangle)]
extern "C" fn PendSv() -> ! {
    fail(2)
}
#[cfg(not(feature = "freertos"))]
#[unsafe(no_mangle)]
extern "C" fn SysTick() {
    TICKS.fetch_add(1, Relaxed);
}

#[unsafe(no_mangle)]
extern "C" fn Timer0() {
    if !hw::ack_timer(&mut Bus) {
        fail(7);
    }
    TIMER_EVENTS.fetch_add(1, Relaxed);
    // TIMM0 remains live even if the core tick or heartbeat task stalls.
    if UNOBSERVED.fetch_add(1, Relaxed) >= 5 {
        fail(22);
    }
}

fn enable_irq() {
    // SAFETY: privileged reset code owns NVIC with PRIMASK set. IRQ9 uses
    // priority 12/15 and makes no kernel calls. Leave other lines disabled.
    unsafe {
        let mask = 1u32 << hw::TIMER_IRQ;
        (0xe000_ed0c as *mut u32).write_volatile(0x05fa_0000);
        (0xe000_e409 as *mut u8).write_volatile(0xc0);
        (0xe000_e280 as *mut u32).write_volatile(mask);
        (0xe000_e100 as *mut u32).write_volatile(mask);
        asm!("dsb", "isb", options(nostack));
        if (0xe000_e100 as *const u32).read_volatile() & mask == 0
            || (0xe000_e409 as *const u8).read_volatile() != 0xc0
        {
            Bus.write(Register::Control, 0);
            fail(8);
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn reference_main() -> ! {
    #[cfg(any(feature = "logging", feature = "diagnostics"))]
    moteframe_services::BOOT.start();
    if INITIALIZED.swap(0, Relaxed) != 0x1902_0001 {
        fail(9);
    }
    if TIMER_EVENTS.load(Relaxed) != 0 || CORE.load(Relaxed) != 0 {
        fail(10);
    }
    // SAFETY: read-only check of VTOR and SCR after the handoff barriers.
    unsafe {
        if (0xe000_ed08 as *const u32).read_volatile() != 0x0100_1000
            || (0xe000_ed10 as *const u32).read_volatile() & 6 != 0
        {
            fail(11);
        }
    }
    #[cfg(feature = "resources")]
    {
        use moteframe_services::resources::Map;
        const UART0: u32 = 1;
        const TIMM0: u32 = 2;
        const SYSTICK: u32 = 4;
        const I2C: u32 = 8;
        const SPI: u32 = 16;
        const PWM_PAD: u32 = 32;
        const ADC: u32 = 64;
        const WATCHDOG: u32 = 128;
        // Only the offline reference wiring. PinPlan separately checks pad aliases.
        const REQUIRED: u32 = UART0 | TIMM0 | SYSTICK | I2C | SPI | PWM_PAD | ADC | WATCHDOG;
        let request = UART0
            | TIMM0
            | SYSTICK
            | (u32::from(cfg!(feature = "i2c")) * I2C)
            | (u32::from(cfg!(feature = "spi")) * SPI)
            | (u32::from(cfg!(feature = "pwm")) * PWM_PAD)
            | (u32::from(cfg!(feature = "adc")) * ADC)
            | (u32::from(cfg!(feature = "watchdog")) * WATCHDOG);
        #[cfg(feature = "sdk-replay")]
        let request = if replay::fault() == 40 {
            request | 256
        } else {
            request
        };
        static BOARD: Map = Map::new(0, REQUIRED);
        // The startup owner retains this entire route until reset.
        if BOARD.claim(0, request).is_err() {
            fail(40)
        }
    }
    let clocks = match hw::initialize(&mut Bus) {
        Ok(c) => c,
        Err(hw::Error::Clock) => fail(12),
        Err(hw::Error::Baud) => fail(13),
        Err(_) => fail(14),
    };
    CORE.store(clocks.core_hz(), Relaxed);
    if !OPTIONAL {
        // Like UART_Polling, prove TX before relying on the timer or scheduler.
        // A marker is not a beat. M4 must remain silent on failed device startup.
        BOOT_RX_ERROR.store(hw::discard_startup_rx_error(&mut Bus), Relaxed);
        transmit(b'U');
    }
    if hw::start_timer(&mut Bus, clocks).is_err() {
        fail(15);
    }
    // Clear stale NVIC pending state only after the peripheral EOI.
    enable_irq();
    #[cfg(feature = "freertos")]
    // SAFETY: interrupts remain masked, port owns SysTick and unmasks on first task.
    unsafe {
        mh1902t_bringup::start_scheduler()
    }
    #[cfg(not(feature = "freertos"))]
    {
        // SAFETY: bare-metal owns SysTick and the core vectors.
        unsafe {
            // Match CMSIS SysTick_Config. The RTOS owns its own tick priority.
            (0xe000_ed23 as *mut u8).write_volatile(0xf0);
            (0xe000_e014 as *mut u32).write_volatile(clocks.reload());
            (0xe000_e018 as *mut u32).write_volatile(0);
            (0xe000_e010 as *mut u32).write_volatile(7);
            asm!("cpsie i", "isb", options(nostack));
        }
        heartbeat(core::ptr::null_mut())
    }
}

fn ticks() -> u32 {
    #[cfg(feature = "freertos")]
    // SAFETY: task context only, 32-bit tick.
    unsafe {
        mh1902t_bringup::xTaskGetTickCount()
    }
    #[cfg(not(feature = "freertos"))]
    TICKS.load(Relaxed)
}

fn wait() {
    let start = ticks();
    #[cfg(feature = "freertos")]
    // SAFETY: heartbeat is the only application task and owns no lock.
    unsafe {
        mh1902t_bringup::vTaskDelay(100);
    }
    #[cfg(not(feature = "freertos"))]
    while ticks().wrapping_sub(start) < 100 {
        mh1902t_bringup::wait_for_interrupt();
    }
    if !(100..=101).contains(&ticks().wrapping_sub(start)) {
        fail(16);
    }
}

#[unsafe(no_mangle)]
static RX_COUNT: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
static BOOT_RX_ERROR: AtomicU32 = AtomicU32::new(0);

fn transmit(byte: u8) {
    match hw::send(&mut Bus, byte, 16_384) {
        Ok(()) => {}
        Err(hw::Error::TxUncertain) => fail(23),
        Err(_) => fail(19),
    }
}

#[unsafe(no_mangle)]
extern "C" fn heartbeat(_: *mut core::ffi::c_void) -> ! {
    #[cfg(any(
        feature = "i2c",
        feature = "spi",
        feature = "pwm",
        feature = "watchdog",
        feature = "adc"
    ))]
    let _devices = optional::start();
    #[cfg(any(feature = "logging", feature = "diagnostics"))]
    moteframe_services::BOOT.ready();
    let mut startup = !OPTIONAL && BOOT_RX_ERROR.load(Relaxed) == 0;
    #[cfg(not(feature = "sdk-replay"))]
    loop {
        observe_three_beats(&mut startup);
        #[cfg(feature = "watchdog")]
        _devices.feed();
    }
    #[cfg(feature = "sdk-replay")]
    {
        observe_three_beats(&mut startup);
        #[cfg(feature = "watchdog")]
        _devices.feed();
        replay::done();
    }
}

fn observe_three_beats(startup: &mut bool) {
    let first = TIMER_EVENTS.load(Relaxed);
    for _ in 0..3 {
        // SAFETY: periodic SysTick, neither runtime uses COUNTFLAG.
        unsafe {
            if (0xe000_e010 as *const u32).read_volatile() & 7 != 7
                || (0xe000_e014 as *const u32).read_volatile() != CORE.load(Relaxed) / 1000 - 1
            {
                fail(17);
            }
        }
        #[cfg(feature = "sdk-replay")]
        replay::before_wait();
        wait();
        UNOBSERVED.store(0, Relaxed);
        // Allow one stale RX fault across handoff and the first sample only.
        // Persistent or later faults still fail the normal receive check below.
        if core::mem::take(startup) {
            BOOT_RX_ERROR.store(hw::discard_startup_rx_error(&mut Bus), Relaxed);
        }
        match hw::receive(&mut Bus) {
            Ok(Some(_)) => {
                RX_COUNT.fetch_add(1, Relaxed);
            }
            Ok(None) => {}
            Err(_) => fail(18),
        }
        transmit(b'.');
    }
    let events = TIMER_EVENTS.load(Relaxed).wrapping_sub(first);
    if !(2..=4).contains(&events) || (cfg!(feature = "sdk-replay") && events != 3) {
        fail(20);
    }
}
