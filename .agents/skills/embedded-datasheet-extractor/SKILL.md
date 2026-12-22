---
name: embedded-datasheet-extractor
description: Extract package pinout, multiplexing, memories and peripheral register evidence from datasheets, reference manuals and SDK headers (S3 芯片手册提取). For actual board nets use embedded-schematic-reader.
---

# S3 · Extract device facts

Identify the full ordering code, package, manual revisions, errata and SDK
version. Prefer a matching SVD or vendor header for structured register data.
Check conflicting values against the manual and errata. Cite each definition
with units, page or symbol and confidence. Keep family mux rows separate from
bonded pins and populated board devices. Preserve empty table columns. Never
infer a mux number by counting words.

## FR8029D QFN68

From the MoteFrame root with Python 3.9+ and Poppler pdftotext, set MATERIALS
to the FR802X materials ZIP, SDK to the v0.3.6 ZIP and OUT to a fresh private
directory outside the repository, or reuse the directory from [S1](../embedded-schematic-reader/SKILL.md).

```sh
umask 077
: "${OUT:?Set OUT to a private directory first}"
python3 -B devices/scripts/hardware_review.py chip "$MATERIALS" "$SDK" > "$OUT/chip.json"
```

For separate files, pass the V1.5 reference PDF and fr802x.h in place of
the ZIPs and add `--package "$QFN_PDF" --selection "$SELECTION_PDF"`.
The [adapter](../../../devices/scripts/hardware_review.py) pins the five
reviewed input editions across S1 and S3. A digest mismatch calls for a new
profile review. Keep PDFs, header contents and extracted JSON private.

- Selection guide (2025-12), p6. Check the [model table](../../../devices/chips/freqchip/README.md).
  The wrapped P suffix marks a separate PSRAM variant. Retain Mbit versus KB.
- QFN68 reference V1.2 p1. Match side and rotated pads to physical pin
  numbers. Compare with V1.5 table 34-1 pp609–610. Expect 48 family rows
  and 42 bonded GPIOs. The tool covers selected serial, I²C, GPIO, PWM,
  USB, SWD and analog touch columns. Unlisted alternates remain unknown.
- Compare I2C0 addresses on pp46 and 166 and IRQ on p48 against
  `I2C0_BASE` and `I2C0_IRQn`. Preserve discrepancies for
  [S4](../embedded-circuit-check/SKILL.md) even when SDK and Rust agree.

Report unsupported functions and missing inputs separately. For other
devices apply the same evidence rules to their own sources. Do not infer
actual wiring or program a register from a family table.
