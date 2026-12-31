/* Synthetic MPS2-AN385 only. Deliberately unrelated to MH1902T boot ROM. */
MEMORY {
    IMAGE (rx) : ORIGIN = 0x00000000, LENGTH = 64K
    RAM (rw) : ORIGIN = 0x20000000, LENGTH = 64K
}
__stack_bottom = __stack_top - 2048;
ASSERT(SIZEOF(.vectors) == 64, "only core exceptions are modeled")
ASSERT(__bss_end <= __stack_bottom, "model RAM overlaps MSP")
ASSERT(SIZEOF(.data) > 0 && SIZEOF(.bss) > 0, "missing startup probes")
