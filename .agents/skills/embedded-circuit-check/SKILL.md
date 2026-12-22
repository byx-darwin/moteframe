---
name: embedded-circuit-check
description: Cross-check a board netlist, exact package, mux table and selected firmware routes for wiring, pin ownership or register conflicts (S4 电路交叉验证). Use before board bring-up or reviewing pin changes, without accessing hardware.
---

# S4 · Check selected routes

Join [S1 wiring](../embedded-schematic-reader/SKILL.md) to independent
[S3 device facts](../embedded-datasheet-extractor/SKILL.md) by component,
package pin and pad. Confirm editions and origin. Checksums detect stale
or edited inputs relative to a trusted capture. They do not authenticate
supplied JSON. Regenerate from originals when provenance is unknown.

From the MoteFrame root, point OUT at the private S1/S3 output directory.
Select only functions active together. Use separate runs for mutually
exclusive product modes.

```sh
python3 -B devices/scripts/hardware_review.py check "$OUT/board.json" "$OUT/chip.json" --use touch led swd uart
```

The [FR8029D adapter](../../../devices/scripts/hardware_review.py) checks
a package subset and MIC input polarity in every run. It reads the
[EVB constants](../../../devices/boards/fr8029d-evb/src/lib.rs), touch channel
indices, PWM4 pin/mux and [I²C route](../../../devices/chips/freqchip/fr802x/common/src/i2c/hardware.rs)
for selected uses. SWD, UART and USB are proposed routes. Source matching
covers named constants, not the running binary.

| Exit | Interpretation and next action |
|---|---|
| 0 | Selected mappings agree. Report the checked subset and outstanding physical checks. |
| 1 | Conflicting route, pin, mux or driver claim. Name each owner and stop the affected assignment. Negative control `--use usb i2c0` must flag PA0 and PA1. |
| 2 | Invalid input, unsupported edition, missing tool or changed source shape. Re-extract or adapt the reader. |
| 3 | Evidence needs review. Try `--use i2c0 buzzer`. Check the base address discrepancy, pull-up rail, USB isolation and J2 pins 1–2. |

For any board, include the evidence for each conclusion, conflicts, unknowns
and the next check. Verify voltage domains, polarity, power sequencing,
debug access and actual jumpers independently. Exclusive owners may use
different modes only with a verified release sequence. For another layout,
repeat the comparison using its own pin and function tables. The CLI checks
only FR8029D DEV0.2. See the [offline cases](../../../scripts/tests/test_hardware_review.py).
Pass reviewed wiring to [bring-up](../embedded-board-bringup/SKILL.md).
This check grants no permission to connect, flash or modify a board.
