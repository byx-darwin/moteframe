/* The boot stage uses SRAM0 only. The Rust build passes the candidate region. */
ENTRY(Reset_Handler)

MEMORY {
    IMAGE (rx) : ORIGIN = __dp_boot_start, LENGTH = __dp_boot_capacity
    RAM (rw) : ORIGIN = 0x20002000, LENGTH = 8K
    STACK (rw) : ORIGIN = 0x20004000, LENGTH = 16K
}

PHDRS {
    image PT_LOAD FLAGS(5);
    ram PT_LOAD FLAGS(6);
}

__stack_top = ORIGIN(STACK) + LENGTH(STACK);
__stack_bottom = ORIGIN(STACK);

SECTIONS {
    .vectors ORIGIN(IMAGE) : { KEEP(*(.vectors)) } > IMAGE :image
    .dp_boot_identity : { KEEP(*(.dp_boot_identity)) } > IMAGE :image
    .dp_release_key : { KEEP(*(.dp_release_key)) } > IMAGE :image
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

PROVIDE(SVC_Handler = Default_Handler);
PROVIDE(PendSV_Handler = Default_Handler);
PROVIDE(SysTick_Handler = Default_Handler);
ASSERT(ADDR(.vectors) % 512 == 0 && SIZEOF(.vectors) == (16 + 51) * 4,
       "invalid FR8029DP boot vectors")
ASSERT(ADDR(.dp_boot_identity) == ORIGIN(IMAGE) + SIZEOF(.vectors) &&
       SIZEOF(.dp_boot_identity) == 24,
       "invalid FR8029DP supervisor identity")
ASSERT(ADDR(.dp_release_key) == ADDR(.dp_boot_identity) + SIZEOF(.dp_boot_identity) &&
       SIZEOF(.dp_release_key) == 65,
       "invalid FR8029DP supervisor release key")
ASSERT(LOADADDR(.data) % 4 == 0, "boot data source must be word-aligned")
ASSERT(__ebss <= __stack_bottom && __stack_top % 8 == 0 && __stack_top <= 0x20008000,
       "boot stack exceeds SRAM0")
