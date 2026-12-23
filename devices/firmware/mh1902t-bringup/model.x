/* Synthetic MPS2-AN385 only. Deliberately unrelated to MH1902T boot ROM. */
ENTRY(Reset)
MEMORY {
    IMAGE (rx) : ORIGIN = 0x00000000, LENGTH = 64K
    RAM (rw) : ORIGIN = 0x20000000, LENGTH = 64K
}
__stack_top = ORIGIN(RAM) + LENGTH(RAM);
__stack_bottom = __stack_top - 2048;
SECTIONS {
    .vectors : { KEEP(*(.vectors)) } > IMAGE
    .text : { *(.text .text.*) *(.rodata .rodata.*) . = ALIGN(4); } > IMAGE
    .data : {
        __data_start = .;
        *(.data .data.*)
        . = ALIGN(4);
        __data_end = .;
    } > RAM AT> IMAGE
    __data_load = LOADADDR(.data);
    .bss (NOLOAD) : {
        __bss_start = .;
        *(.bss .bss.*) *(COMMON)
        . = ALIGN(8);
        __bss_end = .;
    } > RAM
    /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) }
}
ASSERT(SIZEOF(.vectors) == 64, "only core exceptions are modeled")
ASSERT(__bss_end <= __stack_bottom, "model RAM overlaps MSP")
ASSERT(SIZEOF(.data) > 0 && SIZEOF(.bss) > 0, "missing startup probes")
