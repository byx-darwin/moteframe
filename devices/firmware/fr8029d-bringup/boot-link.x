ENTRY(Reset_Handler)

MEMORY {
    IMAGE (rx) : ORIGIN = 0x10002000, LENGTH = 16K
    RAM (rw)   : ORIGIN = 0x20003000, LENGTH = 2K
    STACK (rw) : ORIGIN = 0x20003800, LENGTH = 4K
}

PHDRS {
    image PT_LOAD FLAGS(5);
    ram PT_LOAD FLAGS(6);
}

__stack_top = ORIGIN(STACK) + LENGTH(STACK);
__stack_bottom = ORIGIN(STACK);

SECTIONS {
    .vectors ORIGIN(IMAGE) : { KEEP(*(.vectors)) } > IMAGE :image
    .text : ALIGN(4) { *(.text .text.* .rodata .rodata.*) } > IMAGE :image
    .ARM.exidx : ALIGN(4) { *(.ARM.exidx .ARM.exidx.*) } > IMAGE :image
    .data : ALIGN(4) {
        __sdata = .;
        *(.ramfunc .ramfunc.* .data .data.*)
        . = ALIGN(4);
        __edata = .;
    } > RAM AT> IMAGE :ram
    __sidata = LOADADDR(.data);
    .bss (NOLOAD) : ALIGN(4) {
        __sbss = .;
        *(.bss .bss.* COMMON)
        . = ALIGN(4);
        __ebss = .;
    } > RAM :ram
}

ASSERT(SIZEOF(.vectors) == 320, "unexpected supervisor vector table size")
ASSERT(LOADADDR(.data) % 4 == 0, "data source must be word-aligned")
ASSERT(__stack_top % 8 == 0, "stack must be 8-byte aligned")
