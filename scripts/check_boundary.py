#!/usr/bin/env python3
"""Check the initial portable source allowlist and standalone Cargo graph."""
from pathlib import Path
import argparse
import hashlib
import json
import os
import re
import subprocess
import sys

PACKAGES = {"moteframe-core", "moteframe-ui", "moteframe-display", "moteframe-i2c", "moteframe-storage", "moteframe-ble", "moteframe-assets", "moteframe-input"}
UPSTREAM = {"embedded-hal", "embedded-graphics", "embedded-graphics-core"}
RESOLVED_UPSTREAM = UPSTREAM | {
    "autocfg", "az", "byteorder", "embedded-graphics-core", "float-cmp", "micromath", "num-traits",
}
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
RUST_FILES = {
    "moteframe-core": {"src/lib.rs", "src/read.rs", "src/spi.rs", "src/hal.rs", "tests/hal.rs", "tests/recovery.rs", "tests/shared_spi.rs", "tests/faults.rs"},
    "moteframe-ui": {
        "src/lib.rs", "src/geometry.rs", "src/layout.rs", "src/refresh.rs", "src/stream.rs",
        "tests/damage.rs", "tests/refresh.rs", "tests/cooperative.rs", "tests/foundation.rs",
        "tests/dcs.rs", "tests/colors.rs", "tests/configuration.rs", "tests/session.rs", "tests/pacing.rs", "tests/run.rs",
        "examples/config_memory.rs", "src/configuration.rs", "src/resources.rs", "src/session.rs", "src/pacing.rs", "examples/offline.rs", "examples/memory.rs",
    },
    "moteframe-display": {"src/lib.rs", "src/sequence.rs", "src/spi.rs", "src/shared.rs", "tests/recovery.rs", "tests/shared.rs", "tests/spi.rs", "tests/stream.rs"},
    "moteframe-i2c": {"src/lib.rs", "src/resources.rs", "src/checked.rs", "src/controller.rs", "tests/read.rs", "tests/extensions.rs", "tests/wire.rs"},
    "moteframe-storage": {
        "src/lib.rs", "src/deferred.rs", "src/snapshot.rs", "src/write.rs",
        "tests/read.rs", "tests/debug.rs", "tests/deferred.rs", "tests/snapshot.rs",
    },
    "moteframe-ble": {"src/lib.rs", "tests/values.rs", "tests/debug.rs"},
    "moteframe-assets": {"src/lib.rs", "src/raster.rs", "src/formats.rs", "tests/raster.rs", "tests/ui.rs"},
    "moteframe-input": {
        "src/lib.rs", "src/queue.rs", "src/button.rs", "src/touch.rs", "src/touch/tracker.rs",
        "src/coordinate_map.rs", "tests/coordinate_map.rs", "tests/input.rs", "tests/touch_readings.rs",
    },
}
PACKAGE_DOCS = {"moteframe-storage": {"storage-config-snapshot.md"}}
ROOT_FILES = {
    "examples/external-mh1902t/Cargo.toml", "examples/external-mh1902t/Cargo.lock",
    "examples/external-mh1902t/build.rs", "examples/external-mh1902t/src/standalone.rs",
    "examples/external-mh1902t/src/lib.rs", "examples/external-mh1902t/README.md",
    "examples/external-services/Cargo.toml", "examples/external-services/Cargo.lock",
    "examples/external-services/src/main.rs",
    "embedded-skills.lock.json", "docs/skill-distribution.md",
    "docs/standards/history.md", "docs/standards/verification.md",
    "docs/standards/README.md", "docs/standards/rust-coding.md",
    "docs/standards/runtime-safety.md", "docs/standards/hal-contract.md",
    "docs/standards/module-design.md", "docs/standards/downstream.md",
    ".agents/skills/embedded-architecture/SKILL.md",
    ".agents/skills/embedded-module-manager/SKILL.md",
    ".agents/skills/embedded-port-contract/SKILL.md",
    ".agents/skills/embedded-sdk-adapter/SKILL.md",
    "docs/plans/2026-12-08-embedded-rust-skills.md",
    "docs/plans/2026-12-16-moteframe-test-matrix.md",
    ".agents/skills/embedded-schematic-reader/SKILL.md",
    ".agents/skills/embedded-spec-reader/SKILL.md",
    ".agents/skills/embedded-datasheet-extractor/SKILL.md",
    ".agents/skills/embedded-circuit-check/SKILL.md",
    ".agents/skills/embedded-no-std/SKILL.md",
    ".agents/skills/embedded-peripheral-drivers/SKILL.md",
    ".agents/skills/embedded-board-bringup/SKILL.md",
    ".agents/skills/embedded-verification/SKILL.md",
    ".agents/skills/embedded-ble-protocol/SKILL.md",
    ".agents/skills/embedded-flash-storage/SKILL.md",
    ".agents/skills/embedded-ota-recovery/SKILL.md",
    ".agents/skills/embedded-display-input/SKILL.md",
    ".agents/skills/embedded-bench-workflow/SKILL.md",
    ".agents/skills/embedded-log-analysis/SKILL.md",
    ".gitignore", ".pre-commit-config.yaml", ".typos.toml", ".gitleaks.toml", "AGENTS.md", "Cargo.toml",
    "Cargo.lock", "Makefile", "rust-toolchain.toml", "deny.toml", "README.md",
    "CONTRIBUTING.md", "LICENSE", "NOTICE", "NOTICE.md",
    ".github/workflows/check.yml", "devices/deny.toml",
    "docs/progress.md", "docs/verification.md", "docs/rust-1.100.1-evaluation.md",
    "docs/architecture/hardware-support.md", "docs/architecture/fr8029dp-display-platform.md",
    "devices/chips/freqchip/README.md", "devices/boards/fr8029d-evb/README.md",
    "docs/plans/2026-11-02-foundation-extraction.md", "specs/foundation-extraction.md",
    "docs/plans/2026-11-02-publication.md",
    "specs/color-types.md", "docs/plans/2026-11-02-color-types.md", "docs/color-types.md",
    "specs/core-extensibility.md", "docs/plans/2026-11-02-core-extensibility.md",
    "docs/core-extensibility.md",
    "specs/i2c-extensibility.md", "docs/plans/2026-11-03-i2c-extensibility.md", "docs/i2c-extensibility.md",
    "specs/portable-modules.md", "docs/plans/2026-11-03-portable-modules.md", "docs/portable-modules.md",
    "specs/assets-input.md", "docs/plans/2026-11-03-assets-input.md", "docs/assets-input.md", "docs/public-contracts.md",
    "examples/ui-low-memory/Cargo.toml", "examples/ui-low-memory/Cargo.lock", "examples/ui-low-memory/README.md",
    "examples/ui-low-memory/src/lib.rs", "examples/ui-low-memory/tests/render.rs",
    "specs/device-foundation.md", "docs/plans/2026-11-03-device-foundation.md", "docs/device-foundation.md",
    "examples/device-foundation/Cargo.toml", "examples/device-foundation/Cargo.lock",
    "examples/device-foundation/LICENSE", "examples/device-foundation/NOTICE", "examples/device-foundation/README.md",
    "examples/device-foundation/src/lib.rs", "examples/device-foundation/src/model.rs",
    "examples/device-foundation/src/services.rs", "examples/device-foundation/src/runtime.rs",
    "examples/device-foundation/src/scene.rs", "examples/device-foundation/src/probe.rs",
    "examples/device-foundation/src/timing.rs",
    "examples/device-foundation/examples/replay.rs", "examples/device-foundation/tests/services.rs",
    "examples/device-foundation/tests/integration.rs", "examples/device-foundation/tests/replay.rs",
    "examples/device-foundation/tests/panel.rs",
    "docs/ui-memory-profiles.md",
    "docs/ui-configuration-review-r02.md", "docs/ui-configuration-implementation.md", "docs/ui-configuration.md", "docs/plans/2026-11-02-ui-configuration.md",
}
SCRIPTS = {
    "scripts/migration_baseline.py", "scripts/probes/migration-baseline.json",
    "scripts/probes/migration-runtime.json", "scripts/probes/migration-build.json", "scripts/tests/test_migration.py",
    "scripts/probes/migration-tasks.json", "scripts/runtime_probe.py",
    "scripts/probes/migration-uart.json", "scripts/probes/migration-pins.json",
    "scripts/probes/migration-exti.json", "scripts/uart_probe.py",
    "scripts/mh1902t_layout.py", "scripts/layout_probe.py", "scripts/ota_probe.py",
    "scripts/sram_probe.py", "scripts/sram_image.py", "scripts/sram_cases.py",
    "scripts/probes/sram/Cargo.lock", "scripts/probes/sram/build.rs", "scripts/probes/sram/sram.x",
    "scripts/probes/sram/diagnostic.rs", "scripts/probes/sram/exercise.rs", "scripts/probes/sram/main.rs",
    "scripts/boot_probe.py", "scripts/probes/boot/boot.lock", "scripts/probes/boot/build.rs",
    "scripts/probes/boot/loader.rs", "scripts/probes/boot/fixture.rs",
    "scripts/probes/boot/nor.rs", "scripts/probes/boot/exercise.rs",
    "scripts/probes/uart-irq/ota.lock", "scripts/probes/uart-irq/ota.rs",
    "scripts/probes/uart-irq/ota_arm.rs", "scripts/probes/uart-irq/ota_host.rs",
    "scripts/probes/uart-irq/ota_port.rs",
    "scripts/probes/uart-irq/layout.lock", "scripts/probes/uart-irq/layout.rs",
    "scripts/probes/uart-irq/peripherals.rs", "scripts/probes/uart-irq/qspi.rs",
    "scripts/probes/uart-irq/nor.rs",
    "scripts/probes/uart-irq/Cargo.lock", "scripts/probes/uart-irq/build.rs", "scripts/probes/uart-irq/main.rs",
    "scripts/probes/freertos-task/Cargo.lock", "scripts/probes/freertos-task/build.rs",
    "scripts/probes/freertos-task/main.rs", "scripts/probes/freertos-task/policy.c",
    "scripts/probes/freertos-task/FreeRTOSConfig.h",
    "scripts/release_linux.py", "scripts/release_link.py", "scripts/release-linux.lock.json",
    "scripts/tests/test_linux_release.py",
    "scripts/arm_image.py", "scripts/python_cases.py", "scripts/tests/test_maintenance.py",
    "scripts/ci_cases.py", "scripts/doctor.py", "scripts/ci_details.py", "scripts/profile_replay.py",
    "scripts/budget_compare.py", "scripts/cargo_changes.py", "scripts/tests/test_verification.py",
    "scripts/device_profiles.py", "scripts/profile_checks.py", "scripts/acceptance_report.py", "scripts/tests/test_profiles.py", "scripts/probes/profile-tests.json",
    "scripts/assurance.py", "scripts/device_evidence.py", "scripts/probes/flash-evidence.tcl", "scripts/tests/test_assurance.py",
    "scripts/probes/joint-example.json", "scripts/probes/consumer.rs",
    "scripts/acceptance.py", "scripts/sdk_probe.py", "scripts/tests/test_acceptance.py",
    "scripts/probes/ffi.c", "scripts/probes/ffi.rs", "scripts/probes/power-example.json",
    "scripts/delivery.py", "scripts/profile_budget.py", "scripts/tests/test_delivery.py",
    "scripts/check_product.py", "scripts/guide_cases.py", "scripts/contract_review.py",
    "scripts/probes/sdk-example.json", "scripts/probes/replay-example.json",
    "scripts/tests/test_agent_gates.py", "scripts/tests/test_contract_review.py",
    "scripts/check_skills.py", "scripts/tests/test_skills.py",
    "scripts/skill_distribution.py", "scripts/skill_host_probe.py", "scripts/tests/test_skill_distribution.py",
    "scripts/skill_package.py", "scripts/skill_export.py", "scripts/tests/test_skill_package.py",
    "devices/scripts/firmware_budget.py", "scripts/tests/test_firmware_budget.py",
    "scripts/build_cache.py", "scripts/tests/test_build_cache.py",
    "scripts/check_secrets.py", "scripts/tests/test_secrets.py",
    "scripts/check_boundary.py", "scripts/commit_message.py", "scripts/check_example.py",
    "scripts/cargo_artifacts.py", "scripts/check_packages.py", "scripts/tests/test_boundary.py",
    "scripts/tests/test_commit_message.py", "scripts/tests/test_example.py",
    "scripts/tests/test_packages.py",
    "scripts/check_memory.py", "scripts/tests/test_memory.py", "scripts/check_ui_configuration.py", "scripts/check_ui_memory.py", "scripts/tests/test_ui_memory.py", "scripts/tests/test_ui_configuration.py",
    "scripts/check_core_compatibility.py", "scripts/tests/test_core_compatibility.py",
    "scripts/probes/core_compat.rs", "scripts/core-compatibility-baseline.json",
    "scripts/check_i2c_compatibility.py", "scripts/tests/test_i2c_compatibility.py",
    "scripts/probes/i2c_compat.rs", "scripts/i2c-compatibility-baseline.json",
    "scripts/check_build_context.py", "scripts/build-context-migrations.json", "scripts/tests/test_build_context.py",
    "scripts/check_ui_low_memory.py", "scripts/check_portable_modules.py", "scripts/probes/portable_modules.rs", "scripts/tests/test_portable_modules.py",
    "scripts/check_device_foundation.py", "scripts/probes/device_foundation.rs", "scripts/tests/test_device_foundation.py",
    "scripts/check_assets_input.py", "scripts/probes/assets_input.rs", "scripts/tests/test_assets_input.py",
    "devices/scripts/hardware_review.py", "scripts/tests/test_hardware_review.py",
    "devices/scripts/product_spec.py", "scripts/tests/test_product_spec.py",
    "scripts/tests/test_fr8029dp_ble_acceptance.py", "scripts/tests/test_bench.py",
}
ARM_PROBES = {
    # Offline-only Cortex-M3 reset and SRAM exception traps. No debugger or MMIO.
    "scripts/probes/sram/main.rs": "8b5a3b34b1ef1188aa0857ad7785a51dfcb377c75672c2ea7d861fa958141a96",
    # Masked reset, isolated simulator RAM and a checked MSP/Thumb handoff on MPS2 only.
    "scripts/probes/boot/loader.rs": "b7e519dba3a211a9bc5ecc25b57a3f649f52c504610436fec741736e896eba1e",
    # One boot-only borrow of a private static sector, guarded by an atomic swap.
    "scripts/probes/uart-irq/nor.rs": "7dcb7a77efb87c44959bc0c17e2d8ed09a964d65acc2024659baa5f522fbaa29",
    "scripts/probes/uart-irq/layout.rs": "6f82abf3d2809f4b1fc1310d729d133268247624be81f67c7ed31fe22a5c465c",
    "scripts/probes/freertos-task/main.rs": "9b5693572a2bad506087c849b1797033a2b0b24d2cf8d0fa67929cf702144d35",
    "scripts/probes/uart-irq/main.rs": "1e6e435ea3ddd452c07bc13f688d769216f9e87f5407d6323b8543df972d5f14",
}
REVIEWED_HANDBOOKS = {
    "docs/protocols/wattch/wattch-application-protocol-v0.5.4-command-handbook.pdf":
        "5fa9a5f8e639824192d3ce6ad2b2bc1deb4aefc573fa44cd82a3c9494445c1fb",
    "docs/protocols/wattch/wattch-application-protocol-v0.5.4-factory.pdf":
        "d57198891caaf40e0e18ca508c027c808ab58ed5bf2f1cd40ff58a01afa662d8",
}
BINARY_SUFFIXES = {".bin", ".lib", ".a", ".elf", ".hex", ".pdf", ".doc", ".docx", ".png", ".jpg", ".zip", ".7z", ".rar", ".pem", ".key"}
DEVICE_FIRMWARE = {"fr8026d-bringup", "fr8029d-bringup", "fr8029dp-bringup"}
SHARED_DEVICE_CRATES = {
    "moteframe-services",
    "ble-controller", "ble-host-trouble", "moteframe-ota", "moteframe-wearable-protocol",
    "moteframe-bd1866", "moteframe-gh3026",
    "moteframe-gx112", "moteframe-sc7a20", "moteframe-sgm41562",
}
DEVICE_ARTIFACT_DIRS = {
    "target", "output", "__pycache__", "evidence", "vendor", "vendor-sdk",
    "captures", "dumps", "stock", "secrets", "backups",
}
DEVICE_TOP_LEVEL = {
    "devices/chips/megahunt/mh1902t/Cargo.toml",
    "devices/chips/megahunt/mh1902t/src/lib.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals/edges.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals/gpio.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals/i2c.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals/i2c/step.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals/spi.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals/pwm.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals/qspi.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals/qspi/discovery.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals/qspi/discovery/registers.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals/qspi/offline.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals/qspi/offline/window.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals/watchdog.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals/adc.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals/adc/external.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals/uart.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals/uart1.rs",
    "devices/chips/megahunt/mh1902t/src/peripherals/uart2.rs",
    "devices/chips/megahunt/mh1902t/tests/uart1.rs",
    "devices/chips/megahunt/mh1902t/tests/uart2.rs",
    "devices/chips/megahunt/mh1902t/tests/edges.rs",
    "devices/chips/megahunt/mh1902t/tests/external_adc.rs",
    "devices/chips/megahunt/mh1902t/tests/gpio.rs",
    "devices/chips/megahunt/mh1902t/tests/i2c_step.rs",
    "devices/chips/megahunt/mh1902t/tests/pwm2.rs",
    "devices/chips/megahunt/mh1902t/tests/qspi.rs",
    "devices/chips/megahunt/mh1902t/tests/discovery.rs",
    "devices/chips/megahunt/mh1902t/tests/qspi_model.rs",
    "devices/chips/megahunt/mh1902t/tests/optional.rs",
    "devices/firmware/mh1902t-bringup/src/optional.rs",
    "devices/firmware/mh1902t-bringup/src/optional_replay.rs",
    "devices/chips/megahunt/mh1902t/tests/peripherals.rs",
    "devices/chips/megahunt/mh1902t/tests/resources.rs",
    "devices/firmware/mh1902t-bringup/Cargo.lock",
    "devices/firmware/mh1902t-bringup/Cargo.toml",
    "devices/firmware/mh1902t-bringup/README.md",
    "devices/firmware/mh1902t-bringup/build.rs",
    "devices/firmware/mh1902t-bringup/check.py",
    "devices/firmware/mh1902t-bringup/check_faults.py",
    "devices/firmware/mh1902t-bringup/model.x",
    "devices/firmware/mh1902t-bringup/reference.x",
    "devices/firmware/mh1902t-bringup/uart1_replay.x",
    "devices/firmware/mh1902t-bringup/src/serial.rs",
    "devices/firmware/mh1902t-bringup/src/uart1.rs",
    "devices/firmware/mh1902t-bringup/src/uart2.rs",
    "devices/firmware/mh1902t-bringup/src/uart2_replay.rs",
    "devices/firmware/mh1902t-bringup/src/uart1_replay.rs",
    "devices/firmware/mh1902t-bringup/src/lib.rs",
    "devices/firmware/mh1902t-bringup/src/reference.rs",
    "devices/firmware/mh1902t-bringup/src/reference.s",
    "devices/firmware/mh1902t-bringup/src/replay.rs",
    "devices/firmware/mh1902t-bringup/src/replay_main.rs",
    "devices/firmware/mh1902t-bringup/src/main.rs",
    "devices/firmware/mh1902t-bringup/src/reset.s",
    "devices/firmware/mh1902t-bringup/freertos/FreeRTOSConfig.h",
    "devices/firmware/mh1902t-bringup/freertos/heartbeat.c",
    "devices/firmware/mh1902t-bringup/freertos/freestanding/stdlib.h",
    "devices/firmware/mh1902t-bringup/freertos/freestanding/string.h",
    "devices/chips/freqchip/fr802x/common/src/radio/central_exchange_tests.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/connection.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/connection/central.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/hardware/central_probe.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/hardware/central_probe/exchange.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/hardware/central_probe/link.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/hardware/passive_probe.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/hardware/receiver.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/initiator.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/scanner.rs",
    "devices/chips/freqchip/fr802x/common/tests/direct_initiation.rs",
    "devices/chips/freqchip/fr802x/common/tests/passive_scan.rs",
    "devices/runtimes/cortex-m/compact_memory.s",
    "devices/scripts/ble_peripheral.swift",
    "devices/.gitignore", "devices/Cargo.toml", "devices/Cargo.lock", "devices/README.md",
    "devices/scripts/ble_connect.swift", "devices/scripts/ble_sdk_compat.swift", "devices/scripts/ble_mic1.swift",
    "devices/scripts/ble_ota.swift", "devices/scripts/ble_m4.swift", "devices/scripts/ble_wearable_guest.swift",
    "devices/scripts/ble_wearable_secure.swift",
    "devices/scripts/bench_logs.py", "devices/scripts/bench_stage2.py", "devices/scripts/bench_workflow.py",
    "devices/scripts/ble_peripheral.swift", "devices/scripts/check_fr8029dp_ble.py",
    "devices/scripts/check_fr8029dp_power.py",
    "devices/boards/fr8029d-evb/Cargo.toml", "devices/boards/fr8029d-evb/src/lib.rs",
    "devices/chips/freqchip/fr802x/common/Cargo.toml",
    "devices/chips/freqchip/fr802x/common/src/battery.rs",
    "devices/chips/freqchip/fr802x/common/src/battery/conversion.rs",
    "devices/chips/freqchip/fr802x/common/src/boot_handoff.s",
    "devices/chips/freqchip/fr802x/common/src/boot_power.rs",
    "devices/chips/freqchip/fr802x/common/src/boot_watchdog.rs",
    "devices/chips/freqchip/fr802x/common/src/factory_trim.rs",
    "devices/chips/freqchip/fr802x/common/src/gpio.rs",
    "devices/chips/freqchip/fr802x/common/src/i2c.rs",
    "devices/chips/freqchip/fr802x/common/src/i2c/engine.rs",
    "devices/chips/freqchip/fr802x/common/src/i2c/hardware.rs",
    "devices/chips/freqchip/fr802x/common/src/i2c/register_tests.rs",
    "devices/chips/freqchip/fr802x/common/src/i2c/tests.rs",
    "devices/chips/freqchip/fr802x/common/src/lib.rs",
    "devices/chips/freqchip/fr802x/common/src/pmu.rs",
    "devices/chips/freqchip/fr802x/common/src/pwm.rs",
    "devices/chips/freqchip/fr802x/common/src/pwm/hardware.rs",
    "devices/chips/freqchip/fr802x/common/src/qspi.rs",
    "devices/chips/freqchip/fr802x/common/src/qspi/boot_protection.rs",
    "devices/chips/freqchip/fr802x/common/src/qspi/commands.s",
    "devices/chips/freqchip/fr802x/common/src/qspi/hardware.rs",
    "devices/chips/freqchip/fr802x/common/src/radio.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/cold.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/connection.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/connection/central.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/encryption.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/hardware.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/hardware/passive_probe.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/hardware/central_probe.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/hardware/central_probe/exchange.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/hardware/central_probe/link.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/hardware/peripheral.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/hardware/receiver.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/central_exchange_tests.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/initiator.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/records.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/scanner.rs",
    "devices/chips/freqchip/fr802x/common/src/radio/trim.rs",
    "devices/chips/freqchip/fr802x/common/src/saradc.rs",
    "devices/chips/freqchip/fr802x/common/src/spi.rs",
    "devices/chips/freqchip/fr802x/common/src/spi/engine.rs",
    "devices/chips/freqchip/fr802x/common/src/spi/hardware.rs",
    "devices/chips/freqchip/fr802x/common/src/spi/tests.rs",
    "devices/chips/freqchip/fr802x/common/src/timer0.rs",
    "devices/chips/freqchip/fr802x/common/src/touchkey.rs",
    "devices/chips/freqchip/fr802x/common/src/trng.rs",
    "devices/chips/freqchip/fr802x/common/tests/radio_start.rs",
    "devices/chips/freqchip/fr802x/common/tests/passive_scan.rs",
    "devices/chips/freqchip/fr802x/common/tests/direct_initiation.rs",
    "devices/chips/freqchip/fr802x/fr8026d/Cargo.toml",
    "devices/chips/freqchip/fr802x/fr8026d/src/flash.rs",
    "devices/chips/freqchip/fr802x/fr8026d/src/flash/stig.s",
    "devices/chips/freqchip/fr802x/fr8026d/src/flash/xip.rs",
    "devices/chips/freqchip/fr802x/fr8026d/src/gpio.rs",
    "devices/chips/freqchip/fr802x/fr8026d/src/lib.rs",
    "devices/chips/freqchip/fr802x/fr8026d/src/pc1_adc.rs",
    "devices/chips/freqchip/fr802x/fr8026d/src/pmu_pins.rs",
    "devices/chips/freqchip/fr802x/fr8026d/src/pwm.rs",
    "devices/chips/freqchip/fr802x/fr8026d/src/qspi.rs",
    "devices/chips/freqchip/fr802x/fr8026d/src/qspi/boot.rs",
    "devices/chips/freqchip/fr802x/fr8026d/src/qspi/hardware.rs",
    "devices/chips/freqchip/fr802x/fr8026d/src/qspi/journal.rs",
    "devices/chips/freqchip/fr802x/fr8026d/src/qspi/ota.rs",
    "devices/chips/freqchip/fr802x/fr8026d/src/radio.rs",
    "devices/chips/freqchip/fr802x/fr8026d/src/radio/hardware.rs",
    "devices/chips/freqchip/fr802x/fr8026d/src/radio/otp.rs",
    "devices/chips/freqchip/fr802x/fr8026d/src/touchkey.rs",
    "devices/chips/freqchip/fr802x/fr8026d/tests/analog.rs",
    "devices/chips/freqchip/fr802x/fr8026d/tests/ota.rs",
    "devices/chips/freqchip/fr802x/fr8026d/tests/pmu_pins.rs",
    "devices/chips/freqchip/fr802x/fr8026d/tests/qspi.rs",
    "devices/chips/freqchip/fr802x/fr8026d/tests/radio.rs",
    "devices/chips/freqchip/fr802x/fr8029d/Cargo.toml",
    "devices/chips/freqchip/fr802x/fr8029d/src/i2c.rs",
    "devices/chips/freqchip/fr802x/fr8029d/src/lib.rs",
    "devices/chips/freqchip/fr802x/fr8029d/src/radio.rs",
    "devices/chips/freqchip/fr802x/fr8029d/src/radio/cold.rs",
    "devices/chips/freqchip/fr802x/fr8029d/src/boot_watchdog.rs",
    "devices/chips/freqchip/fr802x/fr8029d/src/qspi.rs",
    "devices/chips/freqchip/fr802x/fr8029d/src/qspi/boot_protection.rs",
    "devices/chips/freqchip/fr802x/fr8029d/src/qspi/commands.s",
    "devices/chips/freqchip/fr802x/fr8029d/src/qspi/hardware.rs",
    "devices/chips/freqchip/fr802x/fr8029d/src/radio/encryption.rs",
    "devices/chips/freqchip/fr802x/fr8029d/src/radio/hardware.rs",
    "devices/chips/freqchip/fr802x/fr8029d/src/radio/records.rs",
    "devices/chips/freqchip/fr802x/fr8029d/src/radio/trim.rs",
    "devices/chips/freqchip/fr802x/fr8029d/src/saradc.rs",
    "devices/chips/freqchip/fr802x/fr8029dp/Cargo.toml",
    "devices/chips/freqchip/fr802x/fr8029dp/src/lib.rs",
    "devices/chips/freqchip/fr802x/fr8029dp/src/board_resources.rs",
    "devices/chips/freqchip/fr802x/fr8029dp/src/spi0_panel.rs",
    "devices/chips/freqchip/fr802x/fr8029dp/src/gpio_output.rs",
    "devices/chips/freqchip/fr802x/fr8029dp/src/pwm_backlight.rs",
    "devices/chips/freqchip/fr802x/fr8029dp/src/radio.rs",
    "devices/chips/freqchip/fr802x/fr8029dp/src/radio/hardware.rs",
    "devices/chips/freqchip/fr802x/fr8029dp/src/radio/tests.rs",
    "devices/chips/freqchip/fr802x/fr8029dp/src/psram.rs",
    "devices/chips/freqchip/fr802x/fr8029dp/src/psram/qspi1.rs",
    "devices/chips/freqchip/fr802x/fr8029dp/tests/board_resources.rs",
    "devices/chips/freqchip/fr802x/fr8029dp/tests/psram.rs",
    "devices/runtimes/cortex-m/compact_memory.s",
    "devices/runtimes/Cargo.toml", "devices/runtimes/Cargo.lock",
    "devices/runtimes/mh1902t-rt/Cargo.toml", "devices/runtimes/mh1902t-rt/src/lib.rs",
    "devices/runtimes/mh1902t-rt/sections.x", "devices/runtimes/mh1902t-rt/README.md",
    "devices/runtimes/freertos-runtime/Cargo.toml", "devices/runtimes/freertos-runtime/README.md",
    "devices/runtimes/freertos-runtime/src/lib.rs",
    "devices/runtimes/mh1902t-uart-irq/Cargo.toml", "devices/runtimes/mh1902t-uart-irq/README.md",
    "devices/runtimes/mh1902t-uart-irq/src/lib.rs",
    "devices/runtimes/freertos/Cargo.toml", "devices/runtimes/freertos/README.md",
    "devices/runtimes/freertos/src/lib.rs", "devices/runtimes/freertos/src/verify.rs",
    "devices/runtimes/freertos/moteframe_freertos.h", "devices/runtimes/freertos/verify.rs",
    "devices/docs/superpowers/specs/2026-11-26-fr8029d-sdk-ble-parity.md",
    "devices/docs/superpowers/plans/2026-11-25-fr8029d-event-driven-runtime.md",
}
DEVICE_SOURCE_SUFFIXES = {
    ".rs", ".toml", ".lock", ".s", ".py", ".c", ".h", ".md", ".json", ".tcl",
    ".x", ".cfg", ".mjs", ".html", ".txt", ".css", ".ld", ".js", ".sh",
}
DEVICE_BUILD_DIRS = {"devices/target", "devices/runtimes/target", "devices/firmware/mh1902t-bringup/target"} | {f"devices/firmware/{name}/target" for name in DEVICE_FIRMWARE}


def contained(path, root):
    """Resolve paths before testing containment, including symlink escapes."""
    try:
        path.resolve().relative_to(root.resolve())
        return True
    except ValueError:
        return False


def allowed_device_source(relative):
    if relative in DEVICE_TOP_LEVEL:
        return True
    path = Path(relative)
    parts = path.parts
    if len(parts) < 4 or parts[0] != "devices":
        return False
    if any(part.startswith(".") or part.lower() in DEVICE_ARTIFACT_DIRS for part in parts):
        return False
    section, package = parts[1:3]
    allowed_package = (
        (section == "crates" and package in SHARED_DEVICE_CRATES)
        or (section == "firmware" and package in DEVICE_FIRMWARE)
    )
    return allowed_package and (
        path.suffix.lower() in DEVICE_SOURCE_SUFFIXES or path.name in {"LICENSE", "NOTICE", "COPYING"}
    )


def allowed(relative):
    if relative in ROOT_FILES or relative in SCRIPTS or relative in REVIEWED_HANDBOOKS or allowed_device_source(relative):
        return True
    path = Path(relative)
    parts = path.parts
    if len(parts) < 3 or parts[0] != "crates" or parts[1] not in RUST_FILES:
        return False
    tail = Path(*parts[2:]).as_posix()
    return tail in RUST_FILES[parts[1]] | PACKAGE_DOCS.get(parts[1], set()) | {"Cargo.toml", "README.md", "LICENSE", "NOTICE"}


def registered_project_worktrees(root):
    """Only live linked checkouts of this repository can own a .worktree child."""
    container = root / ".worktree"
    if container.is_symlink() or not container.is_dir():
        return set()

    def git_path(*args):
        result = subprocess.run(
            ["git", "--git-dir", str(root / ".git"), "rev-parse", *args],
            cwd=root, capture_output=True, check=False,
        )
        if result.returncode == 0:
            return Path(os.fsdecode(result.stdout.removesuffix(b"\n")))
        return None

    registry = git_path("--path-format=absolute", "--git-path", "worktrees")
    if registry is None or not registry.is_dir():
        return set()
    confirmed = set()
    for path in container.iterdir():
        if path.is_symlink() or not path.is_dir():
            continue
        marker = path / ".git"
        if marker.is_symlink() or not marker.is_file():
            continue
        admin = git_path("--resolve-git-dir", str(marker))
        if admin is None or admin.parent != registry:
            continue
        # Git's reverse pointer may be relative to the worktree admin directory.
        try:
            backlink = (admin / "gitdir").read_bytes().removesuffix(b"\n")
        except OSError:
            continue
        if (admin / os.fsdecode(backlink)).resolve() == marker:
            confirmed.add(path)
    return confirmed


def validate_files(root):
    """Return violations without reading outside root or following symlinks."""
    root = root.resolve()
    errors = []
    worktrees = registered_project_worktrees(root)
    for directory, directories, files in os.walk(root, followlinks=False):
        base = Path(directory)
        for name in list(directories):
            path = base / name
            if path.is_symlink():
                errors.append("symlink: " + path.relative_to(root).as_posix())
                directories.remove(name)
            elif name == "__pycache__" or (base == root and name in {".git", "target", ".superpowers"}):
                directories.remove(name)
            elif path in worktrees:
                directories.remove(name)
            elif path.relative_to(root).as_posix() in (
                {"examples/ui-low-memory/target", "examples/device-foundation/target",
                 "examples/external-services/target", "examples/external-mh1902t/target"} | DEVICE_BUILD_DIRS
            ):
                directories.remove(name)
        for name in files:
            path = base / name
            relative = path.relative_to(root).as_posix()
            if path.is_symlink():
                errors.append("symlink: " + relative)
                continue
            if relative == ".git":  # Root Git worktree pointer; never a distribution input.
                continue
            if name == ".DS_Store" or path.suffix == ".pyc":
                continue
            if allowed_device_source(relative):
                continue
            if relative in REVIEWED_HANDBOOKS:
                if hashlib.sha256(path.read_bytes()).hexdigest() != REVIEWED_HANDBOOKS[relative]:
                    errors.append("handbook SHA-256 mismatch: " + relative)
            elif path.suffix.lower() in BINARY_SUFFIXES:
                errors.append("binary/resource: " + relative)
            elif not allowed(relative):
                errors.append("outside portable scope: " + relative)
            if path.suffix == ".rs":
                text = path.read_text()
                if re.search(r"syd881|sydtek|wattch|jlinkarm", text, re.I):
                    errors.append("private/platform identifier: " + relative)
                if re.search(r"include_(?:bytes|str)!", text):
                    errors.append("embedded resource: " + relative)
                # Only reviewed target binaries may instantiate the startup assembly.
                # Standalone QEMU probes also use semihosting and the NVIC.
                startup = (relative == "examples/external-mh1902t/src/standalone.rs"
                           and hashlib.sha256(path.read_bytes()).hexdigest()
                           == "5973acf897a26ab16574902348db6092a982b1dc7e2446e2c960f3e4362c3c09")
                digest = ARM_PROBES.get(relative)
                probe = digest is not None and hashlib.sha256(path.read_bytes()).hexdigest() == digest
                assembly = re.search(r"\b(?:global_|naked_)?asm\s*!", text)
                unsafe = re.search(r"\bunsafe\s+(?:\{|impl\b|extern\b|fn\b)", text)
                if not probe and ((assembly and not startup) or (unsafe and relative != "scripts/probes/ffi.rs")):
                    errors.append("unsafe/platform code: " + relative)
    return errors


def validate_tracked(paths):
    """Forced Git additions must not bypass ignored-artifact exclusions."""
    return ["unreviewed tracked file: " + path for path in paths if not allowed(path)]


def validate_metadata(metadata, root):
    """Validate full resolution as well as declared dependencies and source targets."""
    errors = []
    if Path(metadata["workspace_root"]).resolve() != root.resolve():
        errors.append("workspace root is not standalone")
    packages = metadata["packages"]
    members = set(metadata["workspace_members"])
    selected = [p for p in packages if p["id"] in members]
    if {p["name"] for p in selected} != PACKAGES:
        errors.append("workspace members exceed or omit portable scope")
    ids = {p["id"] for p in packages}
    graph = metadata.get("resolve")
    if graph is None:
        errors.append("full resolved graph is required")
    else:
        nodes = graph["nodes"]
        if {node["id"] for node in nodes} != ids or not members <= ids:
            errors.append("resolved graph does not cover all packages and workspace members")
        if any(dep not in ids for node in nodes for dep in node["dependencies"]):
            errors.append("resolved graph references unknown packages")
    for package in packages:
        if package["id"] not in members:
            if package["name"] not in RESOLVED_UPSTREAM or package.get("source") != REGISTRY:
                errors.append("unapproved resolved dependency or external path patch: " + package["name"])
    for package in selected:
        name = package["name"]
        manifest = Path(package["manifest_path"])
        if not contained(manifest, root):
            errors.append("manifest outside standalone tree: " + name)
        elif manifest.resolve() != (root / "crates" / name / "Cargo.toml").resolve():
            errors.append("manifest is not at the reviewed crate path: " + name)
        if package.get("source") is not None:
            errors.append("workspace package is not a local source: " + name)
        for target in package.get("targets", []):
            source = Path(target["src_path"])
            reviewed = {root / "crates" / name / relative for relative in RUST_FILES.get(name, set())}
            if not contained(source, root) or source not in reviewed or source.resolve() not in {p.resolve() for p in reviewed}:
                errors.append("unreviewed target source: " + name)
        if package.get("license") != "Apache-2.0":
            errors.append("unexpected first-party license: " + name)
        for dependency in package["dependencies"]:
            dep = dependency["name"]
            path = dependency.get("path")
            if path is not None:
                expected = root / "crates" / dep
                if dep not in PACKAGES or not contained(Path(path), root) or Path(path).resolve() != expected.resolve():
                    errors.append("escaping dependency or unexpected internal path: " + dep)
            elif dep not in UPSTREAM or dependency.get("source") != REGISTRY:
                errors.append("unapproved external dependency: " + dep)
    return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    root = args.root.resolve()
    errors = validate_files(root)
    tracked = subprocess.run(["git", "ls-files", "--cached", "-z"], cwd=root,
                             capture_output=True, text=True, check=False)
    if tracked.returncode:
        errors.append("Git tracked-file check failed: " + tracked.stderr.strip())
    else:
        errors.extend(validate_tracked([path for path in tracked.stdout.split("\0") if path]))
    result = subprocess.run(
        ["cargo", "metadata", "--offline", "--locked", "--format-version", "1"],
        cwd=root, capture_output=True, text=True, check=False,
    )
    if result.returncode:
        errors.append("Cargo metadata failed: " + result.stderr.strip())
    else:
        errors.extend(validate_metadata(json.loads(result.stdout), root))
    if errors:
        for error in errors:
            print(error, file=sys.stderr)
        return 1
    print("Portable dependency boundary and device source policy passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
