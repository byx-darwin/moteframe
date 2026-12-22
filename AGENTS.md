# MoteFrame contributor and agent rules

## Scope and ownership

Use the repository, branch, board and environment named by the user. If the
session points elsewhere, explicitly select the requested checkout. For Git
work check the directory, branch and status. Preserve existing modifications,
staged files, untracked work and ignored evidence.

- `crates/` owns portable interfaces and implementations, including storage
  views and optional configuration writes. Keep portable runtime crates
  `no_std`, allocation-free and `#![forbid(unsafe_code)]`. Isolate host tools
  and test dependencies. Keep device dependencies out of the portable core.
- `devices/crates/` owns reusable peripheral drivers, BLE components,
  wearable protocols and OTA reception. Keep runtime dependencies free of
  `std`. Hardware examples use adapters outside portable crates.
- `devices/chips/<vendor>/` owns registers, clocks, radio and Flash drivers.
  Share family code where documented behavior agrees. Board wiring, pins
  and jumpers belong in `devices/boards/<board>/`. Firmware selects services,
  partitions, timing, interrupts and runtime. Share the FreeRTOS bridge in
  `devices/runtimes/freertos/`. See [hardware support](docs/architecture/hardware-support.md).
- Downstream products own their installation policy and acceptance records.
  Pin the upstream revision and preserve license and attribution when
  distributing examples. Keep private product code, vendor materials,
  original assets and device dumps outside this repository. Exclude secrets
  and private paths from public sources, logs and commit messages.

## Find the relevant embedded guide

Use the guide matching the task. For a narrow lookup, consult the owning
manifest or implementation directly. Examples run from a MoteFrame checkout
unless specified. Downstream builds use the product lockfile and release bin.

| Task | Guide |
| --- | --- |
| Portable runtime dependencies and allocation | [no_std](.agents/skills/embedded-no-std/SKILL.md) |
| I²C or SPI device transactions | [Peripheral drivers](.agents/skills/embedded-peripheral-drivers/SKILL.md) |
| S1 · Trace schematic nets, connectors and jumper options | [Schematic reader](.agents/skills/embedded-schematic-reader/SKILL.md) |
| S2 · Extract product requirements, acceptance plans and open decisions | [Product specifications](.agents/skills/embedded-spec-reader/SKILL.md) |
| S3 · Extract exact-package pinout and chip capabilities | [Datasheet extractor](.agents/skills/embedded-datasheet-extractor/SKILL.md) |
| S4 · Check wiring, mux and active pin ownership | [Circuit check](.agents/skills/embedded-circuit-check/SKILL.md) |
| Chip, board, startup and runtime integration | [Board bring-up](.agents/skills/embedded-board-bringup/SKILL.md) |
| Image budgets and measurement evidence | [Verification](.agents/skills/embedded-verification/SKILL.md) |
| GATT, sessions and roles | [BLE protocol](.agents/skills/embedded-ble-protocol/SKILL.md) |
| Deferred configuration and durable recovery | [Flash storage](.agents/skills/embedded-flash-storage/SKILL.md) |
| Update reception, trial boot and rollback | [OTA recovery](.agents/skills/embedded-ota-recovery/SKILL.md) |
| Rendering, transfer and touch mapping | [Display and input](.agents/skills/embedded-display-input/SKILL.md) |
| Authorized hardware campaigns and recovery | [Bench workflow](.agents/skills/embedded-bench-workflow/SKILL.md) |
| Offline replay and cross-checking traces | [Log analysis](.agents/skills/embedded-log-analysis/SKILL.md) |

## Implementation contracts

- Reuse `embedded-hal` and `embedded-graphics` where applicable. Give each
  crate one responsibility. Use workspace or approved upstream dependencies.
- Preserve synchronous completion, bounded I/O, first-error reporting and
  poisoned-bus behavior. Never silently retry uncertain writes. Distinguish
  active RAM values from committed values verified by readback.
- Establish a failing test for new behavior first. Cover failures and
  boundaries. Keep regressions with extracted code. Document public APIs,
  provide explicit errors and implement `Debug`. Redact payloads, routing
  identities and backend internals in byte and event container diagnostics.
  No production `unwrap` or `expect`, `todo!`, `unimplemented!` or hidden failures.

## Verification

- Run `make check` at the root for Rust changes. For device or build
  changes also run the relevant host and target jobs from the
  [CI matrix](.github/workflows/check.yml). Shared devices use
  `devices/Cargo.toml`. Each bring-up firmware has its own manifest.
  Cover each affected consumer and applicable bare-metal and FreeRTOS
  profiles. Check peripheral and dual builds for role changes, short and
  long packets for buffer or scheduling changes, and OTA-enabled images
  for upgrade claims. Resolve feature names per manifest.
- For dependency changes run `make supply-chain` across the locked root,
  device and independent firmware graphs. Prepare dependency and advisory
  data before offline work. Report missing inputs and skipped checks.
- For documentation check references, commands and claims within scope.
  Distinguish host tests, fault replay, cross-compilation, ELF linking, CI
  and hardware measurements. Report Flash load, static RAM and reserved
  stack from the matching ELF. Runtime headroom needs the measured stack,
  workload, method and profile-specific threshold. Reuse evidence only
  when the candidate, configuration and measured claim still match.

## Authorization and Git

- Require explicit user authorization for staging, commits, merges, pushes,
  publishing, releases, cleanup and hardware access. This includes debugger
  connections, device reads, resets, flashing and OTA. Respect the approved
  scope and continue independent checks when one step is blocked.
- Use Conventional Commits. Run `make hooks` before an authorized commit.
  It includes non-ignored untracked files and can rewrite them. Inspect the
  inputs, isolate the candidate if needed and recheck the final diff. Keep
  hooks enabled. Never run `cargo clean` or overwrite unrelated work.
- Reuse a checkout for sequential work when appropriate. Inspect registered
  worktrees before switching or creating one. Follow the host's worktree
  location and attachment requirements. For ordinary CLI use, verify the
  ignore rule and use `.worktree/<task>/` under the primary checkout.
  The boundary skips registered project worktrees during its disk scan and
  checks the parent index.

## Debug logs and firmware evidence

- For routine sessions, log errors, state changes and counters. Configure the
  host recorder to rotate at 10 MiB and keep three files per session, including
  the active file. Keep routine logs from successful sessions for seven days.
  Capture HCI or J-Link traces for a specific failure. Pin the failing run and
  a successful comparison until the issue is closed. Keep formal acceptance
  evidence outside the rotation.
- Keep temporary builds in Cargo's target directory. Archive individual files
  used for acceptance in a private store outside the checkout. For each flashed
  image, record its SHA-256, source commit, board and build profile. Keep the
  matching symbol ELF when crash analysis requires it. Store each distinct
  artifact once under its SHA-256 and make the stored object read-only. Use an
  owner-only archive (0700 directories, 0400 objects) for device credentials
  and full-chip readbacks that can contain them.
- Before flashing, record the board, Flash capacity and backup SHA-256 under
  the run ID. With the Flash idle, read and record the raw protection registers,
  the protection-bit masks for this Flash and the expected SDK baseline separately.
  If the initial state differs from the required trial baseline, resolve the
  discrepancy before the first write. After restore and reset, take
  a fresh full-chip readback into a new file. Verify both files have that size
  and the backup still has its recorded SHA-256. Compare the readback byte for
  byte with that backup (e.g. `cmp`). With the Flash idle again, read and record
  the same registers. For each mask, compare the masked final value with both
  the masked pre-flash reading and the masked SDK baseline. Report a successful
  restore only after the full-chip comparison and both protection checks pass.
  Record the readback digest alongside the three register values and masks.
  Keep the backup and the fresh readback on any mismatch or incomplete check.
  The FR8029D SDK v0.3.6 trials check a 1 MiB Flash and compare both idle
  register bytes in full (masks 0xFF, baseline SR1=0x7C and SR2=0x02).
  After the trial script passes its sector and boot checks, complete the
  full-chip comparison independently.
- Deduplicate captures after all acceptance tools that need the originals
  have passed. FR8026D `fr26-confirm-boot` requires private NOR and VTOR
  regular files captured after the activation receipt. Preserve their original
  modification times and keep them available for retry on failure.
  Verify the size and SHA-256 of both the new file and the stored object.
  Record the run ID, relative path, capture time and digest
  before replacing the duplicate with a relative link. Reopen the run path and
  check its digest. Preserve differing readbacks for diagnosis.

## Acceptance records on main

- For a firmware change, record acceptance in its README. For a host-only
  framework or tool change, use the relevant module README or existing
  verification document. For documentation-only changes, record the checks
  in the change description. Record the tested revision, checks, results and
  remaining work. Distinguish host tests, CI and board measurements.
  Add the image digest and build profile when testing an image, board details
  when using hardware, and a run ID when referencing private evidence.
- Include the acceptance entry in the same merge as the code it covers. Before
  retiring the worktree, verify that the tested changes and any required entry
  reached `main` and that each referenced run and artifact opens from the external
  archive with its recorded digest. Leave the build cache out of the archive.
