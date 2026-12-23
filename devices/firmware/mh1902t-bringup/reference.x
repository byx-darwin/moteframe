/* Reference budget from the SDK Flash example. Keep the ROM's first 4 KiB free. */
ENTRY(Reset)
MEMORY {
    IMAGE (rx) : ORIGIN = 0x01001000, LENGTH = 32K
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
ASSERT(ADDR(.vectors) == 0x01001000 && SIZEOF(.vectors) == 196, "invalid reference vectors")
ASSERT(__bss_end <= __stack_bottom, "reference RAM overlaps MSP")
ASSERT(SIZEOF(.data) > 0 && SIZEOF(.bss) > 0, "missing startup probes")
