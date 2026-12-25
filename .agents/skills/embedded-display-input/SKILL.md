---
name: embedded-display-input
description: Tune low-memory rendering and display transfers or verify touch-to-screen mapping and failed refresh recovery.
---

# Display buffers and input

Identify logical dimensions, orientation, pixel format, transport limits,
scratch capacity and touch coordinates. Separate [UI rendering](../../../crates/moteframe-ui/)
from [display transport](../../../crates/moteframe-display/) and
[input mapping](../../../crates/moteframe-input/tests/coordinate_map.rs).
Use the board guide for panel wiring.

From the MoteFrame root, test both host configurations in the independent
[consumer](../../../examples/ui-low-memory/README.md) using its Cargo.toml
and lockfile. Build its low-memory ARM library and test input in the root workspace.

```sh
set -eu
(
  cd examples/ui-low-memory
  cargo test --locked --offline --test render
  cargo test --locked --offline --features ui-low-memory --test render
  cargo build --locked --offline --release --target thumbv8m.main-none-eabi --features ui-low-memory --lib
)
cargo test --locked --offline --manifest-path Cargo.toml -p moteframe-input --test coordinate_map
```

For the 64 by 8 RGB565 full-frame fixture, reducing the array from 32 to
8 pixels reduces scratch from 64 to 16 bytes and increases writes from
16 to 64. Compare all pixels and bound each write. Inject a failed write
and require the dirty request to survive for retry. Check rotated corners
and out-of-bounds touches.

Report scratch and total linked RAM separately. In the downstream workspace
check the real panel driver's transfer limits. For authorized hardware runs
measure frame completion and input-to-visible-response latency with a
known pattern, orientation and event source.

The host guide checks also cover all four rotated corner maps and retrying a touch cancellation with a full queue. These cases do not establish physical touch latency.
