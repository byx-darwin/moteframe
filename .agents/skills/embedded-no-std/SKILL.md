---
name: embedded-no-std
description: Create or extract portable MoteFrame Rust runtime crates and diagnose target-only std, alloc, unsafe, FFI and synchronization issues.
---

# Portable runtime boundaries

Start with the consumer's target, allowed dependencies, active features and
allocation policy. For host-only packaging tools use their host manifest.
For a portable library, follow [moteframe-core](../../../crates/moteframe-core/src/lib.rs).
Keep device adapters in the consumer. Separate host fixtures and dev dependencies
from normal target dependencies. Use fixed capacities or caller-owned storage
and surface capacity errors before mutating the bus.

Run from the MoteFrame root. Test faults on the host with defaults, then check
the minimal ARM library under the same features used for the tree.

```sh
set -eu
cargo test --locked --offline --manifest-path Cargo.toml -p moteframe-core --test faults
cargo tree --locked --offline --manifest-path Cargo.toml -p moteframe-core --target thumbv8m.main-none-eabi --no-default-features -e normal,features
cargo build --locked --offline --manifest-path Cargo.toml -p moteframe-core --lib --no-default-features --release --target thumbv8m.main-none-eabi
```

A host test can pass with a transitive default feature enabling std. Trace
the edge with Cargo's inverse tree and check the consumer's enabled feature
union too. Inspect live code for alloc, global allocators and hidden heap
paths, including callbacks. In the downstream workspace, link the final
product with its lockfile and inspect allocator references. Report the host
fault result, feature path, target build and any unresolved allocation paths.
A library build alone cannot establish a heap-free product.

## Check the target boundary

For unsafe adapters outside the portable core apply [RS-03](../../../docs/standards/rust-coding.md).
Check the panic strategy, linker sections, entry ABI, pointer validity, layout
and exclusive access across callbacks. Verify that the target implements the
atomic widths used and that one critical-section provider covers every caller.
An IRQ mask on one core cannot serialize another. For DMA ownership follow the
[port contract](../embedded-port-contract/SKILL.md).

Trace normal feature edges of the final consumer separately from build scripts
and proc macros. Compare defaults, minimal and conflicting selections. Inspect
build.rs, runners and post-link steps before running them. For the optional
services, check all three features on the M33 from the framework root.

```sh
cargo build --frozen --manifest-path devices/Cargo.toml -p moteframe-services --no-default-features --features resources,logging,diagnostics --target thumbv8m.main-none-eabi --lib --release
```

For a concrete FFI audit, compare the MH1902T [Rust declarations](../../../devices/firmware/mh1902t-bringup/src/lib.rs)
and [FreeRTOS configuration](../../../devices/firmware/mh1902t-bringup/freertos/FreeRTOSConfig.h).
The tick return value and delay argument require a 32-bit TickType_t.
Check the static allocation switch and disabled dynamic allocation, then
trace references to Rust allocation functions, C malloc and pvPortMalloc
in the final link map. A kernel setting alone does not cover C or Rust.

If an allocator appears only at final link, record the retaining symbol and
dependency path. Keep any unresolved FFI or runtime assumptions explicit.

The offline guide gate requires one passing host test from the framework root.

```sh
cargo test --frozen --manifest-path Cargo.toml -p moteframe-core --test faults uncertain_write_blocks_the_next_operation_and_other_chip_selects -- --exact
```

Reject transitive alloc and std features. Check mandatory operations outside debug assertions in both profiles. Use [the Miri probe](../../../docs/standards/verification.md#主机工具与电源回放) to check the Rust callback separately from the Clang-instrumented C fixture.

Use `make assurance` to run the same public API and error checks against
Debug and Release libraries. Require one success marker per execution. Check real resource leases under native execution and Miri, including uncertainty and reacquisition. See [execution checks](../../../docs/standards/verification.md#架构与执行回执).
