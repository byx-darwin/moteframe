---
name: embedded-no-std
description: Create or extract portable MoteFrame Rust runtime crates and diagnose target-only std or allocator dependencies.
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
