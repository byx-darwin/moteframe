---
name: embedded-sdk-adapter
description: Port a vendor SDK behavior to a MoteFrame backend or compare SDK revisions for ABI, startup, clock, interrupt and build compatibility.
---

# Compare a vendor contract with the Rust port

Identify chip package, board revision, pinned SDK and patches, Rust target,
toolchain and permitted operations. Use [bring-up](../embedded-board-bringup/SKILL.md)
for board wiring and final links. Keep supplier files and product details
private. Inspect build scripts, runners and post-link commands before use.
A default vendor build may download to a device.

Map old and candidate behavior for reset vectors, clock units, IRQ clearing,
callback context, buffer ownership, ABI and image layout. Trace which startup
path owns SysTick and exceptions in bare metal and FreeRTOS. Record unsupported
capabilities and an explicit rollback to the previous revision and configuration.
Isolate outputs and preserve the original SDK checkout.

For [MH1902T](../../../devices/firmware/mh1902t-bringup/README.md), compare
the reference path to the [host fixture](../../../devices/chips/megahunt/mh1902t/tests/peripherals.rs).
From the framework root use the chip defaults and no BLE.

```sh
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --test peripherals
cargo build --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --no-default-features --lib --release --target thumbv7m-none-eabi
```

Check that a bad clock leaves pins untouched and a stalled UART never repeats
a write. Deliver the contract differences, failed or missing observations and
evidence per runtime. The host fixture and ARM library do not execute vendor
code. For startup changes follow the [offline prerequisites](../../../devices/firmware/mh1902t-bringup/README.md#离线复现),
[checks](../../../devices/firmware/mh1902t-bringup/check.py) and
[fault cases](../../../devices/firmware/mh1902t-bringup/check_faults.py).
`sdk-reference` is link evidence. `sdk-replay` exercises the model.
Measure real timing separately only within the approved hardware scope.

The offline guide gate requires one passing host test from the framework root.

```sh
cargo test --frozen --manifest-path devices/Cargo.toml -p mh1902t-chip --test peripherals bounded_uart_no_implicit_retry -- --exact
```

For normalized, public operation contracts compare the two revisions with the
[review tool](../../../scripts/contract_review.py). From the framework root
the [synthetic change](../../../scripts/probes/sdk-example.json) requires review
(exit 1). Check the changed unit and context and the missing lifetime.

```sh
rc=0
python3 -B scripts/contract_review.py sdk scripts/probes/sdk-example.json || rc=$?
test "$rc" = 1
```

Use [the input rules](../../../docs/standards/verification.md#契约与回放) for private
comparisons. Identical declarations alone do not qualify a vendor binary.

Run `make sdk-switch sdk-sanitize` at the framework root for native linkage, layout, callback and stale library checks. Follow the [host prerequisites](../../../docs/standards/verification.md#主机工具与电源回放). A synthetic library cannot qualify vendor binaries.

For a reviewed local MH1902T SDK, follow the [private header check](../../../docs/standards/verification.md#原厂头文件离线核对).
Run `make sdk-local` from the framework root with a separately pinned header digest.
Report missing inputs as unverified. Check UART0, GPIO, timer IRQ9, PWM,
I²C, SPI, watchdog and ADC against the reviewed register layout. Header
checks do not verify interrupt delivery or electrical behavior.
