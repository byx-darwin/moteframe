.syntax unified
.thumb
.section .vectors,"a",%progbits
.word __stack_top, Reset
.word ModelFault, HardFault
.rept 3
.word ModelFault
.endr
.word 0, 0, 0, 0
.word Svc, ModelFault, 0, PendSv, SysTick

.section .text.Reset,"ax",%progbits
.global Reset
.thumb_func
Reset:
    cpsid i
    ldr r0, =0xe000ed08
    movs r1, #0
    str r1, [r0]
    dsb
    isb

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
    /* QEMU starts with zero-filled RAM. Detect skipped BSS initialization. */
    ldr r0, =BEATS
    movs r1, #1
    str r1, [r0]
    ldr r0, =__bss_start
    ldr r1, =__bss_end
    movs r2, #0
3:
    cmp r0, r1
    bhs 4f
    str r2, [r0], #4
    b 3b
4:
    bl model_main
    b ModelFault
