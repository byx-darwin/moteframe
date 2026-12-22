"""Read-only checks for FR8029D pinned dual B to A or A to B, 216 KiB DATA fixture."""
import argparse
import json
from math import ceil
from pathlib import Path
import re
import struct
from zlib import crc32

from bench_logs import (SDK, SIZE, counters, data_frames, frames, nor_matches,
                        require, sha, verified_index)

STAGES = ("oversized", "wrongSlot", "early", "flip", "partial", "stale", "full", "confirm", "reboot")
SUITES = {"all": STAGES, "reset": STAGES[4:], "reset-ab": STAGES[4:]}
# A recovered partial attempt can support only the completed negative cases.
REPLAYS = {**SUITES, "through-partial": STAGES[:5]}
START, END = 0x6000, 0x3c000
JOURNAL = slice(0x7c000, 0x7e000)
DATA = 239
RESUME = 65536
FIRST = ceil(RESUME / DATA)
SECOND = ceil((END - START - RESUME) / DATA)


def verify_archive(work):
    work = work.resolve(strict=True)
    files = verified_index(work.parent)
    for path in work.rglob("*"):
        if path.is_symlink() or not path.is_dir():
            require(str(path.relative_to(work.parent)) in files, "unindexed evidence " + path.name)


def layout(suite):
    require(suite in REPLAYS, "unknown OTA suite")
    if suite == "reset-ab":
        return "a", "b", START, 0x42000, 1, 2
    return "b", "a", 0x42000, START, 2, 1


def baseline(work, rt, suite="all"):
    src, dst, source, target, confirmed, _ = layout(suite)
    d = work / rt
    p = json.loads((d / "profile.json").read_text())
    backup = (work / "before.bin").read_bytes()
    require(len(backup) == SIZE and sha(backup) == SDK == p["sdk"] and
            nor_matches((work / "before.log").read_text()) and
            p["board"] == "FR8029D DEV0.2" and p["capacity"] == SIZE and
            p["mask"] == [255, 255] and p["sr"] == p["baseline"] == [124, 2], "SDK preflight")
    require(p["direction"] == f"{src.upper()} -> {dst.upper()}" and p[dst]["role"] == "application" and
            p[src]["role"] == "dual" and re.fullmatch("[0-9a-f]{40}", p["source_revision"]) and
            {"ble-dual-role", "ota-write-trace", f"boot-slot-{src}", "ble-gatt-dle"} <= set(p["build"].split(",")) and
            ("ble-gatt-freertos" in p["build"]) == (rt == "freertos"), "profile")
    for slot in ("a", "b"):
        data = (d / (slot + ".bin")).read_bytes()
        require(len(data) == p[slot]["size"] and sha(data) == p[slot]["digest"]
                and sha((d / (slot + ".elf")).read_bytes()) == p[slot]["elf"], "fixture hash")
    image = (d / "candidate.bin").read_bytes()
    require(len(image) == SIZE and sha(image) == p["install"] and
            image[target:target+END-START] == backup[target:target+END-START] and
            image[END:0x42000] == backup[END:0x42000] and p[dst]["size"] == END-START and
            0 < p[src]["size"] <= END-START and
            image[source:source+p[src]["size"]] == (d / (src+".bin")).read_bytes(), "overlay")
    for offset, slot in ((source, src), (target, dst)):
        entry = struct.unpack_from("<I", (d / (slot+".bin")).read_bytes(), 4)[0]
        require(entry & 1 and offset+320 <= entry-0x10000000 < offset+p[slot]["size"], "wrong vector")
    require(image[0x1000:0x2000] == backup[0x1000:0x2000] and
            image[0x78000:JOURNAL.start] == backup[0x78000:JOURNAL.start] and
            image[JOURNAL.stop:] == backup[JOURNAL.stop:], "non-trial area modified")
    check_journal(image, d, (1, confirmed, 0, 0))
    return p


def recovered(work, rt):
    d = work / rt
    original = (work / "before.bin").read_bytes()
    require(len(original) == SIZE and sha(original) == SDK and
            "VERIFIED_IMAGE restore SR1=124 SR2=2" in (d / "restore1.log").read_text()
            and nor_matches((d / "restore1-final.log").read_text())
            and (d / "restore1-final.bin").read_bytes() == original, "incomplete recovery")


def check_journal(raw, d, expected):
    records = []
    for off in (0x7c000, 0x7d000):
        rec = raw[off:off+264]
        if rec == b"\xff"*264:
            continue
        gen, magic, slot, target, state, flags = struct.unpack_from("<I4sBBBB", rec)
        crc = struct.pack("<I", crc32(rec[:84]))
        require(magic == b"MFB2" and flags == 0 and rec[84:88] == crc and
                rec[256:] == crc+b"MFJC", "journal commit")
        for bank, pos in ((slot, 12), (target, 48)):
            if bank:
                data = (d / {1: "a.bin", 2: "b.bin"}[bank]).read_bytes()
                require(rec[pos:pos+36] == struct.pack("<I", len(data))+bytes.fromhex(sha(data)),
                        "journal slot descriptor")
        records.append((gen, slot, target, state))
    require(records and max(records) == expected and len(set(r[0] for r in records)) == len(records),
            "journal state")


def finish(mac):
    steps = ["BENCH_WRITE op=1\n",
             f"DISCONNECTED acknowledged={FIRST * DATA} resumeOffset=65536 planned=true",
             "BENCH_WRITE op=4\n",
             "RESUME_ACK offset=65536", "UPLOAD_COMPLETE bytes=221184 ", "BENCH_WRITE op=3\n",
             "BENCH_IGNORE_FINISH_CALLBACK", "replay=FINISH", "BENCH_WRITE op=3\n",
             "FINISH_OK seconds=", "CLIENT_EXIT 0"]
    tail = mac
    for step in steps:
        _, hit, tail = tail.partition(step)
        require(hit, "missing or unordered " + step)
    require(re.findall(r"^CLIENT_EXIT (.*)$", mac, re.M) == ["0"] and
            re.findall(r"^UPLOAD_COMPLETE bytes=(\d+) writes=(\d+) maxData=(\d+) resumes=(\d+)\b",
                       mac, re.M) == [("221184", str(FIRST + SECOND), str(DATA), "1")], "upload totals")
    require(re.findall(r"^BENCH_WRITE op=(\d+)$", mac, re.M) ==
            ["1"] + ["2"] * FIRST + ["4"] + ["2"] * SECOND + ["3", "3"]
            and "FINISH_REPLAY_REJECTED" not in mac, "unexpected retransmission")


def partial_image(previous, target, start=START):
    # A 4,500-byte checkpoint commits 17 pages in two freshly erased sectors.
    # A reset discards the transfer state, never the rest of the inactive slot.
    expected = bytearray(previous)
    expected[start:start+8192] = target[:4352].ljust(8192, b"\xff")
    return expected


def stage(d, case, stages=STAGES, suite="all"):
    _, dst, source, start, confirmed, pending = layout(suite)
    end = start + END - START
    current = hex(0x10000000 + source)
    next_app = hex(0x10000000 + start)
    require(case in stages, "unknown trial")
    original = (d / "candidate.bin").read_bytes()
    raw = (d / (case + ".bin")).read_bytes()
    target = (d / (dst+".bin")).read_bytes()
    boot = case in ("confirm", "reboot")
    address = next_app if boot else current
    require(nor_matches((d / (case + ".log")).read_text(), address),
            case + " protection or VTOR")
    require(len(raw) == SIZE and raw[:start] == original[:start] and
            raw[end:JOURNAL.start] == original[end:JOURNAL.start] and
            raw[JOURNAL.stop:] == original[JOURNAL.stop:], case + " unexpected change outside A/journal")
    if boot:
        entry = (d / (case + "-entry.log")).read_text()
        require(re.search(rf"^T3 RESET=sysresetreq VTOR={next_app} CFSR=0x0+ HFSR=0x0+$", entry, re.M),
                case + " reset or fault evidence missing")
        check_journal(raw, d, (4, pending, 0, 0))
        require(raw[start:end] == target, "installed target")
        if case == "reboot":
            require(raw == (d / "confirm.bin").read_bytes(), "independent reboot")
        return
    if case != "full":
        startup = (d / ("start-" + case + ".log")).read_text()
        require("T3 START " in startup and f"VTOR={current}" in startup, case + " source boot")
        if suite == "reset-ab":
            require("T3 RESET=sysresetreq SOURCE=A" in startup, case + " missing reset")
        switch = (d / ("switch-" + case + ".log")).read_text()
        require("T3 CENTRAL=0x1" in switch and "T3 MAINT=0x3" in switch, case + " maintenance")
    pre, post = [counters((d / f"{case}-{suffix}.log").read_text(), 3) for suffix in ("pre", "post")]
    require(pre == [0]*11 + [int(case == "full")], case + " baseline")
    mac = (d / (case + "-mac.log")).read_text()
    previous = stages[stages.index(case) - 1] if case != stages[0] else None
    expected = bytearray((d / (previous + ".bin")).read_bytes() if previous else original)
    erase, program = 0, 0
    if case in ("early", "partial"):
        expected = partial_image(expected, target, start)
        erase, program = 2, 17
    elif case == "flip":
        expected[start:end] = target
        expected[start+4100] ^= 1
        erase, program = 54, 864
    elif case == "full":
        finish(mac)
        check_journal(raw, d, (2, confirmed, pending, 1))
        require(raw[start:end] == target and post == [54, 864, 1, 2]+[0]*7+[1], "full write count")
        return
    if case == "oversized":
        tx = [(1, 9, "deny")]
    elif case == "stale":
        tx = [(4, 13, "deny")]
    else:
        tx = [(1, 9, "ack")]
        if case == "wrongSlot":
            tx += data_frames(256, "deny")
        elif case == "partial":
            tx += data_frames(4500, "stop")
        else:
            tx += data_frames(4500 if case == "early" else END-START, "ack") + [(3, 1, "deny")]
    require(frames(mac) == tx, case + " pinned frame sequence")
    exits = re.findall(r"^CLIENT_EXIT (.*)$", mac, re.M)
    if case == "partial":
        require("PROBE_DATA_ACK end=4500" in mac and "PROBE_DISCONNECTED" in mac and
                exits == ["0"], "partial transfer")
    else:
        require(("PROBE_INCONCLUSIVE domain=CBInternalErrorDomain code=13" in mac and exits == ["3"])
                or ("PROBE_DENIED ATT=0x13" in mac and exits == ["0"]), case + " denial")
    require(post == [erase, program]+[0]*9+[int(case != "partial")], case + " counter delta")
    require(expected == raw, case + " NOR contents")


def event_order(work, rt, stages=STAGES, suite="all"):
    events = [json.loads(line) for line in (work / "events.jsonl").read_text().splitlines()]
    if suite == "reset-ab":
        require(all(e.get("suite") == suite for e in events), "mixed OTA directions")
    expected = [(op, phase, rt) for op in ("prepare", "install", *stages, "restore")
                for phase in ("start", "complete")]
    require([(e["op"], e["phase"], e["runtime"]) for e in events] == expected,
            "incomplete or out-of-order campaign")


def stage2(work, rt, suite="all"):
    stages = REPLAYS[suite]
    event_order(work, rt, stages, suite)
    profile = baseline(work, rt, suite)
    recovered(work, rt)
    d = work / rt
    require("VERIFIED_IMAGE install SR1=124 SR2=2" in (d / "install.log").read_text(), "installation")
    for case in stages:
        stage(d, case, stages, suite)
    return dict(runtime=rt, suite=suite, stages=stages, performed_reboot="reboot" in stages,
                sdk=SDK, overlay=profile["install"], target=profile[layout(suite)[1]]["digest"],
                build=profile["build"], revision=profile["source_revision"])


def check_pair(first, second):
    require(first["suite"] == "through-partial" and second["suite"] == "reset"
            and not first["performed_reboot"] and second["performed_reboot"], "incomplete pair")
    for key in ("runtime", "overlay", "target", "revision", "sdk", "build"):
        require(first[key] == second[key], "different " + key + " across attempts")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("work", type=Path)
    parser.add_argument("runtime", choices=["bare", "freertos"])
    parser.add_argument("--suite", choices=REPLAYS, default="all")
    parser.add_argument("--archived", action="store_true",
                        help="require the parent archive's files.json and verify retained files")
    parser.add_argument("--negatives-from", type=Path,
                        help="pair a reset run with a recovered through-partial attempt")
    args = parser.parse_args()
    if args.negatives_from and args.suite != "reset":
        parser.error("--negatives-from requires --suite reset")
    if args.archived:
        verify_archive(args.work)
    result = stage2(args.work, args.runtime, args.suite)
    if args.negatives_from:
        if args.archived:
            verify_archive(args.negatives_from)
        first = stage2(args.negatives_from, args.runtime, "through-partial")
        check_pair(first, result)
        result = dict(separate_attempts=[first, result])
    print(json.dumps(result))
