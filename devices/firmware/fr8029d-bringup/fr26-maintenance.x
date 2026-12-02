/* Board-granted XIP maintenance partition and powered CPU SRAM. */
ENTRY(Reset_Handler)
MEMORY {
    IMAGE (rx) : ORIGIN = __maintenance_start, LENGTH = __maintenance_end - __maintenance_start
    RAM (rwx) : ORIGIN = __fr26_data_start, LENGTH = __fr26_stack_start - __fr26_data_start
    TASK_STACKS (rw) : ORIGIN = __fr26_stack_start, LENGTH = DEFINED(__gatt_freertos) ? 46K : 0
    STACK (rw) : ORIGIN = __fr26_stack_start + LENGTH(TASK_STACKS), LENGTH = __fr26_stack_end - __fr26_stack_start - LENGTH(TASK_STACKS)
}
PHDRS { image PT_LOAD FLAGS(5); ram PT_LOAD FLAGS(7); }
__fr26_boot_stack_bottom = ORIGIN(TASK_STACKS);
__stack_bottom = ORIGIN(STACK);
__stack_top = ORIGIN(STACK) + LENGTH(STACK);
SECTIONS {
    .vectors ORIGIN(IMAGE) : { KEEP(*(.vectors)) } > IMAGE :image
    .text : ALIGN(4) { *(.text .text.*) *(.rodata .rodata.*) } > IMAGE :image
    .ARM.exidx : ALIGN(4) { *(.ARM.exidx .ARM.exidx.*) } > IMAGE :image
    .data : ALIGN(4) {
        __sdata = .;
        *(.ramfunc .ramfunc.*)
        *(.data .data.*)
        . = ALIGN(4); __edata = .;
    } > RAM AT> IMAGE :ram
    __sidata = LOADADDR(.data);
    .bss (NOLOAD) : ALIGN(512) {
        __sbss = .;
        __fr26_radio_vectors = .; . += 320;
        *(.bss .bss.* COMMON)
        . = ALIGN(4); __ebss = .;
    } > RAM :ram
    .freertos_stacks ORIGIN(TASK_STACKS) (NOLOAD) : { KEEP(*(.freertos_stacks .freertos_stacks.*)) } > TASK_STACKS :NONE
    .diagnostics (NOLOAD) : ALIGN(4) { __diagnostics_start = .; . += 256; } > RAM :ram
}
ASSERT(ADDR(.vectors) % 512 == 0 && SIZEOF(.vectors) == 320, "invalid maintenance vectors")
ASSERT(__fr26_radio_vectors + 320 <= 0x20008000, "radio vectors must fit SRAM0")
ASSERT(__edata <= 0x20008000, "board SRAM0 must contain the copied flash commands")
ASSERT(__fr26_radio_stall >= ORIGIN(RAM) && __fr26_radio_stall < __edata, "radio stall must reside in SRAM0")
ASSERT(LOADADDR(.data) + SIZEOF(.data) <= __maintenance_end, "maintenance image exceeds grant")
ASSERT(ADDR(.diagnostics) + SIZEOF(.diagnostics) <= __fr26_boot_stack_bottom, "statics overlap maintenance stack")

ASSERT((__fr26_stack_end - __fr26_stack_start) >= 48K, "maintenance SMP/OTA requires at least 48 KiB of stack")
ASSERT(!DEFINED(__gatt_freertos) || (SIZEOF(.freertos_stacks) == 46K && LENGTH(STACK) >= 2K), "maintenance FreeRTOS task and IRQ stacks do not fit")
ASSERT(__fr26_stack_start % 8 == 0 && __fr26_stack_end % 8 == 0, "maintenance stacks require 8-byte alignment")
