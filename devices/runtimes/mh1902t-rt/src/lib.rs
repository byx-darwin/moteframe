//! Compile-time Cortex-M3 startup and linker templates for MH1902T.
//!
//! The final binary owns the assembly invocation, handlers and memory policy.
//! No reset handler is installed merely by linking this crate.
#![no_std]
#![forbid(unsafe_code)]

/// Section placement shared with core-only simulators. The caller supplies
/// IMAGE and RAM regions, the MSP lower bound and its own vector count check.
pub const SECTIONS: &str = include_str!("../sections.x");

/// Append to the final binary's MH1902T memory policy and pass `--nmagic` to rust-lld.
/// The vector table contains the 16 core slots and all 33 external IRQs.
pub const LINKER_SCRIPT: &str = concat!(
    include_str!("../sections.x"),
    r#"ASSERT(SIZEOF(.vectors) == 196, "invalid MH1902T vector count")
"#
);

/// Assembly template for word-aligned data copy and BSS clearing.
/// Only simulator instrumentation should need the between-loops probe.
/// Expands to text for a caller-owned [`core::arch::global_asm!`].
#[macro_export]
macro_rules! init_ram {
    ($probe:expr) => {
        concat!(
            r"    ldr r0, =__data_load
    ldr r1, =__data_start
    ldr r2, =__data_end
1:
    cmp r1, r2
    bhs 2f
    ldr r3, [r0], #4
    str r3, [r1], #4
    b 1b
2:
",
            $probe,
            r"
    ldr r0, =__bss_start
    ldr r1, =__bss_end
    movs r2, #0
3:
    cmp r0, r1
    bhs 4f
    str r2, [r0], #4
    b 3b
4:
"
        )
    };
}

/// Emit the MH1902T vector and reset template as text for `global_asm!`.
///
/// Pass the application's pre-VTOR assembly (or `""`) and bind the `entry`
/// symbol and `timer0`, `uart1`, `uart2` integer flags in the invocation.
/// Disabled IRQs go to `Unexpected`. The final binary provides all handlers.
/// Pass a second argument `exti2` to bind GPIOC IRQ15 to `Exti2Irq`. This
/// selects the vector only. Firmware still owns the shared NVIC line.
///
/// # Safety
/// Invoke once in a privileged Thumb-2 image using [`LINKER_SCRIPT`].
/// The early hook must preserve r2 (zero), avoid stack and uninitialized
/// reads, and only write owned aligned words. PRIMASK blocks configurable
/// exceptions until re-enabled. NMI and `HardFault` must tolerate uninitialized
/// RAM. The C ABI entry must take no arguments and never return.
#[macro_export]
macro_rules! startup {
    ($before_vtor:expr) => {
        $crate::startup!(@emit $before_vtor, ".rept 19\n.word Unexpected\n.endr")
    };
    ($before_vtor:expr, exti2) => {
        $crate::startup!(@emit $before_vtor, r".rept 5
.word Unexpected
.endr
.word Exti2Irq
.rept 13
.word Unexpected
.endr")
    };
    (@emit $before_vtor:expr, $irq10_to_28:literal) => {
        concat!(
            r#".syntax unified
.thumb
.section .vectors,"a",%progbits
.global ReferenceVectors
ReferenceVectors:
.word __stack_top, Reset, Unexpected, HardFault
.word Unexpected, Unexpected, Unexpected, 0, 0, 0, 0
.word Svc, Unexpected, 0, PendSv, SysTick
/* External slots 0..32. USB DMA (2) is reserved in the SDK assembly but
   named in the header. Keep a fault handler even for unused IRQ slots. */
.rept 6
.word Unexpected
.endr
.if {uart1}
.word Uart1Irq
.else
.word Unexpected
.endif
.rept 2
.word Unexpected
.endr
.if {timer0}
.word Timer0
.else
.word Unexpected
.endif
"#,
            $irq10_to_28,
            r#"
.if {uart2}
.word Uart2Irq
.else
.word Unexpected
.endif
.rept 3
.word Unexpected
.endr

.section .text.Reset,"ax",%progbits
.global Reset
.thumb_func
Reset:
    cpsid i
    ldr r0, =__stack_top
    msr msp, r0
    movs r2, #0
"#,
            $before_vtor,
            r"
    msr control, r2
    isb
    msr basepri, r2
    ldr r0, =0xe000e010
    str r2, [r0]
    ldr r0, =0xe000e180
    mvns r1, r2
    str r1, [r0]
    str r1, [r0, #4]
    ldr r0, =0xe000e280
    str r1, [r0]
    str r1, [r0, #4]
    ldr r0, =0xe000ed04
    ldr r1, =0x0a000000
    str r1, [r0]
    ldr r0, =0xe000ed10
    str r2, [r0]
    ldr r0, =0xe000ed08
    ldr r1, =ReferenceVectors
    str r1, [r0]
    dsb
    isb
    cpsie f
",
            $crate::init_ram!(""),
            r"    bl {entry}
    b Unexpected
"
        )
    };
}
