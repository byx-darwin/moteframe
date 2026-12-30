"""Negative controls for check.py. Change disposable copies only."""

import json
import os
from pathlib import Path
import shutil
import struct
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
            shutil.copytree(devices / part, self.tmp / part, ignore=shutil.ignore_patterns("target", "artifacts"))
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

    def test_uart2_feature(self):
        for manifest, package, expected in (
                (self.fw, "mh1902t-bringup", ["mh1902t-chip/uart2"]),
                (self.tmp / "chips/megahunt/mh1902t", "mh1902t-chip", [])):
            raw = subprocess.check_output(
                ["cargo", "metadata", "--no-deps", "--frozen", "--format-version", "1",
                 "--manifest-path", str(manifest / "Cargo.toml")], env=self.env, text=True)
            features, = [p["features"] for p in json.loads(raw)["packages"] if p["name"] == package]
            self.assertEqual(features.get("uart2"), expected)
            self.assertEqual(features["default"], [])
        for rtos in (False, True):
            self.build(rtos, "optional peripherals require", "offline-model,uart2")
            self.build(rtos, "standalone receiver", "sdk-reference,uart1-rx-diag,uart2")
        # The newly routed pad must not change exhaustive matches in existing
        # applications that leave UART2 disabled. Compile a disposable caller.
        with (self.fw / "src/reference.rs").open("a") as source:
            source.write("\nconst _: mh1902t_chip::Pad = mh1902t_chip::Pad::Pc10;\n")
        self.build(False, "error[E0599]", "sdk-reference,uart1")
        self.build(False, profile="sdk-reference,uart2")

    def test_uart2_vector(self):
        for rtos in (False, True):
            for features in ("", ",uart1", ",uart2", ",uart1,uart2", ",uart1-rx-hex,uart2"):
                with self.subTest(rtos=rtos, features=features):
                    image = self.build(rtos, profile="sdk-reference" + features)
                    check.check_image(image, rtos, reference=True, uart1="uart1" in features,
                                      uart2="uart2" in features, verbose=False)
                    check.reference_layout(image.read_bytes(), False)
                    symbols = check.tables(image.read_bytes())[2]
                    for sym in ("UART2_PORT", "UART2_OWNED", "Uart2Irq"):
                        self.assertEqual(sym in symbols, "uart2" in features)
        self.change("src/reference.s", ".word Uart2Irq", ".word Uart1Irq")
        for rtos in (False, True):
            wrong = self.build(rtos, profile="sdk-reference,uart1,uart2")
            with self.assertRaisesRegex(SystemExit, "IRQ 29"):
                check.check_image(wrong, rtos, reference=True, uart1=True, uart2=True)

    def uart2_matrix(self, rtos, profile, cases):
        raw = self.build(rtos, profile=profile).read_bytes()
        observed = []
        for case, code in cases:
            with self.subTest(rtos=rtos, fault=case):
                observed.append(check.run_replay(raw, code, case, uart_only=False))
        # Count completed runs, not the input list. A repeated passing case
        # must not replace another selector in this scheduler and image.
        self.assertCountEqual(observed, check.uart2_cases(check.tables(raw)[2]))
        return raw

    def test_uart2_faults(self):
        # Gate, mux, divisor and failed rollback, DLAB stuck/late, RX line,
        # overflow, TX stall/uncertainty, dirty recovery and rearm, IRQ races,
        # active receiver, initial read-to-clear status and an uncertain mask.
        cases = [(5, 18), (88, 49), (89, 49), (90, 49), (91, 49),
                 (92, 49), (93, 0), (94, 0), (95, 0), (96, 0), (97, 0),
                 (98, 51), (99, 52), (100, 0), (101, 50), (102, 0),
                 (103, 51), (104, 0), (105, 0), (106, 51), (107, 50),
                 (108, 51), (109, 49), (110, 51)]
        for rtos in (False, True):
            raw = self.uart2_matrix(rtos, "sdk-replay,uart2", cases)
            for invalid in (46, 61, 255):
                with self.assertRaisesRegex(SystemExit, "Unknown UART2 replay"):
                    check.run_replay(raw, 0, invalid, uart_only=False)
            wrong = self.build(rtos, profile="sdk-replay,i2c").read_bytes()
            for invalid in (94, 104, 255):
                with self.assertRaisesRegex(SystemExit, "Missing UART2"):
                    check.run_replay(wrong, 0, invalid, uart_only=False)

        # Shortening the quiet interval must fail even on a clean RX line.
        quiet = "self.quiet_start.load(Relaxed)) >= "
        self.change("src/serial.rs", quiet + "2", quiet + "1")
        for rtos in (False, True):
            early = self.build(rtos, profile="sdk-replay,uart2").read_bytes()
            for case, code in ((94, 0), (103, 51), (108, 51)):
                with self.assertRaisesRegex(SystemExit, f"Replay case {case}:"):
                    check.run_replay(early, code, case, uart_only=False)
        self.change("src/serial.rs", quiet + "1", quiet + "2")
        self.change("src/uart2_replay.rs", "LAG.store(31, Relaxed)", "LAG.store(1, Relaxed)")
        for rtos in (False, True):
            early = self.build(rtos, profile="sdk-replay,uart2").read_bytes()
            with self.assertRaisesRegex(SystemExit, "Replay case 93:"):
                check.run_replay(early, 0, 93, uart_only=False)

    def test_uart2_dual(self):
        combined = ",".join(("sdk-replay", "uart1", "uart2", *check.OPTIONS, *check.SERVICES))
        for rtos in (False, True):
            # Fault only one port. The other must see exactly its own bytes and IRQs.
            raw = self.uart2_matrix(rtos, "sdk-replay,uart1,uart2",
                                    [(case, 0) for case in (46, 47, 49, 94, 95, 97, 104)])
            with self.assertRaisesRegex(SystemExit, "Unknown UART2 replay"):
                check.run_replay(raw, 0, 93, uart_only=False)
            self.uart2_matrix(rtos, combined, [(11, 31), (12, 32), (14, 34), (90, 49), (91, 49)])

        # The final retained bits alone cannot establish shutdown order or count.
        second = "uart2::UART2_PORT.shutdown();"
        first = "uart1::UART1_PORT.shutdown();"
        sequence = second + '\n        #[cfg(feature = "uart1")]\n        ' + first
        for changed in (first + "\n        " + second, sequence + "\n        " + first):
            self.change("src/reference.rs", sequence, changed)
            for rtos in (False, True):
                wrong = self.build(rtos, profile=combined).read_bytes()
                with self.assertRaisesRegex(SystemExit, "Replay case 11:"):
                    check.run_replay(wrong, 31, 11, uart_only=False)
            self.change("src/reference.rs", changed, sequence)

    def test_uart1_feature(self):
        metadata = subprocess.check_output(
            ["cargo", "metadata", "--no-deps", "--frozen", "--format-version", "1",
             "--manifest-path", str(self.fw / "Cargo.toml")], env=self.env, text=True)
        features = json.loads(metadata)["packages"][0]["features"]
        self.assertEqual(features.get("uart1"), ["mh1902t-chip/uart1"])
        self.assertEqual(features.get("uart1-rx-hex"), ["uart1"])
        self.assertEqual(features.get("uart1-rx-diag"), ["uart1-rx-hex"])
        self.assertNotIn("uart1-rx-diag", features["default"])
        self.assertNotIn("uart1-rx-hex", features["default"])
        self.assertNotIn("uart1", features["default"])
        for rtos in (False, True):
            self.build(rtos, "optional peripherals require", "offline-model,uart1")
            self.build(rtos, "optional peripherals require", "offline-model,uart1-rx-hex")
            self.build(rtos, "optional peripherals require", "offline-model,uart1-rx-diag")
            self.build(rtos, "standalone receiver", "sdk-reference,uart1-rx-diag,watchdog")

    def test_uart1_vector(self):
        for rtos in (False, True):
            enabled = self.build(rtos, profile="sdk-reference,uart1")
            symbols = check.tables(enabled.read_bytes())[2]
            self.assertIn("Uart1Irq", symbols, "UART1 not linked")
            self.assertIn("UART1_PORT", symbols)
            self.assertNotIn("UART1_MONITOR_STOP", symbols)
            disabled = self.build(rtos, profile="sdk-reference")
            symbols = check.tables(disabled.read_bytes())[2]
            self.assertNotIn("Uart1Irq", symbols)
            self.assertNotIn("UART1_PORT", symbols)

        self.change("src/reference.s", ".word Uart1Irq", ".word Unexpected")
        for rtos in (False, True):
            wrong = self.build(rtos, profile="sdk-reference,uart1")
            with self.assertRaisesRegex(SystemExit, "IRQ 6"):
                check.check_image(wrong, rtos, reference=True, uart1=True)

    def test_uart1_overlay(self):
        for rtos in (False, True):
            linked = self.build(rtos, profile="sdk-reference,uart1").read_bytes()
            check.reference_layout(linked, False)
            replay = self.build(rtos, profile="sdk-replay,uart1").read_bytes()
            check.reference_layout(replay, True)
            entry = struct.unpack_from("<I", replay, 28)[0]
            stride, count = struct.unpack_from("<HH", replay, 42)
            offsets = [entry + i * stride for i in range(count)]
            sim, = [p for p in offsets if struct.unpack_from("<I", replay, p + 8)[0] == 0x0010_0000]
            for field, value in [(12, 0x0100_1000), (24, 7)]:
                broken = bytearray(replay)
                struct.pack_into("<I", broken, sim + field, value)
                with self.assertRaisesRegex(SystemExit, "simulator execution region"):
                    check.reference_layout(broken, True)
            with self.assertRaisesRegex(SystemExit, "Wrong reference/replay binary"):
                check.reference_layout(replay, False)

    def test_uart1_rx_hex(self):
        # Match the compact two-sector bench build without changing other profiles.
        self.env["CARGO_PROFILE_RELEASE_OPT_LEVEL"] = "z"
        sample = bytes.fromhex("00 2E 55 80 A5 FF 0D 0A 01")
        burst = bytes(range(1, 121))

        def trace(data):
            rows = [b"RX " + data[i:i+16].hex(" ").upper().encode()
                    for i in range(0, len(data), 16)]
            return b"\r\n" + b"\r\n".join(rows) + b"\r\n"

        def ledger(irqs, data=b"", *, resets=1, cause=0, extra=0, stop=0, residue=0):
            # Independently expect GPIO input on PD5, IRQ6 RX only and zero THR writes.
            live = not stop
            return (resets, irqs, 5 if live else 0, 64 if live else 0, 0xffff_f4ff, 2,
                    len(data) + extra, len(data), int.from_bytes(data[-4:], "big"),
                    0, 0, cause, int(resets == 2 and stop != 46), 0, residue, stop)

        gap = b"\r\n!GAP\r\n"
        stopped = b"\r\n!STOP\r\n"
        for rtos in (False, True):
            linked = self.build(rtos, profile="sdk-reference,uart1-rx-hex")
            check.check_image(linked, rtos, reference=True, uart1=True, verbose=False)
            check.reference_layout(linked.read_bytes(), False)
            self.assertIn("UART1_MONITOR_STOP", check.tables(linked.read_bytes())[2])
            raw = self.build(rtos, profile="sdk-replay,uart1-rx-hex").read_bytes()
            for fault, output, expected in (
                (0, b"U...", ledger(0)),
                (61, b"U" + trace(sample) + b"...", ledger(2, sample)),
                (65, b"U" + trace(sample[:2]) + b"." + trace(sample[2:]) + b"..",
                 ledger(1, sample)),
                (53, b"U" + trace(burst) + b"...", ledger(10, burst)),
                (46, b"U" + gap + b"." + trace(sample) + b"..",
                 ledger(3, sample, resets=2, cause=0x108)),
                (62, b"U" + gap + b"." + trace(sample) + b"..",
                 ledger(19, sample, resets=2, cause=0x200, extra=256)),
                (51, b"U" + gap + b"." + stopped + b"..",
                 ledger(2, resets=2, cause=0x108, stop=47, residue=1)),
                (59, b"U" + gap + stopped + b"...",
                 ledger(1, resets=2, cause=0x108, stop=46, residue=1)),
            ):
                with self.subTest(freertos=rtos, fault=fault):
                    check.run_replay(raw, 0, fault, uart_only=False, monitor=(output, expected))
            # PD5 stuck as output must block readiness before UART1 is enabled.
            check.run_replay(raw, 44, 63, uart_only=False,
                             monitor=(b"", (0, 0, 0, 0, 0xffff_ffff, *([0] * 11))))
            # UART0 lost completion after writing CR. Do not retry or echo it.
            check.run_replay(raw, 23, 64, uart_only=False, monitor=(
                b"U\r", (1, 2, 0, 0, 0xffff_f4ff, 2, 9, 2, 0x2e, 0, 0, 0, 0, 0x4000, 0, 0)))
            # A passive UART1 stays TX-isolated while IRQ29 is transmitting.
            both = self.build(rtos, profile="sdk-replay,uart1-rx-hex,uart2").read_bytes()
            check.run_replay(both, 0, 61, uart_only=False, monitor=(
                b"U" + trace(sample) + b"...", ledger(2, sample)))
            self.check_rx_diagnostics(rtos, trace(sample), ledger)

    def check_rx_diagnostics(self, rtos, sample_trace, ledger):
        linked = self.build(rtos, profile="sdk-reference,uart1-rx-diag")
        check.check_image(linked, rtos, reference=True, uart1=True, verbose=False)
        check.reference_layout(linked.read_bytes(), False)
        raw = self.build(rtos, profile="sdk-replay,uart1-rx-diag").read_bytes()
        prefix = b"U0 T0 " + (b"RT " if rtos else b"BM ") + b"U1 "
        ok = prefix + b"OK\r\n"
        empty = (0, 0, 0, 0, 0xffff_ffff, *([0] * 11))
        # Neither UART nor the scheduler is assumed working before its own marker.
        for fault, code, output in [(2, 19, b""), (64, 23, b"U0"), (41, 15, b"U0 ")]:
            check.run_replay(raw, code, fault, uart_only=False, monitor=(output, empty))
        check.run_replay(raw, 0, uart_only=False, monitor=(ok + b"...", ledger(0)))
        # Clean, transient BUSY and delayed DLAB must all reach real IRQ6
        # and reproduce the full sample. A startup banner alone is insufficient.
        sample = bytes.fromhex("00 2E 55 80 A5 FF 0D 0A 01")
        for fault in (61, 83, 84):
            check.run_replay(raw, 0, fault, uart_only=False, monitor=(
                ok + sample_trace + b"...", ledger(2, sample)))
        check.run_replay(raw, 0, 87, uart_only=False, monitor=(
            ok + b"\r\n!GAP\r\n." + sample_trace + b"..",
            ledger(3, sample, resets=2, cause=0x108)))
        check.run_replay(raw, 0, 51, uart_only=False, monitor=(
            ok + b"\r\n!GAP\r\n.\r\n!STOP\r\n..",
            ledger(2, resets=2, cause=0x108, stop=47, residue=1)))
        # A late listener sees the same error after 30 beats. Never attempt
        # a second start or replay the destructive LSR read for diagnostics.
        check.run_replay(raw, 0, 79, uart_only=False, monitor=(
            prefix + b"!LS18\r\n" + b"." * 30 + b"\r\nU1 !LS18\r\n",
            (1, 0, 0, 0, 0xffff_f7ff, 0, *([0] * 9), int.from_bytes(b"LS18", "little"))))
        # NVIC unavailable and IER masking uncertain: never report ready.
        check.run_replay(raw, 0, 80, uart_only=False, monitor=(
            prefix + b"!IRQ6*\r\n...",
            (1, 0, 5, 0, 0xffff_f4ff, 2, *([0] * 7), 0x4040, 0, int.from_bytes(b"IRQ6", "little"))))
        # A line failure followed by loss of IRQ6 on rearm must also leave
        # the independent heartbeat running with no further recovery.
        check.run_replay(raw, 0, 81, uart_only=False, monitor=(
            ok + b"\r\n!GAP\r\n\r\n!STOP\r\n...",
            (2, 1, 0, 0, 0xffff_f4ff, 2, 0, 0, 0, 0, 0, 0x108, 1, 0x4000, 0, 45)))
        # (fault, reason, reset count, PD mux, gate, retained/uncertain cleanup).
        # A masked source and three real timer beats are required even on failure.
        untouched, parked, routed = 0xffff_ffff, 0xffff_f7ff, 0xffff_f4ff
        for fault, reason, resets, mux, gate, cleanup in (
            (63, b"GPIO", 0, untouched, 0, 0),
            (66, b"BUSY", 0, parked, 2, 0),
            (67, b"FIFO", 1, parked, 0, 0),
            (68, b"LS18", 1, parked, 0, 0),
            (69, b"TEMT", 1, parked, 0, 0),
            (70, b"MUX4", 0, parked, 0, 0),
            (71, b"GATE", 0, parked, 0, 0),
            (72, b"DLAB", 1, parked, 0, 0),
            (73, b"ARM1", 1, parked, 0, 0),
            (74, b"CLKS", 0, untouched, 0, 0),
            (75, b"BANK", 1, parked, 0, 0),
            (76, b"LCR3", 1, parked, 0, 0),
            (77, b"MASK", 1, parked, 0, 0),
            (78, b"PAD5", 0, parked, 0, 0),
            (82, b"BAUD", 0, parked, 0, 0),
            (85, b"RDY1", 1, parked, 0, 0),
            (86, b"RDY1", 1, parked, 0, 0),
            (44, b"DIVR", 1, parked, 0, 0),
            (45, b"DIVR", 1, routed, 0, 0x4040),
            (54, b"IRQ6", 1, routed, 2, 0x4000),
        ):
            with self.subTest(diagnostic=True, freertos=rtos, fault=fault):
                output = prefix + b"!" + reason + (b"*" if cleanup & 64 else b"") + b"\r\n..."
                words = (resets, 0, 0, 0, mux, gate, *([0] * 7), cleanup, 0,
                         int.from_bytes(reason, "little"))
                check.run_replay(raw, 0, fault, uart_only=False, monitor=(output, words))
        # Optional RAM telemetry must not claim that a degraded boot is ready.
        services = self.build(rtos, profile=",".join(("sdk-replay", "uart1-rx-diag", *check.SERVICES)))
        check.run_replay(services.read_bytes(), 0, 68, uart_only=False, monitor=(
            prefix + b"!LS18\r\n...",
            (1, 0, 0, 0, parked, 0, *([0] * 9), int.from_bytes(b"LS18", "little"))))

    def test_uart1_faults(self):
        for rtos in (False, True):
            image = self.build(rtos, profile="sdk-replay,uart1")
            data = image.read_bytes()
            # Late UART0 failure, divider/rollback failures, line, overflow,
            # stalled TX, timeout after THR, failed/repeated recovery, IER stuck,
            # sustained traffic, failed NVIC enable, pending IRQ, nested stop,
            # spurious TX, dirty FIFO, late RX and an incoming byte during isolation.
            for fault, code in [(5, 18), (44, 44), (45, 44), (46, 0), (47, 0),
                                (48, 0), (49, 0), (50, 46), (51, 47), (52, 0),
                                (53, 0), (54, 45), (55, 0), (56, 18), (57, 0),
                                (58, 46), (59, 46), (60, 18)]:
                with self.subTest(freertos=rtos, fault=fault):
                    check.run_replay(data, code, fault, uart_only=False)

            image = self.build(rtos, profile=",".join(("sdk-replay", "uart1", *check.OPTIONS, *check.SERVICES)))
            data = image.read_bytes()
            for fault, code in [(11, 31), (12, 32), (14, 34)]:
                with self.subTest(freertos=rtos, upstream=fault):
                    check.run_replay(data, code, fault, uart_only=False)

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
