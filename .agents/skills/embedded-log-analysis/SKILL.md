---
name: embedded-log-analysis
description: Replay existing embedded acceptance evidence, reconcile Mac BLE and J-Link traces with NOR contents, and identify missing, contradictory or retried observations without touching hardware.
---

# Reconcile recorded evidence

Work read-only. Identify the board, revision, image digests, runtime, roles,
slot direction, attempt and client build before joining events. Reject
ambiguous joins. Keep failed and repeated attempts separate. Never execute
files from a capture. For live work use the [bench workflow](../embedded-bench-workflow/SKILL.md).

Run the applicable command from the MoteFrame root against a trusted private
capture. For signed OTA supply the six-cell archive containing files.json.
For pinned OTA supply one work directory and its runtime. These
profiles require the recorded 239-byte DATA frame lengths. For archived
pinned evidence add `--archived` to verify the parent files.json, including
the coverage of the work directory. For fresh captures check the records
before deduplication and repeat with the index afterwards.

```sh
python3 -B devices/scripts/bench_logs.py "$ARCHIVE"
python3 -B devices/scripts/bench_stage2.py "$WORK" "$RUNTIME"
```

- [Signed checks](../../../devices/scripts/bench_logs.py) verify retained
  file hashes, unique cell coverage, proof and image identity, ordered
  counter deltas, Mac opcodes, resume lengths and byte-exact NOR effects.
  A hash index detects changes relative to that index. Verify its provenance
  separately. A generic CoreBluetooth error alone is inconclusive. Require
  the matching board rejection and zero erase/program delta. A missing
  counter sample is unknown, even if the final dump matches.
- [Pinned checks](../../../devices/scripts/bench_stage2.py) compare the
  4,500-byte checkpoint, rejection after reset, full DATA, replayed FINISH,
  journal generations, active slot and fresh restore. A deliberately ignored
  callback exercises client recovery. It cannot establish RF packet loss.
  For A to B use `--suite reset-ab`. Require one uninterrupted event
  journal from install through restoration, a fresh A boot after partial
  DATA, no mutation on stale RESUME, and two B boots with identical
  confirmed readbacks. Do not join separate attempts for A to B.
  For B to A use the default for a complete run. Use `--suite through-partial` only for
  an interrupted run recovered immediately after the first partial download.
  Use `--suite reset` for a separate reset-through-reboot run. Compare board,
  overlay and payload hashes before reporting complementary coverage.
  Add `--negatives-from "$FIRST_WORK"` to `--suite reset` to check the
  match and report both attempts separately. Never infer reboot from a
  partial run.
- For other boards construct a timeline from request ID, link, offset,
  operation and observation point. Report clock uncertainty. A host write
  callback, controller ACK, durable publication and successful boot prove
  different things. Cross-check with [OTA recovery](../embedded-ota-recovery/SKILL.md).

Report accepted/failed/incomplete cells separately, the first divergent
step, evidence filenames, baseline and final protection, and missing
observations. Preserve errors and their successful controls. Publish only
sanitized summaries and digests. An offline replay validates recorded
evidence and does not qualify a new image.
