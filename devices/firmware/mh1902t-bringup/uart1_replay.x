/* MPS2-AN385 only. Block RAM ends at 0x01004000 and its mirrors alias
   the vectors. Keep the same handoff, startup and data copy in block RAM,
   execute the larger instrumented program from a separate SSRAM1 window. */
MEMORY {
    SIM (rx) : ORIGIN = 0x00100000, LENGTH = 32K
}
SECTIONS {
    .entry : { KEEP(*(.text.Reset)) } > IMAGE
    .sim : {
        __sim_start = .;
        *(.text .text.*) *(.rodata .rodata.*)
        . = ALIGN(4);
        __sim_end = .;
    } > SIM
} INSERT BEFORE .text;
ASSERT(ADDR(.entry) == 0x010010c4 && SIZEOF(.entry) > 0, "moved reset handler")
ASSERT(LOADADDR(.data) + SIZEOF(.data) <= 0x01004000, "replay exceeds block RAM")
