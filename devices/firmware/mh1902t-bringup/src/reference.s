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
