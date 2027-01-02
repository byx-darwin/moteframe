/* Fits inside a synthetic 64 KiB RAM. Neither edge belongs to the probe. */
ENTRY(Reset)
MEMORY { RAM (rwx) : ORIGIN = 0x20002000, LENGTH = 48K }
PHDRS {
    vector PT_LOAD FLAGS(4);
    code PT_LOAD FLAGS(5);
    constants PT_LOAD FLAGS(4);
    state PT_LOAD FLAGS(6);
}
__stack_top = ORIGIN(RAM) + LENGTH(RAM);
__stack_bottom = __stack_top - 4096;
SECTIONS {
    .vectors : { KEEP(*(.vectors)) } > RAM :vector
    .text : {
        KEEP(*(.text.Reset))
        *(.text .text.*)
        . = ALIGN(4);
    } > RAM :code
    .rodata : {
        *(.rodata .rodata.*)
        . = ALIGN(4);
    } > RAM :constants
    .data : {
        *(.data .data.*)
        . = ALIGN(4);
    } > RAM :state
    .bss (NOLOAD) : {
        __bss_start = .;
        *(.bss .bss.*)
        . = ALIGN(4);
        __bss_end = .;
    } > RAM :state
    /DISCARD/ : { *(.ARM.exidx* .ARM.extab*) }
}
ASSERT(SIZEOF(.vectors) == 196, "unexpected vector table")
ASSERT(__bss_end <= __stack_bottom, "SRAM diagnostic exceeds stack boundary")
ASSERT(LOADADDR(.data) == ADDR(.data), "data must load in place")
