"""Negative controls for check.py. Change disposable copies only."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import check


class ModelFaults(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        self.tmp = root / "devices"
        devices = check.ROOT.parents[1]
        # The optional I2C path dependency inherits the outer workspace version.
        workspace = (devices.parent / "Cargo.toml").read_text()
        (root / "Cargo.toml").write_text(
            '[workspace]\nmembers = ["crates/moteframe-i2c"]\n' + workspace[workspace.index("resolver ="):])
        crate = Path("crates/moteframe-i2c")
        shutil.copytree(devices.parent / crate, root / crate, ignore=shutil.ignore_patterns("target"))
        self.fw = self.tmp / "firmware" / check.ROOT.name
        for part in ("firmware/" + check.ROOT.name, "chips/megahunt/mh1902t",
                     "crates/moteframe-services", "runtimes/freertos"):
            shutil.copytree(devices / part, self.tmp / part, ignore=shutil.ignore_patterns("target"))
        workspace = (devices / "Cargo.toml").read_text()
        (self.tmp / "Cargo.toml").write_text(
            '[workspace]\nmembers = ["chips/megahunt/mh1902t", "crates/moteframe-services"]\n' + workspace[workspace.index("resolver ="):])
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        self.env["CARGO_TARGET_DIR"] = str(self.tmp / "target")

    def change(self, path, old, new):
        file = self.fw / path
        source = file.read_text()
        self.assertEqual(source.count(old), 1, path)
        file.write_text(source.replace(old, new))

    def build(self, rtos, reject=None, profile="offline-model"):
        features = profile + (",freertos" if rtos else "")
        name = check.BINARIES[profile.split(",")[0]]
        result = subprocess.run(
            ["cargo", "build", "--manifest-path", str(self.fw / "Cargo.toml"), "--frozen",
             "--release", "--features", features, "--target", check.TARGET],
            cwd=check.ROOT, env=self.env, text=True, capture_output=True, check=False)
        if reject:
            self.assertNotEqual(result.returncode, 0, "unexpected build success")
            self.assertIn(reject, result.stderr)
            return None
        self.assertEqual(result.returncode, 0, result.stderr)
        return self.tmp / "target" / check.TARGET / "release" / name

    def test_optional_faults(self):
        # Each row checks the first failure and the independent APB ledger.
        # 11..18 include early STOP, TXERR and a late WDT mode change.
        # 19..21: WDT uncertain, stuck PWM and duplicate cleanup.
        base = [(11, 31), (12, 32), (13, 33), (14, 34), (15, 35), (16, 36),
                (17, 31), (18, 32), (19, 34), (20, 34), (21, 34)]
        # 22..30: foreign WDT, stuck PA4, SPI/I2C/ADC cleanup, PWM enable,
        # SPI init, physical CS held low and a nested fault during PWM rollback.
        # 31..34: stuck initial disable, interrupted SPI/PWM stop, nested SPI cleanup.
        extra = [(22, 34), (23, 34), (24, 34), (25, 31), (26, 35), (27, 33),
                 (28, 32), (29, 32), (30, 34), (31, 32), (32, 7), (33, 7), (34, 32)]
        minimal = [(14, 34), (16, 36), (19, 34), (20, 34), (21, 34),
                   (22, 34), (23, 34), (27, 33), (33, 7)]
        for rtos in (False, True):
            for features, cases in [(check.OPTIONS, base + extra),
                                    (("pwm", "watchdog"), minimal),
                                    ((*check.OPTIONS, *check.SERVICES), base)]:
                image = self.build(rtos, profile=",".join(("sdk-replay", *features)))
                data = image.read_bytes()
                self.assertIn("SHUTDOWNS", check.tables(data)[2])
                for fault, code in [(0, 0), *cases]:
                    with self.subTest(freertos=rtos, features=features, fault=fault):
                        check.run_replay(data, code, fault, uart_only=False)

        # Poison previous-boot state, then assert it is gone before VTOR.
        # BSS initialization later in Reset must not hide an unsafe window.
        names = ("OPTIONAL_STAGE", "DIAGNOSTIC", "CLEANUP")
        seed = "".join(f"    ldr r0, ={name}\n    str r1, [r0]\n" for name in names)
        guard = "".join(f"    ldr r0, ={name}\n    ldr r1, [r0]\n"
                        "    cmp r1, #0\n    bne Unexpected\n" for name in names)
        self.change("src/reference.s", "    msr msp, r0", "    msr msp, r0\n    movs r1, #5\n" + seed)
        self.change("src/reference.s", "    ldr r0, =0xe000ed08", guard + "    ldr r0, =0xe000ed08")
        for rtos in (False, True):
            with self.subTest(freertos=rtos, stale_owner=True):
                data = self.build(rtos, profile="sdk-replay,pwm,watchdog").read_bytes()
                check.run_replay(data, 0, uart_only=False)

    def test_reference_faults(self):
        for rtos in (False, True):
            data = self.build(rtos, profile="sdk-replay").read_bytes()
            # Clock, TX stall, missing IRQ, bad mux, RX line error.
            # Bad baud, uncertain TX, stuck EOI, one missed IRQ, stopped SysTick.
            # Startup break with a bad byte, first-sample overrun, late RX fault,
            # uncertain marker, busy first dot, bad reload, good input, two RX faults.
            for fault, expected in [(1, 12), (2, 19), (3, 20), (4, 14), (5, 18),
                                    (6, 13), (7, 23), (8, 7), (9, 20), (10, 22),
                                    (35, 0), (36, 0), (37, 18), (38, 23), (39, 19),
                                    (41, 15), (42, 0), (43, 18)]:
                with self.subTest(freertos=rtos, fault=fault):
                    check.run_replay(data, expected, fault)

    def test_reference_rtos_clock(self):
        self.change("freertos/FreeRTOSConfig.h", "configCPU_CLOCK_HZ                   mh_core_clock_hz()",
                    "configCPU_CLOCK_HZ                   50000000UL")
        check.run_replay(self.build(True, profile="sdk-replay").read_bytes(), 17)

    def test_reference_bss(self):
        self.change("src/reference.s", "str r2, [r0], #4", "adds r0, #4")
        for rtos in (False, True):
            with self.subTest(freertos=rtos):
                check.run_replay(self.build(rtos, profile="sdk-replay").read_bytes(), 10)

    def test_wrong_timer_vector(self):
        self.change("src/reference.s", ".word Timer0", ".word Unexpected")
        for rtos in (False, True):
            with self.subTest(freertos=rtos):
                image = self.build(rtos, profile="sdk-replay")
                with self.assertRaisesRegex(SystemExit, "IRQ 9"):
                    check.check_image(image, rtos, reference=True)

    def test_reference_boot_reservation(self):
        self.change("reference.x", "ORIGIN = 0x01001000", "ORIGIN = 0x01000000")
        for rtos in (False, True):
            with self.subTest(freertos=rtos):
                self.build(rtos, "invalid reference vectors", profile="sdk-reference")

    def test_msp(self):
        self.change("model.x", "__stack_top - 2048", "__stack_top - 16")
        for rtos in (False, True):
            with self.subTest(freertos=rtos):
                image = self.build(rtos)
                with self.assertRaisesRegex(SystemExit, "MSP"):
                    check.check_image(image, rtos)

    def test_task_stack(self):
        self.change("freertos/heartbeat.c", "heartbeat_stack[256]", "heartbeat_stack[128]")
        image = self.build(True)
        with self.assertRaisesRegex(SystemExit, "heartbeat_stack"):
            check.check_image(image, True)

    def test_reference_stopped(self):
        self.change("src/main.rs", "(0x4000_0000 as *mut u32).write_volatile(1)",
                    "(0x4000_0000 as *mut u32).write_volatile(0)")
        for rtos in (False, True):
            with self.subTest(freertos=rtos):
                self.assertEqual(check.simulate(self.build(rtos)), (1, ["FAIL HEARTBEAT_PERIOD"]))

    def test_rtos_clock(self):
        self.change("freertos/FreeRTOSConfig.h", "25000000UL", "50000000UL")
        self.assertEqual(check.simulate(self.build(True)), (1, ["FAIL SYSTICK_CONFIG"]))

    def test_slow_clock(self):
        self.change("src/main.rs", "write_volatile(RELOAD)", "write_volatile(2 * RELOAD + 1)")
        self.assertEqual(check.simulate(self.build(False)), (1, ["FAIL SYSTICK_CONFIG"]))

    def test_late_wake(self):
        self.change("src/main.rs", "vTaskDelay(super::PERIOD)", "vTaskDelay(2 * super::PERIOD)")
        self.assertEqual(check.simulate(self.build(True)), (1, ["FAIL HEARTBEAT_PERIOD"]))

    def test_hardfault_is_not_bad_data(self):
        self.change("src/reset.s", "bl model_main", "udf #0\n    bl model_main")
        for rtos in (False, True):
            with self.subTest(freertos=rtos):
                result = check.simulate(self.build(rtos))
                self.assertEqual(result, (1, ["FAIL HARD_FAULT"]))
                with self.assertRaisesRegex(SystemExit, "INIT_DATA_ERROR"):
                    check.require_init_rejection(result)

    def test_skipped_bss(self):
        self.change("src/reset.s", "str r2, [r0], #4", "adds r0, #4")
        for rtos in (False, True):
            with self.subTest(freertos=rtos):
                self.assertEqual(check.simulate(self.build(rtos)), (1, ["FAIL BSS_ERROR"]))

    def copy_kernel(self):
        # Never write into the supplied kernel or reuse its Git index.
        kernel = self.tmp / "kernel"
        subprocess.run(["git", "clone", "-q", "--no-local", "--no-checkout",
                        str(Path(self.env["FREERTOS_KERNEL_DIR"]).resolve(strict=True)), str(kernel)], env=self.env, check=True)
        subprocess.run(["git", "-C", str(kernel), "checkout", "-q", "--detach", "HEAD"], env=self.env, check=True)
        self.env["FREERTOS_KERNEL_DIR"] = str(kernel)
        return kernel

    def test_kernel_preserved_timestamp(self):
        header = self.copy_kernel() / "include/task.h"
        self.build(True)
        before = header.stat()
        original = header.read_bytes()
        # In-place, same-size edit. Keep the directory and file mtimes unchanged.
        self.assertIn(b"FreeRTOS", original)
        header.write_bytes(original.replace(b"FreeRTOS", b"FreeRTOX", 1))
        os.utime(header, ns=(before.st_atime_ns, before.st_mtime_ns))
        self.build(True, "dirty FreeRTOS")
        header.write_bytes(original)
        self.build(True)

    def test_shadow_headers(self):
        kernel = Path(self.env["FREERTOS_KERNEL_DIR"])
        for directory in (self.fw / "freertos", self.tmp / "runtimes/freertos",
                          self.fw / "freertos/freestanding"):
            for header in ("include/task.h", "portable/GCC/ARM_CM3/portmacro.h"):
                with self.subTest(directory=directory.relative_to(self.tmp), header=header):
                    local = directory / Path(header).name
                    self.assertFalse(local.exists())
                    # Even an identical copy must not create an unverified include path.
                    shutil.copyfile(kernel / header, local)
                    try:
                        self.build(True, "shadowed FreeRTOS header")
                    finally:
                        local.unlink()
        self.build(True)

    def test_kernel(self):
        kernel = self.copy_kernel()
        self.build(True)
        source = kernel / "tasks.c"
        original = source.read_bytes()
        source.write_bytes(original + b"\n/* altered */\n")
        self.build(True, "dirty FreeRTOS")
        source.write_bytes(original)
        extra = kernel / "include" / "unexpected.h"
        extra.write_text("/* unexpected */\n")
        self.build(True, "dirty FreeRTOS")
        extra.unlink()
        self.build(True)
        # Only the disposable clone's index differs from its clean worktree.
        subprocess.run(["git", "-C", str(kernel), "read-tree", "--empty"], env=self.env, check=True)
        self.build(True, "dirty FreeRTOS")
        subprocess.run(["git", "-C", str(kernel), "read-tree", "HEAD"], env=self.env, check=True)
        self.build(True)
        subprocess.run(["git", "-C", str(kernel), "update-index", "--assume-unchanged",
                        "include/task.h"], env=self.env, check=True)
        with (kernel / "include/task.h").open("ab") as header:
            header.write(b"\n/* hidden edit */\n")
        self.build(True, "dirty FreeRTOS input bytes")


if __name__ == "__main__":
    unittest.main()
