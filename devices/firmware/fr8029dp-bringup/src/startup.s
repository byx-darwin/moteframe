.syntax unified
.cpu cortex-m33
.thumb
.section .vectors, "a", %progbits
.balign 512
.global __vectors
__vectors:
    .word __stack_top, Reset_Handler
    .rept 6
    .word Default_Handler
    .endr
    .word 0, 0, 0, SVC_Handler, Default_Handler, 0, PendSV_Handler, SysTick_Handler
    .rept 51
    .word Default_Handler
    .endr

.section .text.Reset_Handler, "ax", %progbits
.global Reset_Handler
.type Reset_Handler, %function
.thumb_func
Reset_Handler:
    cpsid i
.if EXTRA_SRAM_BANKS
    // The loader also enables these banks before writing their image segments.
    // FR802x SOCCLKEN bits 3 and 4 enable SRAM1 and SRAM2 respectively.
    ldr r1, =0xe005300c
    ldr r2, [r1]
    orr r2, r2, #EXTRA_SRAM_BANKS
    str r2, [r1]
    dsb
    ldr r2, [r1]
    and r2, r2, #EXTRA_SRAM_BANKS
    cmp r2, #EXTRA_SRAM_BANKS
    bne .Lsram_unavailable
.endif
    movs r0, #0
    msr control, r0
    isb
    ldr r1, =__stack_top
    msr msp, r1
    ldr r2, =__stack_bottom
    msr msplim, r2
    msr basepri, r0
    msr faultmask, r0

    ldr r3, =STACK_PATTERN
.Lfill_stack:
    str r3, [r2], #4
    cmp r2, r1
    blo .Lfill_stack

    ldr r1, =0xe000e010        // Inherited SysTick.
    str r0, [r1]
    ldr r1, =0xe000e180        // Disable both banks of external IRQs.
    mvns r2, r0
    str r2, [r1]
    str r2, [r1, #4]
    ldr r1, =0xe000e280        // Clear both banks of pending IRQs.
    str r2, [r1]
    str r2, [r1, #4]
    ldr r1, =0xe000ed04
    ldr r2, =0x0a000000       // Clear PendSV and SysTick pending.
    str r2, [r1]
    ldr r1, =0xe000ed08
    ldr r2, =__vectors
    str r2, [r1]
    ldr r2, [r1, #8]           // Clear inherited SLEEPONEXIT for Thread mode.
    bic r2, r2, #2
    str r2, [r1, #8]
    dsb
    isb

    ldr r0, =__sidata
    ldr r1, =__sdata
    ldr r2, =__edata
.Lcopy_data:
    cmp r1, r2
    bhs .Lstart_bss
    ldr r3, [r0], #4
    str r3, [r1], #4
    b .Lcopy_data
.Lstart_bss:
    ldr r1, =__sbss
    ldr r2, =__ebss
    movs r3, #0
.Lclear_bss:
    cmp r1, r2
    bhs .Lrun
    str r3, [r1], #4
    b .Lclear_bss
.Lrun:
    b fr29dp_main
.if EXTRA_SRAM_BANKS
.Lsram_unavailable:
    b .Lsram_unavailable
.endif
.size Reset_Handler, .-Reset_Handler

.global Default_Handler
.type Default_Handler, %function
.thumb_func
Default_Handler:
    mrs r0, ipsr
    orr r0, r0, #0xe0000000
    b fr29dp_fail
.size Default_Handler, .-Default_Handler
