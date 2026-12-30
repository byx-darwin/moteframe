.syntax unified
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
.word Timer0
.rept 19
.word Unexpected
.endr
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
    /* Never let a pre-BSS exception interpret a stale owner from last boot. */
    .if {optional}
    ldr r0, =OPTIONAL_STAGE
    str r2, [r0]
    ldr r0, =DIAGNOSTIC
    str r2, [r0]
    ldr r0, =CLEANUP
    str r2, [r0]
    .endif
    .if {uart1}
    ldr r0, =UART1_OWNED
    str r2, [r0]
    .endif
    .if {uart2}
    ldr r0, =UART2_OWNED
    str r2, [r0]
    .endif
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
    ldr r0, =__data_load
    ldr r1, =__data_start
    ldr r2, =__data_end
1:
    cmp r1, r2
    bhs 2f
    ldr r3, [r0], #4
    str r3, [r1], #4
    b 1b
2:
    ldr r0, =__bss_start
    ldr r1, =__bss_end
    movs r2, #0
3:
    cmp r0, r1
    bhs 4f
    str r2, [r0], #4
    b 3b
4:
    bl reference_main
    b Unexpected
