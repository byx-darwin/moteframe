// FR802x single owner. r0 opcode, r1 address, r2 two output words in SRAM,
// r3 board's SRAM fault exit. No XIP fetch while a STIG command is active.
.syntax unified
.thumb
.section .ramfunc.fr26_stig,"ax",%progbits
.p2align 2
.global fr26_stig_read
.type fr26_stig_read,%function
.thumb_func
fr26_stig_read:
    push {r4-r8, lr}
    mrs r4, primask
    cpsid i
    ldr r5, =0xe00a4000
    movw r8, #0xffff
    movs r6, #0
.Lfr26_stig_idle:
    subs.w r8, r8, #1
    beq .Lfr26_stig_timeout
    ldr r7, [r5, #0x90]
    tst r7, #3
    bne .Lfr26_stig_idle
    ldr r7, [r5]
    cmp r7, #0
    bpl .Lfr26_stig_idle
    cbnz r6, .Lfr26_stig_read
    str r1, [r5, #0x94]
    str r0, [r5, #0x90]
    orr r0, r0, #1
    str r0, [r5, #0x90]
    dsb sy
    movs r6, #1
    b .Lfr26_stig_idle
.Lfr26_stig_read:
    ldr r6, [r5, #0xa0]
    ldr r7, [r5, #0xa4]
    strd r6, r7, [r2]
    dsb sy
    isb sy
    msr primask, r4
    pop {r4-r8, pc}
.Lfr26_stig_timeout:
    bx r3
    .ltorg
.size fr26_stig_read, .-fr26_stig_read
.global fr26_stig_end
fr26_stig_end:
