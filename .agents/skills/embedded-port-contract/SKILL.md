---
name: embedded-port-contract
description: Specify or review hardware adapter contracts for buffer ownership, DMA, callbacks, deadlines, cancellation and safe recovery.
---

# Follow one transfer to physical completion

Start with the caller and each actual backend. For wire format alone use the
[driver guide](../embedded-peripheral-drivers/SKILL.md). Record the allowed
context, units, caller-visible completion point, deadline clock, buffer
lifetime, and the owner that can stop the device.

Apply [HAL recovery](../../../docs/standards/hal-contract.md) and
[runtime safety](../../../docs/standards/runtime-safety.md). For asynchronous
ports test immediate completion, a cancelled request followed by a new one,
and the old callback arriving last. Only one terminal result can win. Verify
that dropping a future or timing out cannot expose memory still used by DMA.

From the framework root run the synchronous SPI and resource models on the host.

```sh
cargo test --frozen --manifest-path Cargo.toml -p moteframe-core --test shared_spi --test recovery
cargo test --frozen --manifest-path devices/Cargo.toml -p moteframe-services --no-default-features --features resources --test services
```

Check that transfer failure poisons shared access, chip select is released
as required, and an uncertain lease rejects reuse until explicit recovery.
Report first error, cleanup result and remaining ownership separately.

For a [late completion](../../../devices/crates/ble-controller/tests/controller.rs)
run this host model from the framework root. Require one executed test.

```sh
cargo test --frozen --manifest-path devices/Cargo.toml -p ble-controller --test controller full_tx_queue_disconnect_and_late_ack_cannot_complete_a_new_write -- --exact
```

After reconnect, the stale ACK must leave four packets pending. Two matching
ACKs for the same token must produce just one completion. These
models cannot prove DMA quiescence, electrical recovery or cancellation of a
product callback. Name the required downstream observation for each gap.

From the framework root replay a [synthetic cancellation](../../../scripts/probes/replay-example.json).

```sh
python3 -B scripts/contract_review.py replay scripts/probes/replay-example.json
```

Expect two releases and one ignored callback. Removing the first idle event
must reject release. See [trace rules](../../../docs/standards/verification.md#契约与回放).

For shared power and DMA cancellation run `make power-replay` at the framework root. Follow the [rail trace contract](../../../docs/standards/verification.md#主机工具与电源回放).

Use `make power-replay` for the joint trace. Match each DMA ticket to its terminal result, physical idle and release across cancellation and late callbacks. See [execution checks](../../../docs/standards/verification.md#架构与执行回执).

For the joint replay, reject a post after stopping with both slots full.
Count it once as stopping. Check that only capacity refusals count as
overflow and the reason counts sum to all rejected posts.
