//! Relocated dual-UART consumer. Real MPS2 NVIC and synthetic IRQ15 source.
use super::{AtomicU32, SeqCst, asm, enabled, exit, global_asm, masks};
use core::ptr::addr_of;

mod peripherals;

// SAFETY: this consumer alone exports the aligned startup sentinels.
#[unsafe(no_mangle)]
static LAYOUT_DATA: AtomicU32 = AtomicU32::new(0x1902_0001);
// SAFETY: the pre-VTOR hook and IRQ15 own this unique counter.
#[unsafe(no_mangle)]
static LAYOUT_BSS: AtomicU32 = AtomicU32::new(0);

// Exercise actual loaded bytes past the 32 KiB reference budget, not RAM.
// SAFETY: unique symbol for the host's end-of-payload corruption test.
#[unsafe(no_mangle)]
static LAYOUT_PAYLOAD: [u8; 32 * 1024 + 1] = [0xa5; 32 * 1024 + 1];

// SAFETY: the startup template and final linker script define these symbols.
// Only take their addresses. The stack limits are zero-sized boundaries.
unsafe extern "C" {
    static ReferenceVectors: [u32; 49];
    static __stack_bottom: [u8; 0];
    static __stack_top: [u8; 0];
}

// SAFETY: one privileged handoff. Before the startup copy and clear loops,
// dirty only our two aligned words, preserve r2 and touch no stack or IRQ.
global_asm!(
    mh1902t_rt::startup!(
        r"
    ldr r0, =LAYOUT_DATA
    str r2, [r0]
    ldr r0, =LAYOUT_BSS
    movs r1, #1
    str r1, [r0]
",
        exti2
    ),
    entry = sym checked_boot,
    timer0 = const 0,
    uart1 = const 1,
    uart2 = const 1,
);

extern "C" fn checked_boot() -> ! {
    let msp: u32;
    // SAFETY: privileged Reset installed the MSP and VTOR. The payload
    // remains mapped for the whole run and the last byte lies inside it.
    let (vtor, tail) = unsafe {
        asm!("mrs {}, msp", out(reg) msp, options(nostack));
        (
            (0xe000_ed08 as *const u32).read_volatile(),
            LAYOUT_PAYLOAD.as_ptr().add(32 * 1024).read_volatile(),
        )
    };
    assert!(vtor != 0 && vtor == addr_of!(ReferenceVectors) as u32);
    assert!(msp > addr_of!(__stack_bottom) as u32 && msp <= addr_of!(__stack_top) as u32);
    assert!(
        tail == 0xa5 && LAYOUT_DATA.load(SeqCst) == 0x1902_0001 && LAYOUT_BSS.load(SeqCst) == 0
    );
    super::boot()
}

// SAFETY: the sole IRQ15 entry uses no device peripherals or kernel API.
#[unsafe(no_mangle)]
extern "C" fn Exti2Irq() {
    let ipsr: u32;
    // SAFETY: read only the current exception number in handler mode.
    unsafe { asm!("mrs {}, ipsr", out(reg) ipsr, options(nostack)) };
    assert!(ipsr == 16 + 15);
    LAYOUT_BSS.fetch_add(1, SeqCst);
}

pub(super) fn pend() {
    const LINE: u32 = 1 << 15;
    peripherals::exercise();
    let before = enabled();
    assert!(before == (1 << 6) | (1 << 29));
    // SAFETY: the privileged model owns IRQ15. NVIC set and clear writes
    // each affect that bit alone. Barriers order delivery and teardown.
    unsafe {
        (0xe000_e40f as *mut u8).write_volatile(0xc0);
        (0xe000_e100 as *mut u32).write_volatile(LINE);
        (0xe000_e200 as *mut u32).write_volatile(LINE);
        asm!("dsb", "isb", options(nostack));
        (0xe000_e180 as *mut u32).write_volatile(LINE);
        asm!("dsb", "isb", options(nostack));
    }
    masks(0, 0);
    assert!(enabled() == before && LAYOUT_BSS.load(SeqCst) == 1);
}

pub(super) fn finish() -> ! {
    assert!(LAYOUT_BSS.load(SeqCst) == 1);
    exit(c"PASS layout vtor irq15 uart1 uart2 adc i2c\n", true)
}
