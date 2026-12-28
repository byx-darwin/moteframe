---
name: embedded-module-manager
description: Add, disable or review optional firmware services, Cargo feature dependencies, startup order, rollback and linked resource cost.
---

# Verify a feature selection

Identify the final bin, runtime, manifest, lockfile, defaults and baseline
ELF. Apply [module rules](../../../docs/standards/module-design.md).
Use [verification](../embedded-verification/SKILL.md) for measurement alone.

Trace each enabled feature to its provider and inspect the target's normal
dependencies. If another edge restores a disabled default, report that path.
Keep startup ordering separate from Cargo selection. Identify who cleans up
a partially initialized module, which successful dependencies stop in reverse
order and what remains quarantined if recovery fails.

For [services](../../../devices/crates/moteframe-services/README.md), from
the framework root compare the FR8026D bare heartbeat graphs, then exercise
ownership and logging together on the host.

```sh
cargo tree --frozen --manifest-path devices/firmware/fr8026d-bringup/Cargo.toml --target thumbv8m.main-none-eabi --no-default-features -e normal,features
cargo tree --frozen --manifest-path devices/firmware/fr8026d-bringup/Cargo.toml --target thumbv8m.main-none-eabi --no-default-features --features resources -e normal,features
cargo test --frozen --manifest-path devices/Cargo.toml -p moteframe-services --no-default-features --features resources,logging,diagnostics --test services
```

The services dependency should appear only in the second tree. A conflicting
claim must leave the original route intact. To measure the effect of logging
with the other two services enabled, link the same bare bin twice from the
framework root. Preserve separate output directories for symbol comparison.

```sh
set -eu
out=$(mktemp -d)
echo "$out"
cargo build --frozen --manifest-path devices/firmware/fr8026d-bringup/Cargo.toml --release --target thumbv8m.main-none-eabi --bin fr8026d-bare --no-default-features --features resources,diagnostics,logging --target-dir "$out/on"
cargo build --frozen --manifest-path devices/firmware/fr8026d-bringup/Cargo.toml --release --target thumbv8m.main-none-eabi --bin fr8026d-bare --no-default-features --features resources,diagnostics --target-dir "$out/off"
```

In each output read `thumbv8m.main-none-eabi/release/fr8026d-bare`. Compare
the span from the start of .data through the end of .bss, then inspect the
retained symbols, load span and separate stack reservations. Report the
difference as enabled minus disabled. Keep the graphs, rollback tests and
ELF evidence separate. In a product checkout repeat for each shipping bin.

The [budget matrix](../../../devices/scripts/firmware_budget.py) behind
`make firmware-budget` covers all eight combinations across both runtimes
on four chips. Compare each pair to the same chip and runtime with services
off, then to each single service. Keep the report. Temporary ELFs are removed.

The offline guide gate requires one passing host test from the framework root.

```sh
cargo test --frozen --manifest-path devices/Cargo.toml -p moteframe-services --no-default-features --features resources,logging,diagnostics --test services permission_conflict_and_uncertain_release -- --exact
```

Use [the external product check](../../../scripts/check_product.py) for two
independent builds and startup rollback. Follow [the prerequisites](../../../docs/standards/verification.md#离线验收入口).
Use the JSON budget report to inspect resolved service paths and retained
BOARD and BOOT bytes. A path to a disabled service is a failure even if link
optimization removes its code.

The guide gate also checks indirect reactivation and startup cycles. Use `make external-product` to run the same cleanup assertions in debug and release builds.

In the full [host consumer](../../../examples/external-services/src/main.rs),
try removing another subscriber, releasing as a non-owner after everyone
leaves, and replaying an old session after reacquiring the same route.
Require one owner release per generation and unchanged live subscriptions
on rejection. The dispatcher supplies identity in this model.

Trace a missing selection back to its consumer. For duplicate pins or
providers, name both owners. Change `after` only for a selected provider
that starts too late. Run `python3 -B -m unittest scripts.tests.test_profiles.BehaviorTests`
from the framework root.
