"""Read-only FR8029D evidence checks. No device access or archive code execution."""
import argparse
import hashlib
import json
from pathlib import Path
import re

SDK = "072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed"
SIZE = 1 << 20
NOR = "NOR ID=1335429 SR1=124 SR2=2 VTOR=0x10002000"
REQUIRED = {f"{mode}-{rt}" for mode in ("peripheral-ba", "dual-ab", "dual-ba")
            for rt in ("bare", "freertos")}
# Fixed oracle for the admission trace ABI. Never derive it from recorded expectations.
CASES = {
    "badSignature": {5: 1, 10: 1}, "wrong": {5: 1, 10: 1},
    "equal": {6: 1, 10: 1}, "older": {6: 1, 10: 1},
    "class": {7: 1, 10: 1}, "runtime": {7: 1, 10: 1},
    "checkpoint": {0: 2, 1: 17, 4: 1, 9: 1},
    "skipReplay": {11: 1}, "changedReplay": {10: 1},
    "unaligned": {9: 1, 11: 1}, "resume": {0: 1, 1: 1, 9: 1},
}


def require(condition, label):
    if not condition:
        raise ValueError(label)


def nor_matches(trace, address="0x10002000", count=2):
    observations = [line for line in trace.splitlines() if line.startswith("NOR ID=")]
    return observations == [NOR.replace("0x10002000", address)] * count


def sha(data):
    return hashlib.sha256(data).hexdigest()


def cells(groups):
    normalized = [name.replace("-repeat-", "-") for name in groups]
    require(len(normalized) == len(REQUIRED) and set(normalized) == REQUIRED
            and all(re.fullmatch(r"(dual|peripheral)-(ab|ba)-(repeat-)?(bare|freertos)", name)
                    for name in groups), "missing or duplicate role/direction/runtime")
    return normalized


def counters(trace, arm):
    rows = re.findall(r"^T3 ARM=(\S+) COUNTERS=(.*)$", trace, re.M)
    require(len(rows) == 1 and int(rows[0][0], 0) == arm, "missing/ambiguous trace or wrong role")
    values = [int(word, 0) for word in rows[0][1].split()]
    require(len(values) == 12 and all(0 <= x <= 0xffffffff for x in values), "counter ABI")
    return values


def frames(mac):
    rows = re.findall(r"^PROBE_TX op=(\d+) bytes=(\d+) expect=(\w+)$", mac, re.M)
    require(len(rows) == mac.count("PROBE_TX "), "malformed TX record")
    return [(int(op), int(n), result) for op, n, result in rows]


def data_frames(length, last):
    # Both campaigns used 239 B DATA, plus opcode and LE offset.
    return [(2, min(239, length - off) + 5, "ack" if off + 239 < length else last)
            for off in range(0, length, 239)]


def signed_frames(case):
    offer = [(5, 20, "ack")] * 7 + [(5, 12, "drain")]
    proof = [(6, 20, "ack")] * 7
    accepted = proof + [(6, 12, "ack")]
    if case == "checkpoint":
        return offer + accepted + [(1, 9, "ack")] + data_frames(4500, "stop")
    if case == "resume":
        return accepted + [(4, 13, "ack")] + data_frames(256, "stop")
    if case in ("skipReplay", "unaligned"):
        return ([] if case == "skipReplay" else accepted) + [(4, 13, "deny")]
    return ([] if case == "changedReplay" else offer) + proof + [(6, 12, "deny")]


def check_case(case, mac, code, before, after):
    want = [CASES[case].get(i, 0) for i in range(12)]
    require(len(before) == len(after) == 12 and
            [b - a for a, b in zip(before, after)] == want, case + " board delta")
    require(frames(mac) == signed_frames(case), case + " signed frame sequence")
    ends = {"checkpoint": 4500, "resume": 4352}
    if case in ends:
        acks = re.findall(r"^PROBE_DATA_ACK end=(\d+)\b", mac, re.M)
        require(code == 0 and acks == [str(ends[case])]
                and "PROBE_DISCONNECTED" in mac, case + " checkpoint")
    else:
        require((code == 3 and "PROBE_INCONCLUSIVE domain=CBInternalErrorDomain code=13" in mac)
                or (code == 0 and "PROBE_DENIED ATT=0x13" in mac), case + " Mac outcome")


def verified_index(root):
    index = json.loads((root / "files.json").read_text())
    store = root.parent / "objects/sha256"
    files = {}
    for name, info in index.items():
        if info.get("scratch"):
            continue
        rel = Path(name)
        require(not rel.is_absolute() and ".." not in rel.parts and str(rel) == name, "archive path")
        path = root / rel
        dest = path.resolve(strict=True)
        require(root in dest.parents or (dest.parent == store and dest.stem == info["sha256"]),
                "unexpected evidence link")
        require(path.is_file() and path.stat().st_size == info["size"] and
                sha(path.read_bytes()) == info["sha256"], "archive digest " + name)
        files[name] = path
    return files


def signed_fixture(files, item, runtime, role, dst, case):
    """Match the recorded client inputs, including the deliberately different images."""
    sequence = {"equal": 2, "older": 1}.get(case, 3)
    if case == "runtime":
        runtime = {"bare": "freertos", "freertos": "bare"}[runtime]
    stem = f"fixture/signed/{runtime}-{dst}-{role}-{sequence}"
    variant = "-" + case if case in ("class", "wrong") else ""
    proof = files[stem + variant + ".proof"].read_bytes()
    image = files[stem + ".bin"].read_bytes()
    require(sha(image) == item["image"] and sha(proof) == item["proof_input"] and
            len(proof) == 136 and proof[:4] == b"MFU1" and proof[40:72].hex() == sha(image) and
            proof[22:25] == bytes([1 if runtime == "bare" else 2, 1 if role == "peripheral" else 2,
                                  1 if dst == "a" else 2]) and
            int.from_bytes(proof[28:32], "little") == sequence, case + " client fixture")


def replay(root):
    files = verified_index(root.resolve())

    def read(key):
        return files[key].read_text()

    def raw(key):
        return files[key].read_bytes()

    backup = raw("before.bin")
    require(len(backup) == SIZE and sha(backup) == SDK and nor_matches(read("before.log")), "baseline")
    rows = json.loads(read("acceptance.json"))
    groups = [row["group"] for row in rows]
    names = cells(groups)
    revisions = set()
    generic = 0
    for group, name in zip(groups, names):
        role, direction, runtime = name.split("-")
        src, dst = direction
        prefix = f"{group}/{runtime}/"
        p = json.loads(read(prefix + "profile.json"))
        revisions.add(p["source_revision"])
        require(p["direction"] == f"{src.upper()} -> {dst.upper()}" and
                p[src]["sequence"] == 2 and p[dst]["sequence"] == 3 and
                p[src]["role"] == p[dst]["role"] == role and
                ("ble-gatt-freertos" in p["build"]) == (runtime == "freertos") and
                p["board"] == "FR8029D DEV0.2" and p["capacity"] == SIZE and p["sdk"] == SDK and
                p["baseline"] == p["sr"] == [124, 2] and p["mask"] == [255, 255], group + " profile")
        for slot in direction:
            for ext, field in (("bin", "digest"), ("elf", "elf"), ("proof", "proof")):
                require(sha(raw(prefix + slot + "." + ext)) == p[slot][field], group + " fixture")
        require("VERIFIED_IMAGE install SR1=124 SR2=2" in read(prefix + "install.log"), group + " install")
        arm = 3 if role == "dual" else 1
        if arm == 3:
            switch = read(prefix + "switch-p1.log")
            require("T3 CENTRAL=0x1" in switch and "T3 MAINT=0x3" in switch, group + " switch")
        now = counters(read(prefix + "p1-enabled.log"), arm)
        require(now == [0] * 12, group + " initial counters")
        for case in CASES:
            stem = prefix + "p1-" + case
            item = json.loads(read(stem + ".json"))
            mac = read(stem + "-mac.log")
            after = counters(read(stem + ".log"), arm)
            require(item["test"] == case and item["before"] == now and item["after"] == after
                    and item["delta"] == item["expected"] == [b-a for a, b in zip(now, after)]
                    and item["ble_frames"] == mac.count("PROBE_TX "), stem + " summary mismatch")
            signed_fixture(files, item, runtime, role, dst, case)
            check_case(case, mac, item["mac"], now, after)
            generic += int(item["mac"] == 3)
            now = after
        image = bytearray(raw(prefix + "candidate.bin"))
        require(sha(image) == p["install"] and len(image) == SIZE, group + " installed digest")
        at = 0x6000 if dst == "a" else 0x42000
        image[at:at+8192] = raw(prefix + dst + ".bin")[:4352].ljust(8192, b"\xff")
        require(raw(prefix + "after.bin") == image and image[0x3c000:0x42000] ==
                backup[0x3c000:0x42000], group + " resumed contents")
    require(len(revisions) == 1, "mixed revisions")
    attempts = {key.split("/")[0] for key in files if key.endswith("/profile.json")}
    require(set(groups) <= attempts, "missing attempt")
    for group in attempts:
        prefix = f"{group}/{group.split('-')[-1]}/"
        require(nor_matches(read(group + "/preflight.log"), count=1) and raw(prefix + "before.bin") == backup
                and "VERIFIED_IMAGE restore SR1=124 SR2=2" in read(prefix + "restore1.log")
                and nor_matches(read(prefix + "restore1-final.log"))
                and raw(prefix + "restore1-final.bin") == backup, group + " recovery")
    excluded = sorted(attempts - set(groups))
    for group in excluded:
        prefix = f"{group}/{group.split('-')[-1]}/p1-checkpoint"
        require("PROBE_DATA_ACK end=4500" in read(prefix + "-mac.log") and
                "Target not examined yet" in read(prefix + ".log") and
                "COUNTERS=" not in read(prefix + ".log"), "unclassified incomplete attempt")
    return dict(revision=revisions.pop(), verified_files=len(files), accepted=sorted(names),
                accepted_attempts=groups, excluded_attempts=excluded, restored=len(attempts),
                zero_write_denials=len(names)*(len(CASES)-2), mac_inconclusive=generic, resumed=len(names))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    print(json.dumps(replay(parser.parse_args().archive), indent=2))
