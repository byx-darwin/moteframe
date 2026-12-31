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
