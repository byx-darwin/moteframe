"""Behavioral regressions for the portable-source publication boundary."""
import ast
from collections import Counter
from pathlib import Path
import importlib.util
import os
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).parents[1] / "check_boundary.py"
SPEC = importlib.util.spec_from_file_location("boundary", SCRIPT) if SCRIPT.exists() else None
BOUNDARY = importlib.util.module_from_spec(SPEC) if SPEC is not None else None
if SPEC is not None:
    SPEC.loader.exec_module(BOUNDARY)


class BoundaryTests(unittest.TestCase):
    def setUp(self):
        if BOUNDARY is None:
            self.fail("portable-source boundary validator is not implemented")
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.write("Cargo.toml", "[workspace]\n")
        self.write("README.md", "# MoteFrame\n")
        self.write("crates/moteframe-core/src/lib.rs", "#![no_std]\n#![forbid(unsafe_code)]\n")

    def write(self, relative, text):
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def metadata(self):
        packages = []
        for name in sorted(BOUNDARY.PACKAGES):
            packages.append({
                "id": name,
                "name": name,
                "manifest_path": str(self.root / "crates" / name / "Cargo.toml"),
                "dependencies": [],
                "license": "Apache-2.0",
                "source": None,
                "targets": [{"kind": ["lib"], "src_path": str(self.root / "crates" / name / "src/lib.rs")}],
            })
        return {"workspace_root": str(self.root), "workspace_members": [p["id"] for p in packages], "packages": packages,
                "resolve": {"nodes": [{"id": p["id"], "dependencies": []} for p in packages]}}

    def add_registry_package(self, metadata):
        package = {"id": "registry-hal", "name": "embedded-hal", "source": BOUNDARY.REGISTRY,
                   "manifest_path": str(self.root.parent / "registry/embedded-hal/Cargo.toml")}
        metadata["packages"].append(package)
        metadata["resolve"]["nodes"].append({"id": package["id"], "dependencies": []})
        return package

    def test_boundary_test_methods_are_not_shadowed(self):
        tree = ast.parse(Path(__file__).read_text())
        for node in ast.walk(tree):
            if isinstance(node, ast.ClassDef):
                names = [member.name for member in node.body
                         if isinstance(member, (ast.FunctionDef, ast.AsyncFunctionDef))
                         and member.name.startswith("test_")]
                duplicates = sorted(name for name, count in Counter(names).items() if count > 1)
                with self.subTest(test_class=node.name):
                    self.assertEqual(duplicates, [])

    def test_only_reviewed_embedded_guides_and_plan_can_ship(self):
        skills = (
            "architecture", "module-manager", "port-contract", "sdk-adapter",
            "no-std", "peripheral-drivers", "board-bringup", "verification",
            "ble-protocol", "flash-storage", "ota-recovery", "display-input",
            "bench-workflow", "log-analysis", "schematic-reader", "spec-reader", "datasheet-extractor", "circuit-check",
        )
        approved = [f".agents/skills/embedded-{name}/SKILL.md" for name in skills]
        approved.extend(["docs/plans/2026-12-08-embedded-rust-skills.md", "embedded-skills.lock.json",
                         "scripts/check_skills.py", "scripts/tests/test_skills.py",
                         "scripts/skill_distribution.py", "scripts/skill_host_probe.py",
                         "scripts/skill_package.py", "scripts/skill_export.py", "scripts/tests/test_skill_package.py",
                         "scripts/tests/test_skill_distribution.py", "docs/skill-distribution.md"])
        approved.extend(f"docs/standards/{name}.md" for name in (
            "README", "rust-coding", "runtime-safety", "module-design", "hal-contract", "downstream", "verification", "history"
        ))
        approved.extend([
            "examples/external-mh1902t/Cargo.toml", "examples/external-mh1902t/Cargo.lock",
            "examples/external-mh1902t/src/standalone.rs", "examples/external-mh1902t/build.rs",
            "scripts/probes/migration-runtime.json", "scripts/probes/migration-build.json",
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
            "scripts/probes/uart-irq/peripherals.rs", "scripts/probes/uart-irq/nor.rs",
            "scripts/probes/uart-irq/Cargo.lock", "scripts/probes/uart-irq/build.rs", "scripts/probes/uart-irq/main.rs",
            "scripts/probes/freertos-task/Cargo.lock", "scripts/probes/freertos-task/build.rs",
            "scripts/probes/freertos-task/main.rs", "scripts/probes/freertos-task/policy.c",
            "scripts/probes/freertos-task/FreeRTOSConfig.h",
            "examples/external-mh1902t/src/lib.rs", "examples/external-mh1902t/README.md",
            "scripts/migration_baseline.py", "scripts/probes/migration-baseline.json", "scripts/tests/test_migration.py",
            "examples/external-services/Cargo.toml", "examples/external-services/Cargo.lock",
            "examples/external-services/src/main.rs", "scripts/guide_cases.py", "scripts/check_product.py",
            "scripts/acceptance.py", "scripts/sdk_probe.py", "scripts/tests/test_acceptance.py",
            "scripts/probes/ffi.c", "scripts/probes/ffi.rs", "scripts/probes/power-example.json",
            "scripts/arm_image.py", "scripts/python_cases.py", "scripts/tests/test_maintenance.py",
            "scripts/ci_cases.py", "scripts/doctor.py", "scripts/ci_details.py", "scripts/tests/test_verification.py",
            "scripts/device_profiles.py", "scripts/profile_checks.py", "scripts/acceptance_report.py", "scripts/tests/test_profiles.py", "scripts/probes/profile-tests.json",
            "scripts/device_evidence.py", "scripts/probes/flash-evidence.tcl", "scripts/delivery.py", "scripts/profile_budget.py", "scripts/tests/test_delivery.py",
            "scripts/contract_review.py", "scripts/tests/test_contract_review.py",
            "scripts/tests/test_agent_gates.py", "scripts/probes/sdk-example.json",
            "scripts/probes/replay-example.json",
        ])
        for path in approved:
            self.write(path, "guide")
        self.assertEqual(BOUNDARY.validate_files(self.root), [])
        self.assertEqual(BOUNDARY.validate_tracked(approved), [])

        rejected = [
            ".agents/skills/embedded-spec-reader/product.xlsx",
            ".agents/skills/embedded-spec-reader/spec.json",
            ".agents/skills/embedded-spec-reader/review.json",
            ".agents/skills/embedded-schematic-reader/board.pdf",
            ".agents/skills/embedded-datasheet-extractor/chip.json",
            ".agents/skills/embedded-circuit-check/netlist.json",
            ".agents/skills/embedded-no-std/dump.bin",
            ".agents/skills/embedded-no-std/private.md",
            ".agents/skills/embedded-unreviewed/SKILL.md", ".agents/skills.lock",
            "scripts/skill_distribution.local.py", "scripts/skill_host_probe.local.py",
            "scripts/skill_package.local.py", "scripts/skill_export.local.py", "scripts/tests/test_skill_package.local.py",
            ".agents/moteframe/manifest.json", ".agents/skills.zip",
            "scripts/tests/test_skill_distribution.local.py", "docs/skill-distribution.local.md",
            "scripts/device_profiles.local.py", "scripts/tests/test_profiles.local.py",
            "scripts/arm_image.local.py", "scripts/python_cases.local.py", "scripts/tests/test_maintenance.local.py",
            "scripts/ci_cases.local.py", "scripts/doctor.local.py", "scripts/ci_details.local.py",
            "scripts/acceptance_report.local.py", "scripts/profile_checks.local.py", "scripts/probes/profile-tests.local.json", "scripts/device_evidence.local.py", "scripts/probes/flash-private.tcl", "docs/plans/2026-12-08-private.md",
            "docs/standards/history.local.md", "docs/standards/verification.raw.md",
            "docs/standards/private.md", "scripts/probes/sdk-private.json",
            "examples/external-mh1902t/src/local.rs", "examples/external-mh1902t/build.local.rs",
            "scripts/probes/migration.hex", "scripts/probes/freertos-task/tasks.c",
            "scripts/probes/freertos-task/local.rs", "scripts/probes/freertos-task/firmware.elf",
            "scripts/probes/uart-irq/Cargo.toml", "scripts/probes/uart-irq/local.rs", "scripts/probes/uart-irq/image.elf",
            "examples/external-services/src/local.rs", "scripts/other_review.py",
            "scripts/probes/ffi-copy.rs", "scripts/probes/ffi.h", "scripts/probes/sdk-private.c",
            "embedded-skills.local.json", "scripts/probes/private-policy.json", "scripts/private_sdk.h",
            ".agents/skills/embedded-sdk-adapter/sdk.h",
        ]
        for path in rejected:
            self.write(path, "private")
        self.assertCountEqual(
            [error.split(": ", 1)[1] for error in BOUNDARY.validate_files(self.root)], rejected
        )
        self.assertCountEqual(BOUNDARY.validate_tracked(approved + rejected),
                              ["unreviewed tracked file: " + path for path in rejected])

    def test_approved_skill_cannot_link_to_another_file(self):
        path = self.root / ".agents/skills/embedded-ble-protocol/SKILL.md"
        path.parent.mkdir(parents=True)
        path.symlink_to(self.root / "README.md")
        self.assertEqual(BOUNDARY.validate_files(self.root), ["symlink: " + path.relative_to(self.root).as_posix()])

    def test_should_scan_nested_artifact_directories(self):
        for directory in ["target", ".superpowers", ".git"]:
            with self.subTest(directory=directory):
                self.write("docs/" + directory + "/private.png", "private")
                self.assertTrue(any("binary/resource" in e for e in BOUNDARY.validate_files(self.root)))

    def test_should_ignore_only_root_worktree_git_pointer_not_nested_files(self):
        self.write(".git", "gitdir: /local/vcs/metadata\n")
        self.assertEqual(BOUNDARY.validate_files(self.root), [])
        self.write("docs/.git", "private text")
        self.assertTrue(any("outside portable scope: docs/.git" in e for e in BOUNDARY.validate_files(self.root)))

    def test_only_live_registered_project_worktrees_are_excluded_from_disk_scan(self):
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}

        def git(*args):
            return subprocess.check_output(
                ["git", "-c", "core.hooksPath=/dev/null", "-c", "user.name=Test",
                 "-c", "user.email=test@example.invalid", "-c", "commit.gpgSign=false", *args],
                cwd=self.root, env=env, stderr=subprocess.PIPE,
            )

        git("init", "--quiet")
        git("commit", "--quiet", "--allow-empty", "-m", "fixture")
        nested = ".worktree/board test"
        git("worktree", "add", "--detach", nested, "HEAD")
        self.write(nested + "/dump.bin", "private run")
        self.write(".worktree/other/notes.log", "unregistered")
        (self.root / ".worktree/alias").symlink_to(self.root / nested, target_is_directory=True)
        self.assertCountEqual(BOUNDARY.validate_files(self.root), [
            "outside portable scope: .worktree/other/notes.log", "symlink: .worktree/alias",
        ])

        # A forced addition to the parent index is still a publication input.
        git("add", "-f", nested)
        tracked = os.fsdecode(git("ls-files", "--cached", "-z")).split("\0")
        self.assertIn("unreviewed tracked file: " + nested,
                      BOUNDARY.validate_tracked([path for path in tracked if path]))

        # A stale registration also requires the correct checkout's Git pointer.
        second = ".worktree/another board"
        git("worktree", "add", "--detach", second, "HEAD")
        self.write(nested + "/.git", (self.root / second / ".git").read_text())
        self.assertIn("binary/resource: " + nested + "/dump.bin",
                      BOUNDARY.validate_files(self.root))

        (self.root / nested / ".git").unlink()
        git("init", "--quiet", nested)
        self.assertIn("binary/resource: " + nested + "/dump.bin",
                      BOUNDARY.validate_files(self.root))

    def test_should_reject_symlinks_under_nested_artifact_directories(self):
        for directory in ["target", ".superpowers"]:
            with self.subTest(directory=directory):
                path = self.root / "docs" / directory
                path.mkdir(parents=True)
                (path / "private.md").symlink_to(self.root.parent / "private.md")
                self.assertTrue(any("symlink" in e for e in BOUNDARY.validate_files(self.root)))

    def test_should_require_reviewed_document_paths(self):
        self.write("docs/target/private.md", "private text")
        self.assertTrue(any("outside portable scope" in e for e in BOUNDARY.validate_files(self.root)))

    def test_should_reject_forced_tracking_of_excluded_artifacts(self):
        errors = BOUNDARY.validate_tracked(["target/private.bin", ".superpowers/private.md"])
        self.assertEqual(len(errors), 2)

    def test_should_ignore_only_the_reviewed_standalone_example_build_directory(self):
        self.write("examples/external-mh1902t/target/private.bin", "local build")
        self.assertTrue(BOUNDARY.validate_tracked(["examples/external-mh1902t/target/private.bin"]))
        self.write("examples/external-services/target/private.bin", "local build")
        self.assertTrue(BOUNDARY.validate_tracked(["examples/external-services/target/private.bin"]))
        self.write("examples/ui-low-memory/target/private.bin", "local build")
        self.assertEqual(BOUNDARY.validate_files(self.root), [])
        self.write("examples/other/target/private.bin", "unreviewed")
        self.assertTrue(BOUNDARY.validate_files(self.root))

    def test_foundation_build_exception_is_exact_and_never_allows_tracked_artifacts(self):
        self.write("examples/device-foundation/target/private.bin", "local artifact")
        self.assertEqual(BOUNDARY.validate_files(self.root), [])
        self.assertTrue(BOUNDARY.validate_tracked(["examples/device-foundation/target/private.bin"]))
        self.write("examples/device-foundation/other/private.bin", "unreviewed")
        self.assertTrue(BOUNDARY.validate_files(self.root))

    def test_should_reject_unknown_workspace_member_ids(self):
        metadata = self.metadata()
        metadata["workspace_members"].append("unreviewed")
        self.assertTrue(BOUNDARY.validate_metadata(metadata, self.root))

    def test_should_accept_only_reviewed_tracked_paths(self):
        self.assertEqual(BOUNDARY.validate_tracked(["README.md", "crates/moteframe-core/src/lib.rs"]), [])

    def test_should_allow_only_reviewed_device_crates(self):
        approved = [
            "devices/crates/ble-controller/src/lib.rs",
            "devices/crates/ble-host-trouble/Cargo.toml",
            "devices/crates/moteframe-bd1866/src/lib.rs",
            "devices/crates/moteframe-gh3026/tests/fifo.rs",
            "devices/crates/moteframe-gx112/src/lib.rs",
            "devices/crates/moteframe-sc7a20/tests/sampling.rs",
            "devices/crates/moteframe-sgm41562/Cargo.toml",
        ]
        for path in approved:
            self.write(path, "")
        self.assertEqual(BOUNDARY.validate_files(self.root), [])
        self.assertEqual(BOUNDARY.validate_tracked(approved), [])
        rejected = [
            "devices/crates/device-core/src/lib.rs",
            "devices/wattch5/crates/device-core/src/lib.rs",
            "devices/firmware/wattch5-product/Cargo.toml",
            "devices/platforms/syd881x/hal/Cargo.toml",
            "devices/drivers/display/Cargo.toml",
        ]
        self.assertEqual(len(BOUNDARY.validate_tracked(rejected)), len(rejected))

    def test_fr8029dp_public_sources_exclude_product_inputs_and_debug_dumps(self):
        approved = [
            "docs/architecture/fr8029dp-display-platform.md",
            "devices/scripts/ble_peripheral.swift",
            "devices/chips/freqchip/fr802x/fr8029dp/Cargo.toml",
            "devices/chips/freqchip/fr802x/fr8029dp/src/lib.rs",
            "devices/chips/freqchip/fr802x/fr8029dp/src/board_resources.rs",
            "devices/chips/freqchip/fr802x/fr8029dp/src/spi0_panel.rs",
            "devices/chips/freqchip/fr802x/fr8029dp/src/pwm_backlight.rs",
            "devices/chips/freqchip/fr802x/common/src/pwm/hardware.rs",
            "devices/chips/freqchip/fr802x/fr8029dp/tests/board_resources.rs",
            "devices/chips/freqchip/fr802x/common/src/spi.rs",
            "devices/chips/freqchip/fr802x/common/src/spi/engine.rs",
            "devices/chips/freqchip/fr802x/common/src/spi/hardware.rs",
            "devices/chips/freqchip/fr802x/common/src/spi/tests.rs",
            "devices/chips/freqchip/fr802x/fr8029dp/src/psram.rs",
            "devices/chips/freqchip/fr802x/fr8029dp/src/psram/qspi1.rs",
            "devices/chips/freqchip/fr802x/fr8029dp/tests/psram.rs",
            "devices/firmware/fr8029dp-bringup/src/main.rs",
        ]
        for path in approved:
            self.write(path, "public input")
        self.assertEqual(BOUNDARY.validate_files(self.root), [])

        unreviewed = [
            "docs/architecture/product-pinout.xlsx",
            "devices/chips/freqchip/fr802x/fr8029dp/src/vendor.c",
            "devices/chips/freqchip/fr802x/fr8029dp/captures/flash.bin",
            "devices/firmware/fr8029dp-bringup/captures/flash.bin",
        ]
        self.assertEqual(len(BOUNDARY.validate_tracked(unreviewed)), len(unreviewed))

    def test_runtime_workspace_is_an_exact_allowlist(self):
        base = "devices/runtimes/"
        files = ["Cargo.toml", "Cargo.lock", "mh1902t-rt/Cargo.toml", "mh1902t-rt/src/lib.rs",
                 "mh1902t-rt/sections.x", "mh1902t-rt/README.md", "freertos/Cargo.toml",
                 "freertos/src/lib.rs", "freertos/src/verify.rs", "freertos/README.md",
                 "freertos/verify.rs", "freertos/moteframe_freertos.h",
                 "freertos-runtime/Cargo.toml", "freertos-runtime/README.md", "freertos-runtime/src/lib.rs",
                 "mh1902t-uart-irq/Cargo.toml", "mh1902t-uart-irq/README.md", "mh1902t-uart-irq/src/lib.rs"]
        self.assertEqual(BOUNDARY.validate_tracked([base + path for path in files]), [])
        for path in ("target/probe.elf", "mh1902t-rt/build.rs", "mh1902t-rt/src/extra.rs",
                     "mh1902t-rt/real.ld", "other-runtime/Cargo.toml", "mh1902t-rt/target/a.bin",
                     "freertos-runtime/build.rs", "freertos-runtime/src/private.rs", "freertos-runtime/kernel/tasks.c",
                     "mh1902t-uart-irq/build.rs", "mh1902t-uart-irq/src/private.rs", "mh1902t-uart-irq/Cargo.lock",
                     "freertos/build.rs", "freertos/Cargo.lock", "freertos/src/private.rs",
                     "freertos/kernel/tasks.c", "freertos/FreeRTOSConfig.h", "freertos/target/lib.a"):
            self.assertTrue(BOUNDARY.validate_tracked([base + path]), path)

    def test_mh1902t_model_excludes_sdk_and_device_files(self):
        chip = "devices/chips/megahunt/mh1902t/"
        fw = "devices/firmware/mh1902t-bringup/"
        self.assertEqual(BOUNDARY.validate_tracked([
            chip + "src/lib.rs", chip + "src/peripherals.rs", chip + "tests/peripherals.rs",
            fw + "src/main.rs", fw + "model.x", fw + "check_faults.py", fw + "reference.x",
            fw + "src/reference.s", fw + "src/reference.rs", fw + "src/replay.rs", fw + "src/lib.rs",
            fw + "src/replay_main.rs", fw + "src/optional.rs", fw + "src/optional_replay.rs",
            fw + "src/uart1.rs", fw + "src/uart1_replay.rs", fw + "uart1_replay.x",
            fw + "src/serial.rs", fw + "src/uart2.rs", fw + "src/uart2_replay.rs",
            chip + "src/peripherals/adc/external.rs", chip + "tests/external_adc.rs",
            chip + "src/peripherals/i2c/step.rs", chip + "tests/i2c_step.rs",
            chip + "src/peripherals/qspi.rs", chip + "tests/qspi.rs",
            chip + "src/peripherals/qspi/discovery.rs", chip + "tests/discovery.rs",
            chip + "src/peripherals/qspi/discovery/registers.rs",
            chip + "src/peripherals/qspi/offline.rs", chip + "src/peripherals/qspi/offline/window.rs",
            chip + "tests/qspi_model.rs",
            chip + "tests/edges.rs", chip + "tests/gpio.rs", chip + "tests/pwm2.rs",
            chip + "tests/optional.rs", chip + "tests/uart1.rs", chip + "tests/uart2.rs",
            *(chip + "src/peripherals/" + module + ".rs" for module in ("edges", "gpio", "i2c", "spi", "pwm", "watchdog", "adc", "uart", "uart1", "uart2")),
        ]), [])
        for path in ["sdk/driver.c", "target/model.elf", "boot.bin", "chip.pdf", "private.json", "src/peripherals/i2c/private.rs", "src/peripherals/qspi/mmio.rs"]:
            for prefix in [chip, fw]:
                self.assertTrue(BOUNDARY.validate_tracked([prefix + path]))

    def test_fr8026d_offline_source_excludes_private_evidence_and_images(self):
        self.assertEqual(BOUNDARY.validate_tracked([
            "devices/chips/freqchip/fr802x/fr8026d/src/lib.rs",
            "devices/firmware/fr8026d-bringup/Cargo.toml",
        ]), [])
        for name in ["target/probe.elf", "evidence/backup.bin", "vendor/driver.c"]:
            self.assertTrue(BOUNDARY.validate_tracked(["devices/firmware/fr8026d-bringup/" + name]))

    def test_should_allow_device_source_and_reject_device_firmware_dumps(self):
        source = "devices/firmware/fr8029d-bringup/src/main.rs"
        self.write(source, 'global_asm!("wfi");\n')
        self.assertEqual(BOUNDARY.validate_files(self.root), [])
        self.assertEqual(BOUNDARY.validate_tracked([source]), [])
        dump = "devices/firmware/fr8029d-bringup/fixture.bin"
        self.write(dump, "unreviewed binary")
        self.assertIn("binary/resource: " + dump, BOUNDARY.validate_files(self.root))
        self.assertTrue(BOUNDARY.validate_tracked([dump]))
        unreviewed = [
            "devices/firmware/fr8029d-bringup/evidence/stock-readback.json",
            "devices/firmware/fr8029d-bringup/vendor/rom.txt",
            "devices/crates/device-unrelated/src/lib.rs",
        ]
        for path in unreviewed:
            self.write(path, "outside the integration scope")
        self.assertEqual(len(BOUNDARY.validate_tracked(unreviewed)), 3)
        self.assertEqual(len(BOUNDARY.validate_files(self.root)), 4)

    def test_should_exclude_only_device_cargo_build_directories(self):
        artifact = "devices/firmware/fr8029d-bringup/target/image.bin"
        self.write(artifact, "local image")
        self.assertEqual(BOUNDARY.validate_files(self.root), [])
        self.assertTrue(BOUNDARY.validate_tracked([artifact]))
        unreviewed = "devices/firmware/fr8029d-bringup/src/target/image.bin"
        self.write(unreviewed, "unreviewed image")
        self.assertIn("binary/resource: " + unreviewed, BOUNDARY.validate_files(self.root))

    def test_should_reject_resolved_external_path_patch(self):
        metadata = self.metadata()
        package = self.add_registry_package(metadata)
        package["source"] = None
        package["manifest_path"] = str(self.root.parent / "private/Cargo.toml")
        self.assertTrue(any("resolved dependency" in e for e in BOUNDARY.validate_metadata(metadata, self.root)))

    def test_should_accept_resolved_approved_registry_package(self):
        metadata = self.metadata()
        self.add_registry_package(metadata)
        self.assertEqual(BOUNDARY.validate_metadata(metadata, self.root), [])

    def test_should_reject_external_target_sources_including_build_scripts(self):
        for kind in ["lib", "test", "example", "custom-build"]:
            with self.subTest(kind=kind):
                metadata = self.metadata()
                metadata["packages"][0]["targets"] = [{"kind": [kind], "src_path": str(self.root.parent / "private.rs")}]
                self.assertTrue(any("target source" in e for e in BOUNDARY.validate_metadata(metadata, self.root)))

    def test_should_reject_unreviewed_internal_target_source(self):
        metadata = self.metadata()
        metadata["packages"][0]["targets"][0]["src_path"] = str(self.root / "crates/moteframe-core/src/private.rs")
        self.assertTrue(any("target source" in e for e in BOUNDARY.validate_metadata(metadata, self.root)))

    def test_should_require_full_resolved_graph(self):
        metadata = self.metadata()
        metadata["resolve"] = None
        self.assertTrue(any("resolved graph" in e for e in BOUNDARY.validate_metadata(metadata, self.root)))

    def test_should_reject_unknown_resolved_dependency(self):
        metadata = self.metadata()
        metadata["resolve"]["nodes"][0]["dependencies"] = ["unknown-private-package"]
        self.assertTrue(any("resolved graph" in e for e in BOUNDARY.validate_metadata(metadata, self.root)))

    def test_should_accept_portable_sources_and_ignore_local_build_artifacts(self):
        self.write("target/private-input.bin", "not distributed")
        self.assertEqual(BOUNDARY.validate_files(self.root), [])

    def test_should_reject_product_directories(self):
        self.write("boards/product/src/lib.rs", "// private board\n")
        self.assertTrue(any("outside portable scope" in e for e in BOUNDARY.validate_files(self.root)))

    def test_only_reviewed_cortex_m_assembly_is_allowed(self):
        self.write("devices/runtimes/cortex-m/compact_memory.s", ".thumb\n")
        self.assertEqual(BOUNDARY.validate_files(self.root), [])
        self.write("devices/runtimes/cortex-m/private.s", ".thumb\n")
        self.assertEqual(BOUNDARY.validate_files(self.root), [
            "outside portable scope: devices/runtimes/cortex-m/private.s",
        ])

    def test_should_reject_binary_resources_even_inside_an_allowed_directory(self):
        self.write("crates/moteframe-core/src/resource.bin", "private resource")
        self.assertTrue(any("binary/resource" in e for e in BOUNDARY.validate_files(self.root)))

    def test_wattch_handbook_exception_is_limited_to_the_reviewed_paths_and_contents(self):
        folder = "docs/protocols/wattch/"
        for book in ("command-handbook", "factory"):
            name = f"wattch-application-protocol-v0.5.4-{book}.pdf"
            path = folder + name
            with self.subTest(book=book):
                self.assertEqual(BOUNDARY.validate_tracked([path]), [])
                self.write(path, "different content at the reviewed path")
                self.assertIn("handbook SHA-256 mismatch: " + path, BOUNDARY.validate_files(self.root))
                for other in (folder + name.replace("0.5.4", "0.5.5"), "docs/" + name):
                    self.write(other, "unreviewed PDF")
                    self.assertIn("binary/resource: " + other, BOUNDARY.validate_files(self.root))
                    self.assertTrue(BOUNDARY.validate_tracked([other]))

    def test_should_reject_unreviewed_rust_modules(self):
        self.write("crates/moteframe-ui/src/product.rs", "// unreviewed module\n")
        self.assertTrue(any("outside portable scope" in e for e in BOUNDARY.validate_files(self.root)))

    def test_should_reject_source_symlinks(self):
        (self.root / "crates/moteframe-core/src/private.rs").symlink_to(self.root.parent)
        self.assertTrue(any("symlink" in e for e in BOUNDARY.validate_files(self.root)))

    def test_should_reject_directory_symlinks_without_following_them(self):
        (self.root / "leaked").symlink_to(self.root.parent, target_is_directory=True)
        self.assertTrue(any("symlink" in e for e in BOUNDARY.validate_files(self.root)))

    def test_should_reject_chip_and_product_identifiers_in_portable_rust(self):
        for name in ["SYD8810", "wattch5", "JLINKARM"]:
            with self.subTest(name=name):
                self.write("crates/moteframe-core/src/lib.rs", "// " + name)
                self.assertTrue(any("private/platform identifier" in e for e in BOUNDARY.validate_files(self.root)))

    def test_should_reject_embedded_external_resources(self):
        self.write("crates/moteframe-core/src/lib.rs", 'const X: &[u8] = include_bytes!("secret");')
        self.assertTrue(any("embedded resource" in e for e in BOUNDARY.validate_files(self.root)))

    def test_startup_assembly_is_limited_to_the_reviewed_final_binary(self):
        path = "examples/external-mh1902t/src/standalone.rs"
        code = (SCRIPT.parents[1] / path).read_text()
        self.write(path, code)
        self.assertEqual(BOUNDARY.validate_files(self.root), [])
        self.write(path, code + '\nglobal_asm!("nop");\n')
        self.assertEqual(BOUNDARY.validate_files(self.root), ["unsafe/platform code: " + path])
        self.write(path, code)
        library = "examples/external-mh1902t/src/lib.rs"
        self.write(library, code)
        self.assertEqual(BOUNDARY.validate_files(self.root), ["unsafe/platform code: " + library])

    def test_task_probe_limits_unsafe_and_assembly_to_reviewed_source(self):
        path = "scripts/probes/freertos-task/main.rs"
        code = (SCRIPT.parents[1] / path).read_text()
        self.write(path, code)
        self.assertEqual(BOUNDARY.validate_files(self.root), [])
        for changed in ('global_asm!("nop");', 'unsafe extern "C" { fn other(); }'):
            self.write(path, code + "\n" + changed)
            self.assertEqual(BOUNDARY.validate_files(self.root), ["unsafe/platform code: " + path])

    def test_uart_probe_unsafe_does_not_extend_to_build_script_or_edits(self):
        for path in ("scripts/probes/uart-irq/layout.rs", "scripts/probes/uart-irq/main.rs",
                     "scripts/probes/uart-irq/nor.rs", "scripts/probes/boot/loader.rs",
                     "scripts/probes/sram/main.rs"):
            code = (SCRIPT.parents[1] / path).read_text()
            self.write(path, code)
            self.assertEqual(BOUNDARY.validate_files(self.root), [])
            for changed in ('global_asm!("nop");', 'unsafe extern "C" { fn other(); }'):
                self.write(path, code + "\n" + changed)
                self.assertEqual(BOUNDARY.validate_files(self.root), ["unsafe/platform code: " + path])
            self.write(path, code)
        build = "scripts/probes/uart-irq/build.rs"
        self.write(build, code)
        self.assertEqual(BOUNDARY.validate_files(self.root), ["unsafe/platform code: " + build])

    def test_host_probe_exception_excludes_assembly(self):
        path = "scripts/probes/ffi.rs"
        self.write(path, 'unsafe extern "C" { fn sdk_version() -> u32; }')
        self.assertEqual(BOUNDARY.validate_files(self.root), [])
        for code in ('asm!("nop")', 'global_asm! ("nop")', 'core::arch::asm ! ("nop")'):
            self.write(path, code)
            with self.subTest(code=code):
                self.assertEqual(BOUNDARY.validate_files(self.root), ["unsafe/platform code: " + path])

    def test_should_reject_unsafe_platform_code(self):
        self.write("crates/moteframe-core/src/lib.rs", "unsafe extern \"C\" { fn rom(); }")
        self.assertTrue(any("unsafe/platform code" in e for e in BOUNDARY.validate_files(self.root)))

    def test_should_accept_only_internal_paths_and_approved_registry_dependencies(self):
        metadata = self.metadata()
        metadata["packages"][0]["dependencies"] = [
            {"name": "embedded-hal", "path": None, "source": "registry+https://github.com/rust-lang/crates.io-index"},
            {"name": "moteframe-i2c", "path": str(self.root / "crates/moteframe-i2c"), "source": None},
        ]
        self.assertEqual(BOUNDARY.validate_metadata(metadata, self.root), [])

    def test_portable_member_cannot_import_a_device(self):
        metadata = self.metadata()
        self.assertEqual(BOUNDARY.validate_metadata(metadata, self.root), [])
        metadata["packages"][0]["dependencies"].append({
            "name": "moteframe-services", "path": str(self.root / "devices/crates/moteframe-services")})
        self.assertIn("escaping dependency or unexpected internal path: moteframe-services",
                      BOUNDARY.validate_metadata(metadata, self.root))

    def test_should_reject_an_unintended_alternative_first_party_license(self):
        metadata = self.metadata()
        metadata["packages"][0]["license"] = "MIT OR Apache-2.0"
        self.assertTrue(any("first-party license" in e for e in BOUNDARY.validate_metadata(metadata, self.root)))

    def test_should_reject_dependency_path_escape(self):
        metadata = self.metadata()
        metadata["packages"][0]["dependencies"] = [{"name": "moteframe-i2c", "path": str(self.root / "../private"), "source": None}]
        self.assertTrue(any("escaping dependency" in e for e in BOUNDARY.validate_metadata(metadata, self.root)))

    def test_should_reject_unapproved_and_git_dependencies(self):
        for dependency in [
            {"name": "private-application", "path": None, "source": "registry+https://github.com/rust-lang/crates.io-index"},
            {"name": "embedded-hal", "path": None, "source": "git+https://example.invalid/repo"},
        ]:
            with self.subTest(dependency=dependency):
                metadata = self.metadata()
                metadata["packages"][0]["dependencies"] = [dependency]
                self.assertTrue(BOUNDARY.validate_metadata(metadata, self.root))


    def test_should_reject_extra_workspace_members(self):
        metadata = self.metadata()
        metadata["packages"].append({"id": "product", "name": "product", "manifest_path": str(self.root / "product/Cargo.toml"), "dependencies": []})
        metadata["workspace_members"].append("product")
        self.assertTrue(any("workspace members" in e for e in BOUNDARY.validate_metadata(metadata, self.root)))

    def test_should_reject_manifests_outside_the_standalone_tree(self):
        metadata = self.metadata()
        metadata["packages"][0]["manifest_path"] = str(self.root / "../private/Cargo.toml")
        self.assertTrue(any("manifest outside" in e for e in BOUNDARY.validate_metadata(metadata, self.root)))


if __name__ == "__main__":
    unittest.main()
