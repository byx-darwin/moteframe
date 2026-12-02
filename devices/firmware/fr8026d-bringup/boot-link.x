/* Product supervisor loaded by a qualified board loader into upper SRAM0. */
ENTRY(Reset_Handler)
MEMORY {
    IMAGE (rx) : ORIGIN = 0x20002000, LENGTH = 20K
    DATA  (rw) : ORIGIN = 0x20007000, LENGTH = 512
    MSP   (rw) : ORIGIN = 0x20007200, LENGTH = 3584
}
PHDRS {
    code PT_LOAD FLAGS(5);
    init PT_LOAD FLAGS(6);
    zero PT_LOAD FLAGS(6);
}
__stack_bottom = ORIGIN(MSP);
__stack_top = ORIGIN(MSP) + LENGTH(MSP);
SECTIONS {
    .vectors ORIGIN(IMAGE) : { KEEP(*(.vectors)) } > IMAGE :code
    .text : ALIGN(4) { *(.text .text.*) *(.ramfunc .ramfunc.*) *(.rodata .rodata.*) } > IMAGE :code
    .ARM.exidx : ALIGN(4) { *(.ARM.exidx .ARM.exidx.*) } > IMAGE :code
    .data : ALIGN(4) {
        __sdata = .;
        *(.data .data.*)
        . = ALIGN(4);
        __edata = .;
    } > DATA AT> IMAGE :init
    __sidata = LOADADDR(.data);
    .bss (NOLOAD) : ALIGN(8) {
        __sbss = .;
        *(.bss .bss.* COMMON)
        . = ALIGN(4);
        __ebss = .;
    } > DATA AT> DATA :zero
}
PROVIDE(SVC_Handler = Default_Handler);
PROVIDE(PendSV_Handler = Default_Handler);
PROVIDE(SysTick_Handler = Default_Handler);
ASSERT(ADDR(.vectors) % 512 == 0 && SIZEOF(.vectors) == (16 + 51) * 4,
       "incorrect FR802x vector table")
ASSERT(__ebss <= __stack_bottom && __stack_top % 8 == 0, "invalid exception stack")
