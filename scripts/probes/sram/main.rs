//! SRAM-only simulation. No serial, debugger, MMIO, ROM or Flash entry.
#![no_std]
#![no_main]

mod diagnostic;

use core::{
    arch::global_asm,
    sync::atomic::{AtomicU32, Ordering},
};

// SAFETY: the offline loader provides this image's vector PC and MSP and
// initializes .data in place. The linker bounds and aligns the owned .bss.
// Interrupts are masked. Every implemented exception parks without touching
// memory. This template never initializes VTOR, clocks, caches or QSPI.
global_asm!(r#"
.syntax unified
.thumb
.section .vectors,"a",%progbits
.word __stack_top, Reset, Trap, Trap, Trap, Trap, Trap, 0, 0, 0, 0, Trap, Trap, 0, Trap, Trap
.rept 33
.word Trap
.endr
.section .text.Reset,"ax",%progbits
.global Reset
.type Reset,%function
.thumb_func
Reset:
    cpsid i
    ldr r0, =__bss_start
    ldr r1, =__bss_end
    movs r2, #0
1:
    cmp r0,r1
    bhs 2f
    str r2,[r0],#4
    b 1b
2:
    bl {entry}
.global Parked
.type Parked,%function
.thumb_func
Parked:
    b .
.global Trap
.type Trap,%function
.thumb_func
Trap:
    b .
.ltorg
"#,entry=sym exercise);

// SAFETY: private to this final binary. The simulator writes only the
// initialized input before Reset and reads the receipt after Parked.
#[unsafe(no_mangle)]
static OBSERVATIONS: [AtomicU32; diagnostic::INPUT] =
    [const { AtomicU32::new(0xa5a5_a5a5) }; diagnostic::INPUT];

// SAFETY: unique zero-initialized output in the same SRAM window.
#[unsafe(no_mangle)]
static RECEIPT: [AtomicU32; diagnostic::OUTPUT] = [const { AtomicU32::new(0) }; diagnostic::OUTPUT];

extern "C" fn exercise() {
    let input = core::array::from_fn(|n| OBSERVATIONS[n].load(Ordering::Relaxed));
    let report = diagnostic::run(&input);
    for (word, value) in RECEIPT.iter().zip(report) {
        word.store(value, Ordering::Relaxed);
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
