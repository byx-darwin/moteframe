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
    movs r0, #0
    msr control, r0
    isb
    ldr r1, =__stack_top
    msr msp, r1
    ldr r1, =__stack_bottom
    msr msplim, r1
    msr basepri, r0
    msr faultmask, r0
    ldr r1, =0xe000e010        // Stop inherited SysTick.
    str r0, [r1]
    ldr r1, =0xe000e180        // Disable both banks of external IRQs.
    mvns r2, r0
    str r2, [r1]
    str r2, [r1, #4]
    ldr r1, =0xe000e280        // Clear inherited external pending state.
    str r2, [r1]
    str r2, [r1, #4]
    ldr r1, =0xe000ed04
    ldr r2, =0x0a000000       // SCB.ICSR PENDSVCLR | PENDSTCLR.
    str r2, [r1]
    ldr r1, =0xe000ed08
    ldr r2, =__vectors
    str r2, [r1]
    ldr r2, [r1, #8]           // SCB.SCR: return to Thread mode after SVC.
    bic r2, r2, #2             // Clear SLEEPONEXIT, preserve other sleep policy.
    str r2, [r1, #8]
    dsb
    isb

    ldr r0, =__sidata
    ldr r1, =__sdata
    ldr r2, =__edata
1:  cmp r1, r2
    bhs 2f
    ldr r3, [r0], #4
    str r3, [r1], #4
    b 1b
2:  ldr r1, =__sbss
    ldr r2, =__ebss
    movs r3, #0
3:  cmp r1, r2
    bhs 4f
    str r3, [r1], #4
    b 3b
4:  b fr26_main
.size Reset_Handler, .-Reset_Handler

.global Default_Handler
.type Default_Handler, %function
.thumb_func
Default_Handler:
    mrs r0, ipsr
    orr r0, r0, #0xe0000000
    b fr26_fail
.size Default_Handler, .-Default_Handler
