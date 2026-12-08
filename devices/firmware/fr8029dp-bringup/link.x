/* Debugger profiles. Leave the low 8 KiB of SRAM0 available to ROM. */
ENTRY(Reset_Handler)

/* The dual-role diagnostic models execution from the FR802x Flash aperture.
   A boot header and the final DP A/B slot layout are independent of this probe. */
__dual = DEFINED(__dp_ble_dual);
__ota = DEFINED(__dp_ble_ota);
__ab = DEFINED(__dp_ab_start);
__xip = __ab || __dual;
__image_origin = __ab ? __dp_ab_start : (__dual ? 0x10002000 : 0x20002000);
__image_capacity = __ab ? __dp_ab_end - __dp_ab_start : (__dual ? 128K :
    DEFINED(__dp_ble_gatt) ? (DEFINED(__dp_gatt_freertos) ? 74K : 72K) :
    (DEFINED(__dp_ble_central) ? 28K : (DEFINED(__dp_ble_scan) ? 18K : 12K)));
__data_origin = __xip ? 0x20002000 : __image_origin + __image_capacity;
__data_capacity = __ota ? (DEFINED(__dp_gatt_freertos) ? 40K : 8K) :
    __dual ? (DEFINED(__dp_gatt_freertos) ? 20K : 4K) :
    DEFINED(__dp_ble_gatt) ? (DEFINED(__dp_gatt_freertos) ? 12K : 4K) :
    (DEFINED(__dp_ble_central) ? 6K : 22K - __image_capacity);
__msp_capacity = __ota ? (DEFINED(__dp_gatt_freertos) ? 4K : 38K) :
    __dual ? (DEFINED(__dp_gatt_freertos) ? 2K : 16K) :
    DEFINED(__dp_ble_gatt) ? (DEFINED(__dp_gatt_freertos) ? 2K : 12K) :
    (DEFINED(__dp_ble_central) ? 3K : 2K);

MEMORY {
    IMAGE (rx) : ORIGIN = __image_origin, LENGTH = __image_capacity
    DATA  (rw) : ORIGIN = __data_origin, LENGTH = __data_capacity
    MSP   (rw) : ORIGIN = __data_origin + __data_capacity, LENGTH = __msp_capacity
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
    .dp_identity : { KEEP(*(.dp_identity)) } > IMAGE :code
    .dp_release_key : { KEEP(*(.dp_release_key)) } > IMAGE :code
    .dp_unit_profile : { KEEP(*(.dp_unit_profile)) } > IMAGE :code
    .dp_ota_device MAX(., ORIGIN(IMAGE) + (__ota ? __dp_ota_device_offset : 0)) :
        { KEEP(*(.dp_ota_device)) } > IMAGE :code
    .text MAX(ORIGIN(IMAGE) + (__ab ? 512 : 0), ALIGN(8)) :
        ALIGN(4) { *(.text .text.*) *(.rodata .rodata.*) } > IMAGE :code
    .ARM.exidx : ALIGN(4) { *(.ARM.exidx .ARM.exidx.*) } > IMAGE :code
    .data : ALIGN(4) {
        __sdata = .;
        *(.ramfunc .ramfunc.*)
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
    } > DATA :zero
}

PROVIDE(SVC_Handler = Default_Handler);
PROVIDE(PendSV_Handler = Default_Handler);
PROVIDE(SysTick_Handler = Default_Handler);
ASSERT(ADDR(.vectors) % 512 == 0 && SIZEOF(.vectors) == (16 + 51) * 4,
       "incorrect FR802x vector table")
ASSERT(!__ab || (ADDR(.dp_identity) == ORIGIN(IMAGE) + SIZEOF(.vectors) &&
                 SIZEOF(.dp_identity) == 32 && ADDR(.text) >= ORIGIN(IMAGE) + 512),
       "incorrect FR8029DP A/B image identity or code entry")
ASSERT(!__ota || (ADDR(.dp_release_key) == ADDR(.dp_identity) + SIZEOF(.dp_identity) &&
                  SIZEOF(.dp_release_key) == 65),
       "incorrect FR8029DP application release key")
ASSERT(!DEFINED(__dp_unit_start) ||
       (ADDR(.dp_unit_profile) == ADDR(.dp_release_key) + SIZEOF(.dp_release_key) &&
        SIZEOF(.dp_unit_profile) == 46),
       "incorrect FR8029DP signed unit profile")
ASSERT(!__ota || (ADDR(.dp_ota_device) == ORIGIN(IMAGE) + __dp_ota_device_offset &&
                  SIZEOF(.dp_ota_device) == 12 &&
                  ADDR(.dp_ota_device) + SIZEOF(.dp_ota_device) <= ORIGIN(IMAGE) + 512),
       "incorrect FR8029DP OTA device record")
ASSERT(__ebss <= __stack_bottom && __stack_top % 8 == 0, "invalid exception stack")
ASSERT(__stack_top <= (DEFINED(__dp_ble_gatt) ? 0x20018000 : 0x20010000),
       "DP SRAM probe exceeds the enabled banks")
