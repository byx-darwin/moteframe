---
name: embedded-flash-storage
description: Design deferred configuration writes and replay interrupted A/B snapshot recovery on bounded embedded storage.
---

# Durable configuration

Start with erase and program sizes, slot ownership, maximum payload,
protection state and the allowed blocking interval. Keep the commit format
in [storage](../../../crates/moteframe-storage/), busy/error handling in
the chip backend, and scheduling and layout in product firmware.
For firmware installation use [OTA recovery](../embedded-ota-recovery/SKILL.md).

Check full erase spans against boot, staging, application, environment
and both config slots before the first write. Apply edits in RAM and keep
only the newest dirty value. When acquisition or BLE timing precludes
persistence, assert zero new erases and programs. After disconnect let
firmware recheck the window. Report saved only after commit and readback.

Run from the MoteFrame root on the host with the indicated extra features.

```sh
set -eu
cargo test --locked --offline --manifest-path Cargo.toml -p moteframe-storage --features config-store --test deferred --test snapshot
cargo test --locked --offline --manifest-path devices/firmware/fr8029d-bringup/Cargo.toml --features qspi-config --test qspi_config
```

Use [snapshot faults](../../../crates/moteframe-storage/tests/snapshot.rs)
to interrupt slot B before its commit marker. Reopen and recover A, retry
with different bytes and verify the new generation. Include page boundaries,
a second interruption, and rejection of 513 bytes before any mutation
when the configured maximum is 512.

In a downstream integration, edit three times while connected. Check the
final RAM value, deferred status, one new generation and readback after
restart. Distinguish model failure, MCU reset and actual loss of NOR power.
For an authorized WIP power-loss trial correlate the busy interval with
measured NOR rail collapse and rule out alternate power paths.
