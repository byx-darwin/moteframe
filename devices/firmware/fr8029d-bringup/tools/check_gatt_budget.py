"""Offline FR8029D event-driven XIP budgets. Requires clang and the Rust target tools."""
from pathlib import Path
import subprocess
import sys
import tempfile

from gatt_notify_memory import ELF_HEADER, elf_sections_and_symbols, inspect_image

SCRIPT = Path(__file__).resolve().parents[1] / "link.x"


def rust_lld():
    root = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip())
    info = subprocess.check_output(["rustc", "-vV"], text=True)
    host = next(line.split()[1] for line in info.splitlines() if line.startswith("host:"))
    return root / "lib" / "rustlib" / host / "bin" / "rust-lld"


def inspect(path, flash, ram, rtos, dle):
    blob = path.read_bytes()
    image = inspect_image(blob, xip=True)
    _, _, symbols = elf_sections_and_symbols(blob, ELF_HEADER.unpack_from(blob))

    def at(name):
        return symbols[name][0]

    stacks = {"msp": 1792, "ble": 16384, "idle": 1024} if rtos else {"msp": 22272}
    if not image.event_driven or ("__gatt_dle" in symbols) != dle or ("__gatt_freertos" in symbols) != rtos:
        raise ValueError(f"{path}: wrong GATT profile")
    if (at("__image_origin") != 0x10002000 or at("__image_length") != flash
            or at("__fr29_image_end") != 0x10002000 + image.payload_bytes
            or image.payload_bytes > flash or at("__fr29_image_end") > 0x1003C000):
        raise ValueError(f"{path}: Flash budget or FlashEnv boundary")
    if (at("__ram_origin") != 0x20003000 or at("__ram_limit") != 0x20003000 + ram
            or at("__sdata") != at("__ram_origin") or at("__ebss") > at("__ram_limit")
            or at("__stack_bottom") != at("__ram_limit") + (17408 if rtos else 0)
            or image.static_bytes > ram or image.report()["stack_reserved_bytes"] != stacks
            or image.task_stack_padding_bytes or at("__stack_top") != 0x20003000 + ram + sum(stacks.values())
            or image.diagnostics != (at("__stack_top"), 256)):
        raise ValueError(f"{path}: static RAM, stack or diagnostic boundary")
    print(path.name, image.digest, image.payload_bytes, image.static_bytes, stacks)


def link_case(lld, directory, flags, flash, ram, stacks, expected=None):
    # Generate an object, never patch the production linker script or the supplied ELF.
    obj = directory / "probe.o"
    source = f"""
    .section .vectors,"a"
    .space 320
    .text
    .global Reset_Handler
    .thumb_func
    Reset_Handler:
    .space {flash - 320}
    .bss
    .space {ram}
    .section .freertos_stacks,"aw",%nobits
    .space {stacks}
    """
    subprocess.run(["clang", "--target=thumbv8m.main-none-eabi", "-x", "assembler",
                    "-c", "-", "-o", obj], input=source, text=True, check=True)
    result = subprocess.run([lld, "-flavor", "gnu", *flags, "-T", SCRIPT, obj,
                             "-o", directory / "probe.elf"], capture_output=True, text=True)
    if expected is None:
        result.check_returncode()
    elif not result.returncode or expected not in result.stderr:
        raise ValueError(f"expected rejection for {expected}, got {result.returncode}: {result.stderr}")


def check(images):
    lld = rust_lld()
    with tempfile.TemporaryDirectory() as tmp:
        for runtime in ("bare", "rtos"):
            for packet in ("short", "long"):
                rtos, dle = runtime == "rtos", packet == "long"
                flash = ((72 if rtos else 68) + 8 * dle) * 1024
                ram = (1024 if rtos else 4096) + 1536 * dle
                stacks = 17408 if rtos else 0
                inspect(images / f"{runtime}-{packet}.elf", flash, ram, rtos, dle)
                flags = ["--defsym=__gatt_board_probe=1", "--defsym=__gatt_event_wake=1"]
                if rtos:
                    flags.append("--defsym=__gatt_freertos=1")
                if dle:
                    flags.append("--defsym=__gatt_dle=1")
                args = lld, Path(tmp), flags
                link_case(*args, flash, ram, stacks)
                link_case(*args, flash + 1, ram, stacks, "region 'IMAGE'")
                link_case(*args, flash, ram + 1, stacks, "region 'RAM'")
                if rtos:
                    link_case(*args, flash, ram, stacks - 4, "unexpected FreeRTOS stack reservations")
    print("4 ELF budgets, 4 exact fits and 10 expected linker rejections passed")


if __name__ == "__main__":
    check(Path(sys.argv[1]))
