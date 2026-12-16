---
name: embedded-board-bringup
description: Port a MoteFrame board, choose startup and interrupt ownership, or link bare-metal and FreeRTOS firmware for a specific chip.
---

# Board and runtime integration

Identify package, board revision, schematic, memory map, clocks, target and
boot path. Consult [hardware ownership](../../../docs/architecture/hardware-support.md)
and the [EVB](../../../devices/boards/fr8029d-evb/README.md) when assigning pins.
Record unresolved peripherals without guessing wiring. Continue chip checks
that are independent of missing components.

Keep registers and clock capabilities in the chip backend, wiring and jumpers
in the board, and interrupt ownership, startup and partitions in firmware.
Check the shared [FreeRTOS bridge](../../../devices/runtimes/freertos/) for
tick, exception handlers and task stacks. Trace reset through vector relocation,
data copy, BSS clear, interrupt enable and scheduler handoff.

Example from the MoteFrame root for FR8029D, thumbv8m.main-none-eabi release.
The [builder](../../../devices/firmware/fr8029d-bringup/build-radio.sh)
selects the adjacent Cargo.toml and fr8029d-ble-adv. Use a fresh output directory
and a local pinned V11.2.0 kernel checkout as FREERTOS_KERNEL_DIR.

```sh
set -eu
fw=devices/firmware/fr8029d-bringup
out=$(mktemp -d)
echo "$out"
for packet in short long; do
  for runtime in bare rtos; do
    features=ble-gatt-xip,ble-gatt-event-driven
    if [ "$packet" = long ]; then features="$features,ble-gatt-dle"; fi
    if [ "$runtime" = rtos ]; then features="$features,ble-gatt-freertos"; fi
    CARGO_TARGET_DIR="$out/target" sh "$fw/build-radio.sh" --offline --features "$features"
    cp "$out/target/thumbv8m.main-none-eabi/release/fr8029d-ble-adv" "$out/$runtime-$packet.elf"
  done
done
```

Check each ELF's reset vector, load and run addresses, stack bounds and
reserved regions. A link can succeed with the wrong entry point. Pass the
printed directory and feature list to [verification](../embedded-verification/SKILL.md).
Remove disposable outputs after use and preserve acceptance artifacts.

FR8029DP uses [its own manifest](../../../devices/firmware/fr8029dp-bringup/Cargo.toml)
and freertos feature. Follow its CI role and PSRAM matrix. For a downstream
port, link the product bin in its own workspace. Hardware acceptance needs
matching board observations of cold boot, clocks, interrupt wake and reset.
