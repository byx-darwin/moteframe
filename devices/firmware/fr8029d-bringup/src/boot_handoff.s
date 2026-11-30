.syntax unified
.cpu cortex-m33
.thumb

.section .text.fr29_chainload, "ax", %progbits
.global fr29_chainload
.type fr29_chainload, %function
.thumb_func
fr29_chainload:
    cpsid i
    movs r1, #0
    msr BASEPRI, r1
    msr MSPLIM, r1
    msr CONTROL, r1
    isb sy
    ldr r2, =0xe000e010      // SysTick CTRL
    str r1, [r2]
    ldr r2, =0xe000ed04      // Clear pending SysTick and PendSV.
    ldr r3, =0x0a000000
    str r3, [r2]
    ldr r2, =0xe000e180      // Disable FR8029D external IRQs.
    mvns r1, r1
    str r1, [r2]
    str r1, [r2, #4]
    ldr r2, =0xe000e280      // Clear the corresponding pending bits.
    str r1, [r2]
    str r1, [r2, #4]
    ldr r2, =0xe000ed08
    str r0, [r2]
    ldr r1, [r0]
    ldr r2, [r0, #4]
    dsb sy
    isb sy
    msr MSP, r1
    bx r2
.size fr29_chainload, . - fr29_chainload
.ltorg
