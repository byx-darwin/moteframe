# MoteFrame contributor and agent rules

- Portable framework crates in `crates/` cover interfaces, drawing, display
  transport, buses, read-only storage views, bounded BLE values, assets, and input.
  Keep these runtime crates `no_std`, allocation-free, and `forbid(unsafe_code)`.
- Shared BLE components and reusable external peripheral drivers belong in
  `devices/crates/`. Place register, radio and Flash drivers under
  `devices/chips/<vendor>/`, sharing family code where chip behavior agrees.
  Board wiring, pin assignments and jumpers belong in `devices/boards/<board>/`.
  Firmware composes those layers and sets partitions, timing and build profiles.
  The shared FreeRTOS bridge lives in `devices/runtimes/freertos/`.
  Keep these device dependencies out of the portable framework. Follow the
  [hardware architecture](docs/architecture/hardware-support.md).
  Keep private product code, vendor files, original assets and device dumps
  outside the repository.
- Use `embedded-hal` and `embedded-graphics`; avoid duplicate abstractions when
  their existing contracts apply. Runtime crates must not depend on `std`.
- Preserve synchronous completion, bounded I/O obligations, first-error
  reporting, and poisoned-bus behavior. Never retry uncertain writes silently.
- Hardware examples must be supplied by adapters outside the portable core.
  Host fixtures demonstrate software behavior, not electrical qualification.
- Use one responsibility per crate; keep dependencies within this workspace or
  the explicitly approved upstream dependency set.
- Run `make check` for Rust changes. When a change affects device code or its
  build, run the relevant host tests and ARM builds from the
  [device CI matrix](.github/workflows/check.yml).
  Shared device crates, chips and boards use `devices/Cargo.toml`. Each bring-up
  firmware has its own manifest under `devices/firmware/`. For shared changes,
  build each affected firmware and its applicable bare-metal and FreeRTOS profiles.
- Run `make supply-chain` for dependency changes. It audits the root, device
  workspace and both independent firmware manifests using their locked graphs.
  Fetch their dependencies and the advisory database before working offline.
  Run `make hooks` before an explicitly authorized commit.
- Never stage, commit, push, publish, create a release, or operate hardware
  without explicit user authorization. Repository creation alone is not push
  authorization. Never run `cargo clean` or overwrite unrelated changes.
- Test behavior, errors and boundaries; carry the existing regressions with
  extracted implementations. New behavior needs a failing test first.
- Public APIs need documentation, explicit errors and `Debug` implementations.
  Byte/event containers redact payloads, routing identities and backend internals from Debug.
  No `todo!`, `unimplemented!`, production `unwrap`/`expect`, or hidden failures.
- Apply Conventional Commits. Keep secrets and private paths out of source,
  documentation, examples, logs intended for distribution, and commit messages.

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

- Reuse the project checkout for sequential branches. Use a separate worktree
  when tasks run concurrently or two versions need a side-by-side comparison.
  Place linked checkouts in `.worktree/<task>/` and keep standalone logs in
  the build directory or private archive. The source boundary skips registered
  project worktrees during its disk scan and checks the parent Git index.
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
