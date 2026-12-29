# MoteFrame contributor and agent rules

Confirm the requested checkout, branch and worktree status. Preserve unrelated changes, ignored evidence and originals. Work offline unless the task authorizes more. Keep private product code, supplier materials, original assets and raw captures outside this repository. Keep credentials and private paths out of public sources, logs, reports and commit messages.

MoteFrame is in stable maintenance. [Agent standards V1.0](docs/standards/README.md#稳定维护) are frozen. Keep confirmed defects separate from pending verification. A coverage gap alone does not open a development phase.

## Scope and ownership

- Keep `crates/` portable, `no_std`, heap-free and `#![forbid(unsafe_code)]`. Keep dependencies on `devices/` out of the portable core. Separate host tooling. Reusable drivers and protocols in `devices/crates/` keep runtime dependencies free of `std`. Follow [Rust contracts](docs/standards/rust-coding.md), including first failing tests, explicit errors and redacted diagnostics.
- [Hardware boundaries](docs/architecture/hardware-support.md) put registers in chips, wiring in boards, and feature selection, partitions and scheduling in firmware. Share the FreeRTOS bridge. Apply [HAL recovery](docs/standards/hal-contract.md) and [runtime safety](docs/standards/runtime-safety.md). Never silently retry uncertain writes.
- Use [module rules](docs/standards/module-design.md) for feature or lifecycle changes. Products own their policy and [versioned acceptance](docs/standards/downstream.md).

## Find the relevant embedded guide

Read the matching entry and relevant [standards](docs/standards/README.md) when needed. For a narrow lookup go straight to the owning source. Examples assume a framework checkout unless specified.

| Task | Guide | Required checks |
| --- | --- | --- |
| Place code across portable, chip, board and product layers | [Architecture](.agents/skills/embedded-architecture/SKILL.md) | Layer dependencies and one rejected boundary |
| Select Cargo features and check startup order and size | [Modules](.agents/skills/embedded-module-manager/SKILL.md) | Resolved providers, reverse stop order and ELF deltas |
| Transfer buffers, cancellation and ownership across interfaces | [Port contracts](.agents/skills/embedded-port-contract/SKILL.md) | Single terminal result, late callback, physical idle and sleep veto |
| Compare vendor SDK versions and migrate a backend | [SDK adapter](.agents/skills/embedded-sdk-adapter/SKILL.md) | ABI, callbacks, stale headers and libraries, A/B/A rollback |
| Portable dependencies, allocation, unsafe and Rust FFI | [no_std](.agents/skills/embedded-no-std/SKILL.md) | Target graph, allocations, unsafe boundary and release behavior |
| I²C or SPI device transactions | [Peripheral drivers](.agents/skills/embedded-peripheral-drivers/SKILL.md) | Transaction order, units and first bus failure |
| S1 · Trace schematic nets, connectors and jumper options | [Schematic reader](.agents/skills/embedded-schematic-reader/SKILL.md) | Net endpoints, connector orientation and ambiguity |
| S2 · Extract product requirements, acceptance plans and open decisions | [Product specifications](.agents/skills/embedded-spec-reader/SKILL.md) | Source cell, open decisions and evidence status |
| S3 · Extract exact-package pinout and chip capabilities | [Datasheet extractor](.agents/skills/embedded-datasheet-extractor/SKILL.md) | Exact package, bonded pins and empty mux cells |
| S4 · Check wiring, mux and active pin ownership | [Circuit check](.agents/skills/embedded-circuit-check/SKILL.md) | Selected routes, aliases and conflicts |
| Chip, board, startup and runtime integration | [Board bring-up](.agents/skills/embedded-board-bringup/SKILL.md) | Clock source, exception owner and both runtime links |
| Image budgets and measurement evidence | [Verification](.agents/skills/embedded-verification/SKILL.md) | Complete profile keys, product limits and measured watermarks |
| GATT, sessions and roles | [BLE protocol](.agents/skills/embedded-ble-protocol/SKILL.md) | Per-session ownership and reconnect with stale events |
| Deferred configuration and durable recovery | [Flash storage](.agents/skills/embedded-flash-storage/SKILL.md) | Last committed value after interruption and readback |
| Update reception, trial boot and rollback | [OTA recovery](.agents/skills/embedded-ota-recovery/SKILL.md) | Exact image tests, confirmation and failure rollback |
| Rendering, transfer and touch mapping | [Display and input](.agents/skills/embedded-display-input/SKILL.md) | Scratch bound, partial writes and input mapping |
| Authorized hardware campaigns and recovery | [Bench workflow](.agents/skills/embedded-bench-workflow/SKILL.md) | Explicit scope, verified backup and independent restore |
| Offline replay and cross-checking traces | [Log analysis](.agents/skills/embedded-log-analysis/SKILL.md) | Run identity, counter completeness and correlated timestamps |

## Verification

- Rust changes require `make check`. Use `make supply-chain` on all locked graphs for dependency changes. Prepare locked dependencies and advisory data before offline checks.
- For device or build changes also run affected host and target [CI jobs](.github/workflows/check.yml). Resolve features in `devices/Cargo.toml` and each consuming firmware manifest. Cover applicable bare-metal and FreeRTOS profiles, peripheral, dual and applicable central/client profiles for role changes, both packet lengths for buffer or scheduling changes and OTA-enabled images for upgrade claims.
- Report the revision, profile, actual checks, skips and gaps. Separate host assertions, fault replay, target compilation, final ELF load/static RAM/reservations and board observations. Stack headroom requires measured watermarks, workload and profile thresholds. Reuse evidence only for matching candidates and conditions. For guide changes follow [maintenance checks](docs/standards/README.md) and verify references, examples and claims.

## Authorization and Git

- Require explicit user authorization for staging, commits, merges, pushes, publishing, releases, cleanup and hardware operations, including serial, debugger access, reads, resets, flashing and OTA. Respect existing authorization. Continue independent offline work if blocked.
- Use Conventional Commits. Before an authorized commit inspect inputs, isolate unrelated work and run `make hooks`. It can rewrite non-ignored untracked files too. Recheck the diff and keep hooks enabled. Never run `cargo clean`.
- Reuse the checkout for sequential work. Check registered worktrees before switching or creating one. Follow host path and session requirements, otherwise verify ignore rules and use `.worktree/<task>/` under the main checkout. The boundary skips registered project worktrees on disk and checks the parent index.

## Debug logs and firmware evidence

Before capture, hardware work, deduplication or cleanup follow the [mandatory evidence procedure](docs/standards/downstream.md#debug-logs-and-firmware-evidence). Keep acceptance files outside rotation. Restore requires an independent full-chip comparison and verification of both original and baseline write protection.

## Acceptance records on main

Follow [acceptance and retirement rules](docs/standards/downstream.md#acceptance-records-on-main). Include firmware results in its README with the same merge. Keep product evidence private and verify archived references before retiring a worktree.
