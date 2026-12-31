/* Reference budget from the SDK Flash example. Keep the ROM's first 4 KiB free. */
MEMORY {
    IMAGE (rx) : ORIGIN = 0x01001000, LENGTH = 32K
    RAM (rw) : ORIGIN = 0x20000000, LENGTH = 64K
}
__stack_bottom = __stack_top - 2048;
ASSERT(ADDR(.vectors) == 0x01001000 && SIZEOF(.vectors) == 196, "invalid reference vectors")
ASSERT(__bss_end <= __stack_bottom, "reference RAM overlaps MSP")
ASSERT(SIZEOF(.data) > 0 && SIZEOF(.bss) > 0, "missing startup probes")
