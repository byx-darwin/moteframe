---
name: embedded-ble-protocol
description: Implement BLE framing, connection isolation, GATT subscriptions or peripheral and dual-role behavior in MoteFrame.
---

# BLE sessions and roles

Identify local role, characteristic properties, request type, negotiated
ATT MTU, authentication and bonding policy. Route link state and HCI to
[ble-controller](../../../devices/crates/ble-controller/), GATT to
[ble-host-trouble](../../../devices/crates/ble-host-trouble/) and application
frames to the [wearable protocol](../../../devices/crates/moteframe-wearable-protocol/tests/).
Hand installation decisions to [OTA recovery](../embedded-ota-recovery/SKILL.md).

Exercise legal and oversized frames, corrupt proofs, expiry and reconnect.
For a single notification or Write Request, bound the value by ATT MTU minus
three and the characteristic's limit. Account for any application header
within that value. PHY rate and link-layer data length are separate inputs.

Run at the MoteFrame root on the host with default protocol features.

```sh
cargo test --locked --offline --manifest-path devices/Cargo.toml -p moteframe-wearable-protocol --test session --test channels
```

For role changes inspect the [CI matrix](../../../.github/workflows/check.yml).
FR8029D uses build-radio.sh --role peripheral or dual for its role profiles.
FR8029DP heartbeat uses ble-gatt-peripheral or ble-gatt-dual and optional
freertos. Its product-link package uses peripheral or dual. Check normal
target features for unintended central or scan dependencies in peripheral builds.

In a downstream product, test a new connection before authenticating.
Reject stale application privileges and queued events. On an authorized
link, discover the service, authenticate as required, verify CCCD state
under the bonding policy and subscribe. Send a unique 20-byte Write Request
when supported. Record its response and matching Notify independently, then
disconnect and repeat with a new payload. Drop the link before acknowledgment
and check the client never reports a successful write from a stale event.
