"""Negative controls for check.py. Change disposable copies only."""

import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import unittest
from unittest import mock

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
                     "crates/moteframe-services", "runtimes"):
            shutil.copytree(devices / part, self.tmp / part, ignore=shutil.ignore_patterns("target", "artifacts"))
        self.runtime = self.tmp / "runtimes/mh1902t-rt/src/lib.rs"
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

    def test_uart_irq_ownership(self):
        # Constructing an endpoint requires an explicit single-owner contract.
        self.change("src/uart1.rs", "unsafe { Port::new() }", "Port::new()")
        self.build(False, "error[E0133]", "sdk-reference,uart1")
        self.change("src/uart1.rs", "= Port::new();", "= unsafe { Port::new() };")

        item = "type Endpoint = Port<Hardware, 64, 64>;"
        unchecked = item + "\nconst _: mh1902t_uart_irq::Port<Hardware, 1, 1> = mh1902t_uart_irq::Port::new();"
        self.change("src/uart2.rs", item, unchecked)
        self.build(False, "error[E0133]", "sdk-reference,uart2")
        self.change("src/uart2.rs", unchecked, item)

        # A second start must leave the first route and its live IRQ intact.
        first = "UART2_PORT.start(clock);"
        self.change("src/uart2.rs", first, first + """
    if !matches!(UART2_PORT.irq.start(&mut super::Bus, clock, 115_200),
        Err(mh1902t_uart_irq::Error::Start {
            cause: hw::uart::StartError::Running, retained: true
        })) { super::fail(49) }
""")
        for rtos in (False, True):
            raw = self.build(rtos, profile="sdk-replay,uart1,uart2").read_bytes()
            check.run_replay(raw, 0, 94, uart_only=False)

        # A route stays owned across a stream gap. Only a running port may
        # report Running. The normal ledger must still match after each attempt.
        self.change("src/serial.rs", "    pub(super) fn note(", """
    fn retry(&self, expected: hw::uart::StartError) {
        let Ok(clock) = hw::Clocks::read(&mut Bus) else { fail(49) };
        if !matches!(self.irq.start(&mut Bus, clock, 115_200),
            Err(IrqError::Start { cause, retained: true }) if cause == expected) {
            fail(49)
        }
    }
    pub(super) fn note(""")
        for line, state in (("if !settling {", "RecoveryRequired"),
                            ("self.quiet_start.store(super::ticks(), Relaxed);", "RecoveryRequired"),
                            ("P::RECOVERIES.store(1, Relaxed);", "Running")):
            self.change("src/serial.rs", line, line + f" self.retry(hw::uart::StartError::{state});")
        for rtos in (False, True):
            raw = self.build(rtos, profile="sdk-replay,uart2").read_bytes()
            check.run_replay(raw, 0, 94, uart_only=False)

        end = "            96 => {"
        self.change("src/uart2_replay.rs", "            }\n" + end, """
                if !matches!(PORT.irq.counters(), Ok(c) if c.overflows == 1 && c.rejected == 0) {
                    fail(53)
                }
            }
""" + end)
        for rtos in (False, True):
            raw = self.build(rtos, profile="sdk-replay,uart2").read_bytes()
            check.run_replay(raw, 0, 95, uart_only=False)

    def test_uart_irq_vectors(self):
        original = self.runtime.read_text()
        # The vectors are supplied by the binary, never implicitly replaced by the port.
        self.change(self.runtime, ".word Uart1Irq", ".word Uart2Irq")
        for rtos in (False, True):
            wrong = self.build(rtos, profile="sdk-reference,uart1,uart2")
            with self.assertRaisesRegex(SystemExit, "IRQ 6"):
                check.check_image(wrong, rtos, reference=True, uart1=True, uart2=True)
        self.runtime.write_text(original)
        # Interrupt a claimed port before enable readback. Terminal shutdown
        # masks IRQ29, marks incomplete retention and never borrows the UART
        # again (IER remains 5). Compare all words, including the stop order.
        hook = "(101, _) | (107, 2) => PORT.irq.disable(),"
        trap = "(101, _) => fail(3), (107, 2) => PORT.irq.disable(),"
        self.change("src/uart2_replay.rs", hook, trap)
        words = (1, 0, 5, 0, 0xea8a_a5a5, 4, *([0] * 7), 0x8080, 0, 0, 0, 0, 29, 101)
        with mock.patch.object(check, "uart2_line", return_value="".join(f"{n:08x}" for n in words)):
            for rtos in (False, True):
                raw = self.build(rtos, profile="sdk-replay,uart2").read_bytes()
                check.run_replay(raw, 3, 101, uart_only=False)
        self.change("src/uart2_replay.rs", trap, hook)

        # Simulate a priority write that did not stick, even with ISER set.
        source = self.tmp / "runtimes/mh1902t-uart-irq/src/lib.rs"
        self.change(source, "priority.write_volatile(0xc0)", "priority.write_volatile(0x80)")
        # Before the stream fault can fire, fail at startup like a bad ISER
        # readback (case 101). Only the recorded selector differs.
        ledger = check.uart2_line(101, 50, False)[:-8] + f"{94:08x}"
        with mock.patch.object(check, "uart2_line", return_value=ledger):
            for rtos in (False, True):
                raw = self.build(rtos, profile="sdk-replay,uart2").read_bytes()
                check.run_replay(raw, 50, 94, uart_only=False)

    def test_uart2_feature(self):
        for manifest, package, expected in (
                (self.fw, "mh1902t-bringup", ["mh1902t-chip/uart2", "dep:mh1902t-uart-irq", "mh1902t-uart-irq/uart2"]),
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
        self.change(self.runtime, ".word Uart2Irq", ".word Uart1Irq")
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
        self.assertEqual(features.get("uart1"), ["mh1902t-chip/uart1", "dep:mh1902t-uart-irq", "mh1902t-uart-irq/uart1"])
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

        self.change(self.runtime, ".word Uart1Irq", ".word Unexpected")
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

        self.check_early_clear("sdk-replay,pwm,watchdog", ("OPTIONAL_STAGE", "DIAGNOSTIC", "CLEANUP"))

    def test_runtime_owners(self):
        self.check_early_clear("sdk-replay,uart1,uart2",
                               ("OPTIONAL_STAGE", "DIAGNOSTIC", "CLEANUP", "UART1_OWNED", "UART2_OWNED"))

    def check_early_clear(self, profile, names):
        # Poison previous-boot state, then assert it is gone before VTOR.
        # BSS initialization later in Reset must not hide an unsafe window.
        seed = "".join(f"    ldr r0, ={name}\n    str r1, [r0]\n" for name in names)
        guard = "".join(f"    ldr r0, ={name}\n    ldr r1, [r0]\n"
                        "    cmp r1, #0\n    bne Unexpected\n" for name in names)
        self.change(self.runtime, "    msr msp, r0", "    msr msp, r0\n    movs r1, #5\n" + seed)
        self.change(self.runtime, "    ldr r0, =0xe000ed08", guard + "    ldr r0, =0xe000ed08")
        for rtos in (False, True):
            with self.subTest(freertos=rtos, stale_owner=True):
                data = self.build(rtos, profile=profile).read_bytes()
                check.run_replay(data, 0, uart_only=False)

    def test_runtime_exceptions(self):
        # Check every reserved slot and scheduler owner against the actual ELF.
        for rtos in (False, True):
            image = self.build(rtos, profile="sdk-reference")
            data = image.read_bytes()
            table, = [s[4] for s in check.tables(data)[1] if s[3] == 0x01001000]
            wrong = self.tmp / "vector.elf"
            for slot in (4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15):
                with self.subTest(rtos=rtos, vector=slot):
                    corrupt = bytearray(data)
                    corrupt[table+4*slot:table+4*slot+4] = data[table+4:table+8]
                    wrong.write_bytes(corrupt)
                    with self.assertRaisesRegex(SystemExit, "Wrong vector"):
                        check.check_image(wrong, rtos, reference=True, verbose=False)
        # The official CM3 port provides these. A second provider must fail at link.
        src = self.fw / "src/reference.rs"
        old = src.read_text()
        for handler in ("Svc", "PendSv", "SysTick"):
            with self.subTest(duplicate=handler):
                src.write_text(old + f'\n#[unsafe(no_mangle)] extern "C" fn {handler}() {{}}\n')
                self.build(True, "duplicate symbol: " + handler, "sdk-reference")

    def test_exti2_vector(self):
        # Only an explicit final-bin opt-in may claim GPIOC's shared IRQ15.
        entry = 'mh1902t_rt::startup!(include_str!("reference.s"))'
        self.change("src/reference.rs", entry, entry[:-1] + ", exti2)")
        profile = "sdk-reference,uart1,uart2"
        self.build(False, "undefined symbol: Exti2Irq", profile)
        with (self.fw / "src/reference.rs").open("a") as src:
            src.write('\n#[unsafe(no_mangle)] pub extern "C" fn Exti2Irq() {}\n')
        for rtos in (False, True):
            data = self.build(rtos, profile=profile).read_bytes()
            _, sections, symbols = check.tables(data)
            table, = [s[4] for s in sections if s[3] == 0x01001000 and s[5] == 196]
            external = struct.unpack_from("<33I", data, table + 64)
            owners = {6: "Uart1Irq", 9: "Timer0", 15: "Exti2Irq", 29: "Uart2Irq"}
            self.assertEqual(len(set(external)), 5)
            for irq, actual in enumerate(external):
                self.assertEqual(actual, symbols[owners.get(irq, "Unexpected")][0] | 1, irq)

    def test_runtime_layout(self):
        # Changing just the embedded script must invalidate the final link,
        # even when Cargo reuses the same target directory and the kernel is off.
        layout = self.runtime.parents[1] / "sections.x"
        original = layout.read_bytes()
        good = self.build(False, profile="sdk-reference").read_bytes()
        layout.write_bytes(original + b'ASSERT(SIZEOF(.vectors) == 4, "changed runtime layout")\n')
        self.build(False, "changed runtime layout", "sdk-reference")
        layout.write_bytes(original)
        self.assertEqual(self.build(False, profile="sdk-reference").read_bytes(), good)
        # Exercise the packaged section assertions, independently of reference limits.
        self.change("reference.x", "__stack_top - 2048", "__stack_top - 2044")
        self.build(False, "unaligned MSP", "sdk-reference")
        self.change("reference.x", "__stack_top - 2044", "__stack_top - 2048")
        self.change(self.runtime, ".rept 19", ".rept 18")
        self.build(False, "invalid MH1902T vector count", "sdk-reference")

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
        self.change(self.runtime, "str r2, [r0], #4", "adds r0, #4")
        for rtos in (False, True):
            with self.subTest(freertos=rtos):
                check.run_replay(self.build(rtos, profile="sdk-replay").read_bytes(), 10)

    def test_wrong_timer_vector(self):
        self.change(self.runtime, ".word Timer0", ".word Unexpected")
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
        self.change("src/main.rs", '"bl model_main"', '"udf #0", "bl model_main"')
        for rtos in (False, True):
            with self.subTest(freertos=rtos):
                result = check.simulate(self.build(rtos))
                self.assertEqual(result, (1, ["FAIL HARD_FAULT"]))
                with self.assertRaisesRegex(SystemExit, "INIT_DATA_ERROR"):
                    check.require_init_rejection(result)

    def test_skipped_bss(self):
        self.change(self.runtime, "str r2, [r0], #4", "adds r0, #4")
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

    def test_kernel_bare(self):
        # A bare build must not open the checkout or invoke the C compiler.
        self.env.pop("FREERTOS_KERNEL_DIR", None)
        self.env["FREERTOS_CLANG"] = str(self.tmp / "missing-clang")
        check.check_image(self.build(False), verbose=False)
        self.build(True, "set FREERTOS_KERNEL_DIR")

    def test_kernel_environment(self):
        # A caller inside another Git worktree can export these variables.
        # Never use that worktree or index to verify the selected checkout.
        kernel = self.copy_kernel()
        for name in ("GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE",
                     "GIT_OBJECT_DIRECTORY"):
            self.env[name] = str(self.tmp / name)
        # Ambient system include paths must not supply the freestanding headers.
        (self.tmp / "stdint.h").write_text('#error "ambient header"\n')
        self.env["CPATH"] = self.env["C_INCLUDE_PATH"] = str(self.tmp)
        self.build(True)
        extra = kernel / "include/unexpected.h"
        extra.write_text("/* unexpected */\n")
        self.build(True, "dirty FreeRTOS")
        extra.unlink()
        self.build(True)

    def test_static_task_contract(self):
        config = self.fw / "freertos/FreeRTOSConfig.h"
        adapter = config.with_name("heartbeat.c")
        original, policy = config.read_text(), adapter.read_text()
        kernel = Path(self.env["FREERTOS_KERNEL_DIR"]).resolve()
        # The builder intentionally redacts Clang stderr. Independently require
        # the named diagnostic on the synthetic policy, then the actual rejection.
        def reject(reason):
            result = subprocess.run(
                [self.env.get("FREERTOS_CLANG", "clang"), "--no-default-config", "--target=thumbv7m-none-eabi",
                 "-mcpu=cortex-m3", "-mthumb", "-ffreestanding", "-std=c11", "-fsyntax-only",
                 "-I", kernel / "include", "-I", kernel / "portable/GCC/ARM_CM3", "-I", config.parent,
                 "-I", self.tmp / "runtimes/freertos", "-isystem", config.parent / "freestanding", adapter],
                capture_output=True, text=True, env=self.env, timeout=30)
            self.assertNotEqual(result.returncode, 0)
            self.assertTrue(any("error:" in line and reason in line for line in result.stderr.splitlines()), reason)
            self.build(True, "Clang failed building adapter.o")

        self.change("freertos/FreeRTOSConfig.h", "TICK_TYPE_WIDTH_32_BITS", "TICK_TYPE_WIDTH_16_BITS")
        reject("32-bit ticks required")
        config.write_text(original + "\n#define INCLUDE_vTaskDelete 1\n")
        reject("permanent static tasks required")
        config.write_text(original)
        for priority, depth, message in ((2, 256, "invalid task priority"), (1, 16, "invalid stack depth")):
            adapter.write_text(policy + f"\nMOTEFRAME_STATIC_TASK(probe, heartbeat, NULL, {priority}, {depth})\n")
            reject(message)
        adapter.write_text(policy)
        self.build(True)

    def test_kernel_owner(self):
        call = "build_kernel(binary, &root)?;"
        self.change("build.rs", call, call + "\n    " + call)
        self.build(True, "duplicate FreeRTOS kernel owner")

        # A second path package has a distinct copy of every Rust static.
        other = self.tmp / "second"
        shutil.copytree(self.tmp / "runtimes/freertos", other)
        manifest = other / "Cargo.toml"
        metadata = manifest.read_text().split("[lints]")[0].replace('version = "0.1.0"', 'version = "0.1.1"')
        manifest.write_text(metadata + "\n[workspace]\n")
        self.change("Cargo.toml", "[build-dependencies]",
                    '[build-dependencies]\nsecond = { package = "moteframe-firmware-build", path = "../../second" }')
        subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=self.fw, env=self.env, check=True,
                       capture_output=True, timeout=60)
        self.change("build.rs", call + "\n    " + call,
                    call + '\n    second::build_mh1902t(binary, &root.join("freertos/heartbeat.c"),'
                    ' second::Profile::Model)?;')
        self.build(True, "duplicate FreeRTOS kernel owner")

    def test_kernel_port(self):
        kernel = self.copy_kernel()
        # A clean index cannot prove that the actual CM3 source matches.
        port = "portable/GCC/ARM_CM3/port.c"
        subprocess.run(["git", "-C", str(kernel), "update-index", "--assume-unchanged", port],
                       env=self.env, check=True)
        source = kernel / port
        original = source.read_bytes()
        self.build(True)
        record, = (self.tmp / "target").rglob("moteframe-freertos/inputs.txt")
        receipt = record.read_text()
        port_id = subprocess.check_output(["git", "-C", str(kernel), "rev-parse", "HEAD:" + port],
                                          env=self.env, text=True).strip()
        self.assertIn(f"blob {port_id} kernel/{port}\n", receipt)
        self.assertNotIn("ARM_CM33", receipt)
        self.assertNotIn(str(self.tmp), receipt)
        shutil.copyfile(kernel / "portable/GCC/ARM_CM33_NTZ/non_secure/port.c", source)
        self.build(True, "dirty FreeRTOS input bytes")
        self.assertFalse(record.exists(), "failed build left a stale receipt")
        source.write_bytes(original)
        self.build(True)
        self.assertEqual(record.read_text(), receipt)
        marker = self.tmp / "keep"
        marker.write_bytes(b"unchanged")
        record.unlink()
        record.symlink_to(marker)
        self.build(True, "redirected FreeRTOS output")
        self.assertEqual(marker.read_bytes(), b"unchanged")

    def check_redirect(self, header):
        # A byte-identical header outside the checked tree is still redirected.
        moved = header.rename(self.tmp / header.name)
        self.build(True, "missing or redirected FreeRTOS input")
        header.symlink_to(moved)
        self.build(True, "missing or redirected FreeRTOS input")
        header.unlink()
        moved.rename(header)
        self.build(True)

    def test_kernel_redirect(self):
        kernel = self.copy_kernel()
        self.env["FREERTOS_KERNEL_DIR"] = str(kernel / "include")
        self.build(True, "FreeRTOS-Kernel V11.2.0 required")
        self.env["FREERTOS_KERNEL_DIR"] = str(kernel)
        subprocess.run(["git", "-C", str(kernel), "update-index", "--assume-unchanged",
                        "include/task.h"], env=self.env, check=True)
        self.check_redirect(kernel / "include/task.h")

    def test_kernel_version(self):
        kernel = self.copy_kernel()
        # A shallow clone may have no older commit. Substitute a different
        # object ID in its detached HEAD without modifying the source bytes.
        head = kernel / ".git/HEAD"
        original = head.read_bytes()
        tree = subprocess.check_output(["git", "-C", str(kernel), "rev-parse", "HEAD^{tree}"],
                                       env=self.env)
        head.write_bytes(tree)
        self.build(True, "FreeRTOS-Kernel V11.2.0 required")
        head.write_bytes(original)
        self.build(True)

    def test_shadow_bridge(self):
        shared = self.tmp / "runtimes/freertos/moteframe_freertos.h"
        for directory in (self.fw / "freertos", self.fw / "freertos/freestanding"):
            with self.subTest(directory=directory.name):
                local = directory / shared.name
                self.assertFalse(local.exists())
                shutil.copyfile(shared, local)
                try:
                    self.build(True, "shadowed FreeRTOS bridge")
                finally:
                    local.unlink()
        self.check_redirect(shared)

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
        # An unlisted include can use a new name. Check the compiler's actual
        # dependencies as well as the preflight checks for duplicate names.
        adapter = self.fw / "freertos/heartbeat.c"
        original = adapter.read_bytes()
        (adapter.parent / "extra.h").write_text("/* extra input */\n")
        adapter.write_bytes(b'#include "extra.h"\n' + original)
        self.build(True, "unexpected FreeRTOS compilation input")
        adapter.write_bytes(original)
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
