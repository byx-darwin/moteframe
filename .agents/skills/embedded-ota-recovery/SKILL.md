---
name: embedded-ota-recovery
description: Test OTA chunk reception, checkpoint recovery, release validation, trial installation and rollback for a product boot layout.
---

# OTA reception and recovery

Identify protocol version, authenticated release identity, image length
and digest, checkpoint and erase sizes, active slot and installer. Keep
[receiver and release checks](../../../devices/crates/moteframe-ota/tests/)
separate from [FR8029D A/B policy](../../../devices/firmware/fr8029d-bringup/tests/ota_ab.rs).
Use the BLE guide for link and subscription issues.

Run host models at the MoteFrame root with the selected extra features.

```sh
set -eu
cargo test --locked --offline --manifest-path devices/Cargo.toml -p moteframe-ota --features release-auth --test receiver --test release
cargo test --locked --offline --manifest-path devices/firmware/fr8029d-bringup/Cargo.toml --features ota-release-auth --test ota_ab
```

- On suspension, resume the same release at a checkpoint aligned to an
  erase boundary within the received prefix. In the 4500-byte example,
  reject 4097 and resume at 4096. Check whether a reset retains progress.
- On an active transfer, skip a chunk or send FINISH early. Expect Invalid,
  a terminated transfer, rejection of stale RESUME and no published trial.
  Issue a fresh BEGIN and resend from zero.
- Require contiguous bytes through the declared end. Verify readback
  integrity and the applicable release signature, target role and slot.
  Before erase and again before publication, check all affected ranges.
  Confirm one durable installation record. Replay lost FINISH responses
  without duplicating writes where the installer supports replay.
- In both directions verify trial identity, confirmation surviving reboot,
  and return to the previous confirmed slot on deliberate non-confirmation.
  Compare reserved bytes including FlashEnv and both configuration slots.

Report results by phase. List ignored cases needing actual packaged images
separately. For downstream hardware use the product's installer, OTA-enabled
image and boot evidence. A successful transport response alone cannot prove
which slot ran. Follow [restore requirements](../../../AGENTS.md) for authorized trials.

For the [image jobs](../../../docs/standards/verification.md#升级与产品交付),
require all four OTA group receipts independently of the ELF budgets.
Keep the two layout runs tied to their respective image sets.
