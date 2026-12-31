/* Append after the application's IMAGE, RAM and __stack_bottom policy. */
ENTRY(Reset)
__stack_top = ORIGIN(RAM) + LENGTH(RAM);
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
ASSERT(ADDR(.vectors) == ORIGIN(IMAGE) && (ADDR(.vectors) & 255) == 0, "invalid VTOR alignment")
ASSERT((__stack_top & 7) == 0 && (__stack_bottom & 7) == 0, "unaligned MSP")
ASSERT(__stack_bottom >= ORIGIN(RAM) && __stack_bottom < __stack_top, "invalid MSP reserve")
ASSERT(__bss_end <= __stack_bottom, "static RAM overlaps MSP")
ASSERT((__data_load & 3) == 0 && (__data_start & 3) == 0 && (__data_end & 3) == 0 &&
       (__bss_start & 3) == 0 && (__bss_end & 3) == 0, "unaligned startup words")
