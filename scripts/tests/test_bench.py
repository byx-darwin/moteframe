"""Offline checks only. No board, Mac frameworks or private archive needed."""
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "devices/scripts"))
import bench_logs as logs
import bench_workflow as workflow


class Replay(unittest.TestCase):
    def setUp(self):
        self.before = [0] * 12
        self.after = [0] * 12
        self.after[5] = self.after[10] = 1
        self.mac = ("PROBE_TX op=5 bytes=20 expect=ack\n" * 7 +
                    "PROBE_TX op=5 bytes=12 expect=drain\n" +
                    "PROBE_TX op=6 bytes=20 expect=ack\n" * 7 +
                    "PROBE_TX op=6 bytes=12 expect=deny\n"
                    "PROBE_INCONCLUSIVE domain=CBInternalErrorDomain code=13\n")

    def test_mac_error_needs_board_decision(self):
        logs.check_case("badSignature", self.mac, 3, self.before, self.after)
        for index in [0, 1, 2, 3, 5, 10]:
            wrong = self.after.copy()
            wrong[index] ^= 1
            with self.assertRaises(ValueError):
                logs.check_case("badSignature", self.mac, 3, self.before, wrong)

    def test_denial_without_offer_or_with_extra_frame_is_not_a_signed_rejection(self):
        for mac in (self.mac.replace("op=5", "op=6"), self.mac.split("\n", 1)[1],
                    self.mac + "PROBE_TX op=6 bytes=12 expect=deny\n"):
            with self.assertRaises(ValueError):
                logs.check_case("badSignature", mac, 3, self.before, self.after)

    def test_missing_and_duplicate_counter_are_not_zero(self):
        for trace in ["Error: Target not examined yet", ("T3 ARM=0x3 COUNTERS=" + "0 " * 12 + "\n") * 2]:
            with self.assertRaises(ValueError):
                logs.counters(trace, 3)

    def test_stale_or_short_ack(self):
        mac = ("PROBE_TX op=6 bytes=20 expect=ack\n" * 7 +
               "PROBE_TX op=6 bytes=12 expect=ack\nPROBE_TX op=4 bytes=13 expect=ack\n"
               "PROBE_TX op=2 bytes=244 expect=ack\nPROBE_TX op=2 bytes=22 expect=stop\n"
               "PROBE_DATA_ACK end=4352\nPROBE_DISCONNECTED\n")
        after = [1, 1] + [0] * 7 + [1, 0, 0]
        logs.check_case("resume", mac, 0, self.before, after)
        with self.assertRaises(ValueError):
            logs.check_case("resume", mac.replace("4352", "4351"), 0, self.before, after)

        for bad in (mac.replace("op=4", "op=1"), mac.replace("bytes=22", "bytes=21"),
                    mac.replace("op=6 bytes=12", "op=6 bytes=13")):
            with self.assertRaises(ValueError):
                logs.check_case("resume", bad, 0, self.before, after)

    def test_duplicate_cell_cannot_fill_missing_one(self):
        with self.assertRaises(ValueError):
            logs.cells(["dual-ba-repeat-freertos", "dual-ba-freertos"] + sorted(logs.REQUIRED - {"dual-ba-freertos", "dual-ab-bare"}))


class Gate(unittest.TestCase):
    def test_missing_archive_never_touches_hardware(self):
        from tempfile import TemporaryDirectory
        with TemporaryDirectory() as tmp:
            with self.assertRaises(FileNotFoundError):
                workflow.run(Path(tmp), lambda: self.fail("device access"))

    def test_restore_and_verify_after_transfer(self):
        calls = []
        with workflow.transaction(calls.append, lambda: calls.append("verify")):
            calls.append("transfer")
        self.assertEqual(calls, ["install", "transfer", "restore", "verify"])

    def test_restore_even_when_install_fails_or_interrupted(self):
        for fail in ["install", "transfer"]:
            calls = []

            def invoke(op):
                calls.append(op)
                if fail == op:
                    raise KeyboardInterrupt

            with self.assertRaises(KeyboardInterrupt):
                with workflow.transaction(invoke, lambda: calls.append("verify")):
                    invoke("transfer")
            self.assertEqual(calls[-2:], ["restore", "verify"])

    def test_restore_failure_never_passes(self):
        with self.assertRaises(RuntimeError):
            with workflow.transaction(lambda op: None, lambda: (_ for _ in ()).throw(RuntimeError())):
                pass


class PinnedEvidence(unittest.TestCase):
    def test_missing_duplicate_or_extra_data_on_retry(self):
        import bench_stage2 as s
        first = ("BENCH_WRITE op=1\n" + "BENCH_WRITE op=2\n"*275 +
                 "DISCONNECTED acknowledged=65725 resumeOffset=65536 planned=true\n"
                 "BENCH_WRITE op=4\nRESUME_ACK offset=65536\n" + "BENCH_WRITE op=2\n"*652 +
                 "UPLOAD_COMPLETE bytes=221184 writes=927 maxData=239 resumes=1\n"
                 "BENCH_WRITE op=3\nBENCH_IGNORE_FINISH_CALLBACK\n"
                 "DISCONNECTED acknowledged=221184 replay=FINISH attempt=2\n")
        last = "BENCH_WRITE op=3\nFINISH_OK seconds=1.0\nCLIENT_EXIT 0\n"
        s.finish(first+last)
        for bad in [first, first+"BENCH_WRITE op=2\n"+last, first+last+last,
                    first.replace("65536", "4096")+last, first.replace("op=4", "op=1")+last,
                    first.replace("writes=927", "writes=926")+last, first+last+"CLIENT_EXIT 3\n"]:
            with self.assertRaises(ValueError):
                s.finish(bad)

    def test_damaged_commit_marker_or_wrong_slot(self):
        import bench_stage2 as s
        from tempfile import TemporaryDirectory
        from struct import pack
        from zlib import crc32
        with TemporaryDirectory() as tmp:
            slot = b"A"*64
            (Path(tmp)/"a.bin").write_bytes(slot)
            body = pack("<I4sBBBBI", 4, b"MFB2", 1, 0, 0, 0, len(slot))
            body += bytes.fromhex(logs.sha(slot)) + bytes(36)
            crc = pack("<I", crc32(body))
            record = (body+crc).ljust(256, b"\xff")+crc+b"MFJC"
            raw = bytearray(b"\xff"*logs.SIZE)
            raw[0x7c000:0x7c000+len(record)] = record
            s.check_journal(raw, Path(tmp), (4, 1, 0, 0))
            with self.assertRaises(ValueError):
                s.check_journal(raw, Path(tmp), (4, 2, 0, 0))
            raw[0x7c107] ^= 1
            with self.assertRaises(ValueError):
                s.check_journal(raw, Path(tmp), (4, 1, 0, 0))

    def test_different_final_dump_or_protection_fails(self):
        from tempfile import TemporaryDirectory
        from unittest.mock import patch
        import bench_stage2 as s
        with TemporaryDirectory() as tmp:
            work = Path(tmp)
            d = work / "bare"
            d.mkdir()
            data = bytes(logs.SIZE)
            (work/"before.bin").write_bytes(data)
            (d/"restore1.log").write_text("VERIFIED_IMAGE restore SR1=124 SR2=2\n")
            final = d/"restore1-final.bin"
            status = d/"restore1-final.log"
            status.write_text((logs.NOR+"\n")*2)
            final.write_bytes(data)
            with patch.object(s, "SDK", logs.sha(data)):
                s.recovered(work, "bare")
                final.write_bytes(data[:-1]+b"\x01")
                with self.assertRaises(ValueError):
                    s.recovered(work, "bare")
                final.write_bytes(data)
                status.write_text((logs.NOR.replace("124", "0")+"\n")*2)
                with self.assertRaises(ValueError):
                    s.recovered(work, "bare")
                status.write_text((logs.NOR+"\n")*2 + logs.NOR.replace("124", "0")+"\n")
                with self.assertRaises(ValueError):
                    s.recovered(work, "bare")


class LocalAdapter(unittest.TestCase):
    def test_adapter_failure_releases_lock_and_restores(self):
        from tempfile import TemporaryDirectory
        from unittest.mock import patch
        import bench_stage2 as s
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            adapter = root / "fixture"
            adapter.write_text('#!/bin/sh\necho "$2" >> operations\ntest "$2" != oversized\n')
            adapter.chmod(0o700)
            with patch.object(s, "baseline"), patch.object(s, "recovered") as check, \
                    patch("tempfile.gettempdir", return_value=tmp):
                for runtime in ("bare", "freertos"):
                    work = root / runtime
                    work.mkdir(mode=0o700)
                    with self.assertRaises(workflow.subprocess.CalledProcessError):
                        workflow.live(root/"archive", adapter, work, runtime)
                    self.assertEqual((work/"operations").read_text().splitlines(),
                                     ["prepare", "install", "oversized", "restore"])
                self.assertEqual(check.call_count, 2)

    def test_disallow_archive_executable(self):
        from tempfile import TemporaryDirectory
        with TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            adapter = root / "fixture"
            adapter.touch(mode=0o700)
            with self.assertRaisesRegex(ValueError, "adapter"):
                workflow.live(root, adapter, root/"invalid", "bare")

    def test_incomplete_audit_never_passes(self):
        import bench_stage2 as s
        from tempfile import TemporaryDirectory
        with TemporaryDirectory() as tmp:
            work = Path(tmp)
            (work/"events.jsonl").write_text('{"runtime":"bare","op":"prepare","phase":"start"}\n')
            with self.assertRaises(ValueError):
                s.event_order(work, "bare")


class SequentialWrites(unittest.TestCase):
    def test_partial_erase_keeps_previous_tail(self):
        import bench_stage2 as s
        target = bytes([0x41])*(s.END-s.START)
        old = b"\xff"*logs.SIZE
        flip = old[:s.START]+target+old[s.END:]
        after = s.partial_image(flip, target)
        self.assertEqual(after[:s.START], old[:s.START])
        self.assertEqual(after[s.START:s.START+4352], target[:4352])
        self.assertEqual(after[s.START+4352:s.START+8192], b"\xff"*(8192-4352))
        self.assertEqual(after[s.START+8192:], flip[s.START+8192:])
        self.assertNotEqual(after, s.partial_image(old, target))

    def test_supervisor_vtor_cannot_count_as_confirmation(self):
        import bench_stage2 as s
        from tempfile import TemporaryDirectory
        with TemporaryDirectory() as tmp:
            d = Path(tmp)
            for k in ["candidate.bin", "confirm.bin", "a.bin"]:
                (d / k).write_bytes(b"x")
            (d / "confirm.log").write_text((logs.NOR.replace("0x10002000", "0x20003200")+"\n")*2)
            with self.assertRaisesRegex(ValueError, "VTOR"):
                s.stage(d, "confirm")

    def test_a_to_b_partial_preserves_active_a_and_configuration(self):
        import bench_stage2 as s
        before = bytes([0x37]) * logs.SIZE
        data = b"B" * 221184
        partial = s.partial_image(before, data, 0x42000)
        self.assertEqual(partial[:0x42000], before[:0x42000])
        self.assertEqual(partial[0x42000:0x44000], data[:4352].ljust(8192, b"\xff"))
        self.assertEqual(partial[0x44000:], before[0x44000:])

    def test_a_to_b_reset_chain_rejects_reinstall_or_direction_change(self):
        import json
        import bench_stage2 as s
        from tempfile import TemporaryDirectory
        with TemporaryDirectory() as tmp:
            work = Path(tmp)
            events = [dict(runtime="bare", suite="reset-ab", op=op, phase=phase)
                      for op in ("prepare", "install", "partial", "stale", "full", "confirm",
                                 "reboot", "restore") for phase in ("start", "complete")]
            def check(items):
                (work/"events.jsonl").write_text("\n".join(map(json.dumps, items)))
                s.event_order(work, "bare", s.SUITES["reset-ab"], "reset-ab")
            check(events)
            with self.assertRaises(ValueError):
                check(events[:10] + events[2:4] + events[10:])
            with self.assertRaises(ValueError):
                check(events[:-1] + [dict(events[-1], suite="reset")])

    def test_separate_attempts_need_identical_images_and_build(self):
        import bench_stage2 as s
        first = dict(runtime="bare", suite="through-partial", performed_reboot=False,
                     overlay="b", target="a", revision="base", sdk="stock", build="features")
        second = dict(first, suite="reset", performed_reboot=True)
        s.check_pair(first, second)
        for key in ("runtime", "suite", "overlay", "target", "revision", "sdk", "build"):
            with self.subTest(key=key), self.assertRaises(ValueError):
                s.check_pair(first, dict(second, **{key: "different"}))
        with self.assertRaises(ValueError):
            s.check_pair(first, first)

    def test_partial_run_must_not_count_as_reboot(self):
        import bench_stage2 as s
        import json
        from tempfile import TemporaryDirectory
        with TemporaryDirectory() as tmp:
            work = Path(tmp)
            steps = s.REPLAYS["through-partial"]
            events = [json.dumps(dict(op=op, runtime="bare", phase=phase))
                      for op in ("prepare", "install", *steps, "restore")
                      for phase in ("start", "complete")]
            (work/"events.jsonl").write_text("\n".join(events))
            s.event_order(work, "bare", steps)
            for suite in s.SUITES.values():
                with self.assertRaises(ValueError):
                    s.event_order(work, "bare", suite)


class CaptureIndex(unittest.TestCase):
    def test_archived_work_requires_complete_index(self):
        import json
        import bench_stage2 as s
        from tempfile import TemporaryDirectory
        with TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            work = root/"run1"
            work.mkdir()
            (work/"entry.log").write_text("test")
            (root/"files.json").write_text(json.dumps({
                "run1/entry.log": {"sha256": logs.sha(b"test"), "size": 4}}))
            s.verify_archive(work)
            (work/"unindexed.log").write_text("test")
            with self.assertRaisesRegex(ValueError, "unindexed"):
                s.verify_archive(work)

    def test_wrong_hash_or_external_link_stops_replay(self):
        import json
        from tempfile import TemporaryDirectory
        with TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            archive = root/"capture"
            archive.mkdir()
            capture = archive/"sample.log"
            data = b"test"
            capture.write_bytes(data)
            index = {"sample.log": {"sha256": logs.sha(data), "size": len(data)}}
            (archive/"files.json").write_text(json.dumps(index))
            self.assertEqual(logs.verified_index(archive), {"sample.log": capture})
            capture.write_bytes(b"best")
            with self.assertRaisesRegex(ValueError, "digest"):
                logs.verified_index(archive)
            capture.unlink()
            (root/"outside").write_bytes(data)
            capture.symlink_to("../outside")
            with self.assertRaisesRegex(ValueError, "link"):
                logs.verified_index(archive)
