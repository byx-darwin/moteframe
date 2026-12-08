# Offline device foundation

An independent consumer of input, UI, source-backed assets, storage views and BLE
value contracts. The library is `no_std`, allocation-free and unsafe-forbidden.
All ports are explicit synthetic models. There is no radio, private protocol,
product screen, health algorithm, original resource or hardware access.

Run from the repository root with prepared dependencies:

```sh
make device-foundation
cargo run --manifest-path examples/device-foundation/Cargo.toml --offline --locked --example replay -- target/foundation.ppm
cargo run --manifest-path examples/device-foundation/Cargo.toml --offline --locked --features small-memory --example replay -- target/foundation-small.ppm
```

The replay's parent output directory must already exist; `make device-foundation`
creates its own output directory. It exports final PPM pixels, behavior counters,
Cortex-M33 layouts, linked sections and local frame evidence under
`target/device-foundation`. See [the complete integration report](../../docs/device-foundation.md).

`UiMemory` owns UI state and pixels. `Demo` borrows it for a long-lived session and
owns `Services`, immutable `Catalog` descriptors and decoder scratch. Display and
reader are supplied per step. A copied visual snapshot stays fixed for a complete
frame; events arriving between tiles request only the next frame.

Services run before/after every frame attempt, including Idle, pacing or errors,
and after each successful tile. Each round polls once, receives at most one whole
value, attempts at most one pending notification and processes at most one raw
sample. It consumes any resulting button or touch event before processing the
next sample, preserving enqueue order even at equal timestamps. Adapters must
separately bound their operation time. Logical work counts are not real-time guarantees.

The caller retains any sample/value rejected by local Full. The service owner
retains a popped sample when a recognized event queue fills. A notification retry
keeps the original payload and target. Unknown acceptance stops resubmission until
explicit resolution using the exact token; it never guesses. Backend capacity
faults require explicit repair/retry. Queue acceptance is not peer delivery.
Generation/characteristic/bearer changes retire old work; a failed poll does not
use a cached route. Real BLE stacks and concurrent ISR access need external adapters.

Default / `small-memory` capacities are actual inline arrays:

| Owner | Default | Small |
| --- | ---: | ---: |
| UI pixels | 32 | 8 |
| Raw samples | 8 | 2 |
| Each recognized event queue | 4 | 1 |
| Single notification / each committed RX slot (bytes) | 16 | 8 |
| Encoded asset scratch (bytes) | 16 | 2 |

The app feature changes capacity; it does not enable extra features on the runtime
crates. Six relative path runtime dependencies, an independent lock and empty
default features keep the example copyable within this repository layout.
LICENSE and NOTICE apply to distribution, including commercial use.

The panel integration test uses `moteframe-display` as a development dependency.
It feeds the example scene through DCS window commands into simulated panel RAM.
The test checks the color strip and touch selection digit, clears panel RAM
during sleep, rejects a stale release after touch cancellation and verifies a
complete first frame after wake. A model notification is admitted between two
pixel writes. The delay adapter services input and link work during sleep and
wake settling. These observations cover call order and pixel data. Actual
display transfer time, radio deadlines and electrical behavior require a board.


The optional [`TimedLink`](src/timing.rs) measures the elapsed time before the
first actual link poll, between polls, and from the last poll to the report.
Supply a bounded monotonic microsecond clock and a budget for the measurement
window. The adapter records attempts, including failures. Check the service
report and peer delivery separately. A regressing clock or a window with no
measurable elapsed time cannot pass. Reuse the same wrapper through drawing,
panel settling and idle time to include gaps across those boundaries.

The SPI panel replay charges one microsecond per byte and control-pin
operation. The longest first-frame service gap is 89 µs with 32-pixel tiles
and 41 µs with 8-pixel tiles. Servicing the link every 100 µs in the panel
delay callback yields a 104 µs maximum including the panel command. The test
accepts 104 µs and rejects an injected 105 µs gap.

Owner generations are supplied by the caller to `Services::new` and must never
be reused for coexisting or reconstructed owners in one recovery domain. Tokens
combine that generation with a checked, nonwrapping sequence; no global allocator
is hidden in the example. Real adapters retire their own old committed values and
allocate a new subscription identity even when disable/re-enable occurs between
polls. The synthetic model's `set_enabled` purges its RX source and advances the
route generation; exhaustion keeps the route disabled.
