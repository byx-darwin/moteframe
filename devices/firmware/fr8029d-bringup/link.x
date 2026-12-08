ENTRY(Reset_Handler)

__sram_image_size = DEFINED(__central_sram_probe) ? 10K : (DEFINED(__wide_sram_probe) ? 8K : 4K);
__wearable_vectors = DEFINED(__wearable_vectors_enabled);
__gatt_sram = DEFINED(__gatt_board_probe) && DEFINED(__probe_in_sram);
__secure_bench = DEFINED(__gatt_wearable_secure);
__gatt_event = DEFINED(__gatt_event_wake);
__rtos = DEFINED(__gatt_freertos);
__boot_slots = DEFINED(__boot_slot_start);
/* Shift stack and executable together, keeping MSP capacity and the tested SRAM ceiling. */
__bare_gatt_sram = !__rtos && __gatt_sram;
__event_rtos_sram = __gatt_sram && __gatt_event && __rtos;
/* SDK v0.3.6 starts application SRAM at 0x20001818. Keep the ROM area
   and move the optional M4 image by aligned blocks while preserving stack capacities. */
__wearable_rtos_sram = __event_rtos_sram && DEFINED(__gatt_wearable_guest) && !DEFINED(__gatt_dle);
__sram_shift = __gatt_sram && DEFINED(__gatt_dle) ? 0x1600 :
    (__bare_gatt_sram && DEFINED(__gatt_wearable_guest) ? 0xa00 : __wearable_rtos_sram ? 0xa00 :
    (__gatt_sram && DEFINED(__gatt_m4) ? (__rtos ? 0xc00 : 0xa00) :
    (__event_rtos_sram && DEFINED(__gatt_mic1) ? 0x400 : 0)));
/* The lab wearable service adds three handles and a session to the GATT future.
   Grow its MSP downward, retaining the radio image origin and ROM SRAM. */
__wearable_stack_extra = __bare_gatt_sram && DEFINED(__gatt_wearable_guest) && !DEFINED(__gatt_dle) ? 0xc00 : 0;
/* Place the guest BLE task below the MSP, leaving the IRQ stack intact. */
__wearable_task_extra = __wearable_rtos_sram ? 0xc00 : 0;
/* The FR26 long-packet RTOS SRAM build uses 0x700 bytes for static data
   (verified by the RAM region), leaving the runtime stack reservations intact. */
__fr26_dle_rtos_sram = DEFINED(__fr26_radio) && __event_rtos_sram && DEFINED(__gatt_dle);
__pool_space = __secure_bench ? 2K : __fr26_dle_rtos_sram ? 0x400 :
    DEFINED(__gatt_dle) && !__bare_gatt_sram ? 0x600 : 0;
/* Preserve the 512-byte MSP and diagnostics below the aligned event image. */
__rtos_event_image = DEFINED(__gatt_dle) ? 0x20006e00 : 0x20007000;
__image_origin = __gatt_sram ? (__rtos ? (__gatt_event ? __rtos_event_image : 0x20008000)
                                    : (__gatt_event ? 0x20007a00 : 0x20008e00)) - __sram_shift + __pool_space :
    (__wearable_vectors ? 0x20008000 : (DEFINED(__probe_in_sram) ? 0x20003000 :
        (DEFINED(__boot_slot_start) ? __boot_slot_start : 0x10002000)));
/* Secure Connections P-256, SMP, App CMAC and the approved OTA receiver share
   the layout-v1 XIP partition. Both variants reserve 24 KiB more task stack. */
__secure_stack = __secure_bench ? 24K : 0;
__dual_role = DEFINED(__gatt_dual_role);
__signed_release = DEFINED(__gatt_signed_release);
__dual_stack = (__dual_role ? 8K : 0) + (__signed_release ? 16K : 0);
__gatt_flash_budget = (__signed_release ? 48K : 0) + (__dual_role ? 36K : 0) + (__secure_bench ? 84K : 0) + (__boot_slots ? 4K : 0) +
    (DEFINED(__gatt_ota) ? 2K + (__rtos ? 0 : (DEFINED(__gatt_ota_ab) ? 256 : 320)) : 0) +
    /* v2 includes interval negotiation and separately budgeted Flash steps. */
    (DEFINED(__gatt_ota_ab) ? 6K + (__rtos ? 0 : 768) : 0) +
    (DEFINED(__gatt_mic1) ? 2K : 0) +
    (__rtos ? 72K : (__gatt_event ? 68K : 64K)) + (DEFINED(__gatt_dle) ? 8K : 0);
__image_length = __gatt_sram ? 0x20018000 - __image_origin :
    (DEFINED(__gatt_board_probe) ? __gatt_flash_budget :
    (__wearable_vectors ? 64K : (DEFINED(__probe_in_sram) ? __sram_image_size : 232K)));
__ram_origin = __wearable_vectors ? 0x20003000 : DEFINED(__probe_in_sram) && !DEFINED(__gatt_board_probe)
    ? 0x20003000 + __sram_image_size : 0x20003000 - __sram_shift - __wearable_stack_extra - __wearable_task_extra -
    (!__gatt_sram && __rtos && DEFINED(__gatt_mic1) ? 0x100 : 0);
/* The event-driven SRAM trial uses 768 bytes for static RAM before the variant-specific pool and task stacks. */
/* Slot images use SRAM fault vectors and journal state during startup. Shift
   the FreeRTOS task and MSP windows together to preserve their capacity. */
__boot_runtime_space = __rtos && __boot_slots ? 0x600 : 0;
__ram_limit = (__rtos ? (__event_rtos_sram ? 0x20003300 : 0x20003400) :
    (__bare_gatt_sram ? 0x20003a00 : (DEFINED(__gatt_board_probe) ? 0x20004000 : 0x20006f00))) - __sram_shift + __pool_space - __wearable_stack_extra - __wearable_task_extra;
/* The XIP OTA receiver needs additional BLE task stack for image verification. */
__ota_task_space = __rtos && DEFINED(__gatt_ota) ? (DEFINED(__gatt_ota_ab) ? 5K : 3K) : 0;
__diag_origin = __gatt_sram ? __image_origin - 0x100 : (__rtos ? 0x20007f00 + __ota_task_space + __boot_runtime_space + __secure_stack + __dual_stack :
    (DEFINED(__gatt_board_probe) ? 0x20009700 + __secure_stack + __dual_stack : 0x20006f00)) + __pool_space;
__stack_bottom = (__rtos ? (__event_rtos_sram ? __rtos_event_image - 0x300 : 0x20007800 + __ota_task_space + __boot_runtime_space + __secure_stack + __dual_stack) :
    (__bare_gatt_sram ? 0x20003a00 : (DEFINED(__gatt_board_probe) ? 0x20004000 : 0x20007000))) - __sram_shift + __pool_space - __wearable_stack_extra;
__stack_limit = DEFINED(__gatt_board_probe) ? __diag_origin : 0x20008000;

MEMORY {
    IMAGE (rx) : ORIGIN = __image_origin, LENGTH = __image_length
    RAM   (rw) : ORIGIN = __ram_origin, LENGTH = __ram_limit + __boot_runtime_space - __ram_origin
    TASK_STACKS (rw) : ORIGIN = __ram_limit + __boot_runtime_space, LENGTH = __rtos ? __stack_bottom - __ram_limit - __boot_runtime_space : 0
    DIAG  (rw) : ORIGIN = __diag_origin, LENGTH = 0x100
    STACK (rw) : ORIGIN = __stack_bottom, LENGTH = __stack_limit - __stack_bottom
}

PHDRS {
    image PT_LOAD FLAGS(5);
    ram PT_LOAD FLAGS(6);
}

__fr26_boot_stack_bottom = ORIGIN(TASK_STACKS);
__stack_top = ORIGIN(STACK) + LENGTH(STACK);

SECTIONS {
    .vectors ORIGIN(IMAGE) : {
        KEEP(*(.vectors))
    } > IMAGE :image

    .text : ALIGN(4) {
        *(.text .text.*)
        *(.rodata .rodata.*)
    } > IMAGE :image

    .ARM.exidx : ALIGN(4) {
        *(.ARM.exidx .ARM.exidx.*)
    } > IMAGE :image

    .data : ALIGN(4) {
        __sdata = .;
        *(.ramfunc .ramfunc.*)
        *(.data .data.*)
        . = ALIGN(4);
        __edata = .;
    } > RAM AT> IMAGE :ram
    __sidata = LOADADDR(.data);
    __fr29_image_end = LOADADDR(.data) + SIZEOF(.data);

    .bss (NOLOAD) : ALIGN(4) {
        __sbss = .;
        *(.bss .bss.* COMMON)
        . = ALIGN(4);
        __ebss = .;
    } > RAM :ram

    .freertos_stacks ORIGIN(TASK_STACKS) (NOLOAD) : {
        KEEP(*(.freertos_stacks .freertos_stacks.*))
    } > TASK_STACKS :NONE

    .diagnostics ORIGIN(DIAG) (NOLOAD) : {
        __diagnostics_start = .;
        . += LENGTH(DIAG);
    } > DIAG :NONE
}

ASSERT(!DEFINED(__fr26_radio) || !__gatt_sram || (__ram_origin >= 0x20001a00 && __fr29_image_end <= 0x20018000),
       "FR26 radio image exceeds application SRAM")
ASSERT(!DEFINED(__fr26_radio) || !__rtos || __fr26_boot_stack_bottom + SIZEOF(.freertos_stacks) == __stack_bottom,
       "FR26 pre-kernel stack must be contiguous with the IRQ stack")
ASSERT(!DEFINED(__gatt_wearable_guest) || __ram_origin >= 0x20001a00, "wearable profile overlaps reserved SRAM")
ASSERT(ADDR(.vectors) % 512 == 0, "vector table must be 512-byte aligned")
ASSERT(SIZEOF(.vectors) == 320, "unexpected vector table size")
ASSERT(LOADADDR(.data) % 4 == 0, "data source must be word-aligned")
ASSERT(__stack_top % 8 == 0, "stack must be 8-byte aligned")
ASSERT(!__gatt_sram || ORIGIN(DIAG) + LENGTH(DIAG) == ORIGIN(IMAGE),
       "unexpected GATT diagnostic boundary")
ASSERT(__ebss <= ORIGIN(DIAG), "application data overlaps diagnostics")
ASSERT(DEFINED(__gatt_board_probe) || ORIGIN(DIAG) + LENGTH(DIAG) == ORIGIN(STACK),
       "unexpected stack boundary")
ASSERT(!DEFINED(__gatt_board_probe) || __ebss <= __stack_bottom, "application data overlaps GATT stack")
ASSERT(!__rtos || SIZEOF(.freertos_stacks) == LENGTH(TASK_STACKS), "unexpected FreeRTOS stack reservations")

/* Product layout v1 ends before FlashEnv. V2 applications have fixed bank origins. */
__application_end = DEFINED(__boot_slot_end) ? __boot_slot_end : 0x1003c000;
ASSERT(DEFINED(__probe_in_sram) || __fr29_image_end <= __application_end, "XIP payload exceeds application partition")

ASSERT(!__secure_bench || __stack_top <= 0x20018000, "secure profile exceeds application SRAM")

ASSERT(!(__dual_role || __signed_release) || (__boot_slots && __stack_top <= 0x20018000), "dual-role and signed OTA require an A/B application slot and internal SRAM")
