---
name: embedded-verification
description: Compare embedded image budgets or assess evidence for stack headroom, timing, power and firmware acceptance.
---

# Compare matched firmware

Pair each candidate with its revision, local changes, board, toolchain,
target, profile, enabled features, linker layout and workload. Check the
actual feature graph before attaching a result. Separate a host assertion,
an offline fault replay, a target build and a board observation.

For the [four FR8029D builds](../embedded-board-bringup/SKILL.md) run this
host analysis from the MoteFrame root using the printed directory as out.
These are GATT XIP links. OTA FINISH requires a separate OTA-enabled build.

```sh
set -eu
test -d "${out:?set out to the four-ELF directory}"
for packet in short long; do
  shasum -a 256 "$out/bare-$packet.elf" "$out/rtos-$packet.elf"
  python3 -B devices/firmware/fr8029d-bringup/tools/gatt_notify_memory.py compare "$out/bare-$packet.elf" "$out/rtos-$packet.elf"
done
```

Report loadable Flash bytes including initialized data, static RAM including
alignment and BSS, reserved regions and stack reservations separately.
Use the downstream product ELF and its own linker limits for product claims.
If a budget fails, compare maps and section deltas with one change at a time.

A reserved stack says nothing about its low-water mark. Measure the minimum
free bytes per task and interrupt stack under the named worst case, converting
words using the port's unit. The [SRAM trial](../../../devices/firmware/fr8029d-bringup/tools/gatt_notify_sram_trial.tcl)
defaults to 512 B for its FreeRTOS BLE task. Check the invoked threshold.
Other profiles need their own criteria. Mark unavailable measurements pending.

With hardware authorization, record synchronized timestamp or edge traces
for timing, and rail, voltage, sample rate, workload and integration interval
for power. Bind observations to a run ID and flashed image digest as well
as the ELF digest. Follow the [archive rules](../../../AGENTS.md).

Verify the [independent profile inventory](../../../scripts/acceptance.py) before interpreting deltas. Downstream users compare declarations against [product limits](../../../docs/standards/downstream.md#产品资源预算) and separately verify the measured ELF.

Inspect load and run intervals separately. Reject overlapping task stacks. Require both the CI step result and the matching budget output for each image group. See [execution checks](../../../docs/standards/verification.md#架构与执行回执).

For [DS-05](../../../docs/standards/downstream.md#产品镜像证据), compare Rust
target properties with the supported little-endian ARM32 bare-metal ELF
layout. Matching labels in the index and budget cannot establish this.
Match the declared chip family to the ELF architecture, soft-float ABI,
kernel markers and static stack inventory. Try dropping a task from both
inputs. Check the exact part, board, dynamic tasks and watermarks separately.
Use the [profile checks](../../../docs/standards/verification.md#设备配置矩阵)
to distinguish target lint, links and model runs.

Use the [Rust replay checks](../../../docs/standards/verification.md#rust-命令与延后补验)
to match each deferred case to its later image test. Check the
[exported budgets](../../../docs/standards/verification.md#预算归档) against
the same runtime, slot and growth limits used at link time. A missing test
or an exceeded limit blocks acceptance even when all three jobs are green.

Reject mixed success and failure diagnostics in the same Miri or QEMU check.
Compare matching ELF digests across all groups, including their resource values.
Review checker version differences before comparing groups. Recompute
both free bytes and the largest gap from the exported RAM offsets. A nested
task stack already occupies static memory.

For a retry, add each previous run directory with `--history` to the
[acceptance report](../../../docs/standards/verification.md#合并本地与远端验收).
Keep missing attempts visible. Require device cases and profile receipts
in the current attempt even if a previous attempt had a complete log.
