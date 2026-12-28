---
name: embedded-architecture
description: Decide where a new capability belongs in MoteFrame or review dependency direction across portable crates, drivers, boards and products.
---

# Trace a feature across layers

Start with the caller, target manifest, hardware variants and the behavior the
product needs. For an already placed driver's wire transaction use the
[driver guide](../embedded-peripheral-drivers/SKILL.md).

1. Trace one request and its error path. Mark who schedules it, owns the bus,
   interprets data and decides whether to retry. Compare a second chip before
   introducing a shared interface. Use [hardware ownership](../../../docs/architecture/hardware-support.md).
2. For [GX112](../../../devices/crates/moteframe-gx112/src/lib.rs), keep the
   temperature encoding in the device driver and bus contracts in
   [moteframe-i2c](../../../crates/moteframe-i2c/). The chip owns controller
   operations, the board supplies wiring, the application chooses sampling.
   A chip register type in the portable API would force unrelated users to
   depend on that chip. The caller waits for the first conversion and keeps
   exclusive target access across the STOP between pointer write and read.
   In interrupt mode a register read can clear ALERT.
3. From the framework root check portable dependencies, then run the host
   driver's synthetic bus with default features.

```sh
make boundary
cargo test --frozen --manifest-path devices/Cargo.toml -p moteframe-gx112 --test temperature
```

Confirm pointer-selection failure reaches the caller without a read. Return
the layer map, forbidden dependency, affected consumers and evidence. A real
route still requires a board-specific test. In a product checkout trace its
own wiring and final bin rather than extending a public example with private data.

The offline guide gate requires one passing host test from the framework root.

```sh
cargo test --frozen --manifest-path devices/Cargo.toml -p moteframe-gx112 --test temperature failed_pointer_selection_returns_the_original_error_before_reading -- --exact
```

In `make guide-tests`, also verify that a portable member importing a device crate fails the [dependency boundary](../../../scripts/tests/test_boundary.py).

Run `make assurance` to check all device members. Reject upward dependencies even through optional helpers. Check the selected target graph separately. See [execution checks](../../../docs/standards/verification.md#架构与执行回执).

For downstream upgrades, check the [policy diff](../../../docs/standards/downstream.md#条款变更清单)
and the [evidence checklist](../../../docs/standards/verification.md#条款验收方式).
Inspect dependency sources and moved bin paths in the private checkout.
Require new evidence for a newly strengthened constraint or a revised obligation.

Inspect changes to the evidence method, check entry, acceptance criterion and
direct release profile settings. Check new decision and evidence IDs against
all past clauses in the supplied indexes, including both histories on rollback.
