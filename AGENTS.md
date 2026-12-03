# MoteFrame contributor and agent rules

- Portable framework crates in `crates/` cover interfaces, drawing, display
  transport, buses, read-only storage views, bounded BLE values, assets, and input.
  Keep these runtime crates `no_std`, allocation-free, and `forbid(unsafe_code)`.
- Shared BLE host/controller integration and reusable external peripheral
  drivers belong in `devices/crates/`. FR8029D
  registers, wiring, radio, Flash drivers, and runtime integration belong in
  `devices/firmware/fr8029d-bringup/`. Keep these dependencies out of the
  portable framework. Keep private product code, vendor files, original assets,
  and device dumps outside the repository.
- Use `embedded-hal` and `embedded-graphics`; avoid duplicate abstractions when
  their existing contracts apply. Runtime crates must not depend on `std`.
- Preserve synchronous completion, bounded I/O obligations, first-error
  reporting, and poisoned-bus behavior. Never retry uncertain writes silently.
- Hardware examples must be supplied by adapters outside the portable core.
  Host fixtures demonstrate software behavior, not electrical qualification.
- Use one responsibility per crate; keep dependencies within this workspace or
  the explicitly approved upstream dependency set.
- Run `make check` for Rust changes and `make supply-chain` for dependency changes.
  Run `make hooks` before any explicitly authorized commit.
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
  artifact once under its SHA-256 and make the stored object read-only.
- For each board restore, take a fresh full-chip readback into a new file.
  Keep the pre-flash backup through restore and write-protection verification.
  Before deduplicating, verify the size and SHA-256 of both the new file and
  the stored object. Record the run ID, relative path, capture time and digest
  before replacing the duplicate with a relative link. Reopen the run path and
  check its digest. Preserve differing readbacks for diagnosis.

## Acceptance records on main

- Reuse the project checkout for sequential branches. Use a separate worktree
  when tasks run concurrently or two versions need a side-by-side comparison.
- On the feature branch, add a short acceptance entry to the relevant firmware
  README. Include the tested commit and image digest, board and runtime profile,
  checks performed, results and outstanding checks. Distinguish host tests, CI
  and board measurements. Use a run ID to locate private evidence.
- Include the acceptance entry in the same merge as the code it covers. Before
  retiring the worktree, verify that the entry and tested changes reached
  `main` and that each referenced run and artifact opens from the external
  archive with its recorded digest. Leave the build cache out of the archive.
