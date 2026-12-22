---
name: embedded-bench-workflow
description: Plan or run a gated MoteFrame hardware acceptance campaign with a Mac and J-Link, including preflight, fault injection, restoration and evidence capture. For existing logs alone use embedded-log-analysis.
---

# Run one board campaign

Start from the [test matrix](../../../docs/plans/2026-12-16-moteframe-test-matrix.md).
Identify the requested cells, board revision, device identity source, firmware
commit plus local diff, runtime, roles, slots, packet profile and expected
outcomes. Verify the board operation scope in [AGENTS.md](../../../AGENTS.md).
A successful replay never authorizes a board operation.

## Offline first

From the repository root, set ARCHIVE to the private six-cell signed OTA
archive. The default command reads evidence only. Do not import lab scripts
from the archive. A missing or corrupt file blocks live execution.

```sh
python3 -B -m unittest discover -s scripts/tests -p test_bench.py
python3 -B devices/scripts/bench_workflow.py "$ARCHIVE"
```

For FR8029D DEV0.2 use the pinned
[B to A](../../../devices/firmware/fr8029d-bringup/README.md#t3-pinned-ba)
or [A to B](../../../devices/firmware/fr8029d-bringup/README.md#t3-pinned-ab) profile
and the [Mac client](../../../devices/scripts/ble_ota.swift).
Build the fault client separately. Verify its offline vectors and the two
matched ARM images before any write. Use a private 0700 work directory per
attempt, a reviewed executable adapter outside ARCHIVE, and one exclusive
probe. Confirm power, correct target ID, recovery tool availability and a
full SDK backup with the expected protection bytes before install.

## Authorized live run only

This profile requires 239-byte DATA. It checks 4,500 B before reset,
rejects a stale 4 KiB resume, restarts at zero, resumes at 64 KiB, and
replays only FINISH. Confirmation and a second reset must each prove
the running application and the journal generation.

Use the [runner](../../../devices/scripts/bench_workflow.py) once per
runtime. Set ADAPTER to an absolute path and RUNTIME to bare or freertos.
Use an empty WORK. Redirect host output to a sibling file.
The default suite runs B to A including four invalid images. For a
reset-only campaign starting from stock, append `--suite reset` (B to A)
or `--suite reset-ab` (A to B) to the live command. Both start with
a new 4,500-byte upload and require one installation only. Use the
matching adapter, slot pair and Mac flag. Never reinstall between
download and confirmation. The runner repeats the replay before invoking
the adapter.

```sh
python3 -B devices/scripts/bench_workflow.py "$ARCHIVE" live "$ADAPTER" "$WORK" "$RUNTIME" --allow-temporary-flash
```

The adapter takes runtime and one operation, in WORK. Prepare must be
non-programming. Install must verify the original device before writing.
Each trial returns only after the Mac client exits and SWD captures are
closed. Restore must be independently callable after partial installation.
On failure stop subsequent trials. Preserve the failed run and verify the
fresh post-reset full read and both status bytes. On probe loss, interrupted
restore or host termination mark the board unresolved until recovery is
verified. Never blindly rerun install.

Return the matched cells, failures, exclusions, run ID and restoration
result using [log analysis](../embedded-log-analysis/SKILL.md). Downstream
products must provide their own geometry, adapter, acceptance predicates
and recovery procedure. Keep raw dumps, IDs and vendor tools private.
