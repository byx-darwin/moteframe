"""Verify one Cargo invocation from the pinned device workflow, including deferred ARM cases."""
from hashlib import sha256
import json
import re
import sys


# Per command, independent of compilation output. Each digest covers ordered
# suites with sorted names, including empty suites and explicit deferrals.
CASES = {
    "scan_1": (1, 4, (), "8495a76ee7a3b91171487a26b64373bbb40b87ce67b4bc14d4b61079bb802d6e"),
    "initiator_1": (2, 12, (), "cae0259c534a2a50aa010691fc01310add46665ed0b65905ed3460e74b8c0112"),
    "initiator_2": (1, 18, (), "6210b394fae726e253a0cb371ada933088ada5a6470c015554df78decefbb16d"),
    "dp_io_1": (1, 10, (), "9aabd27ea4040fae9cb678e2c228164470887a11ab91f312d61828cd9e5a278d"),
    "dp_io_2": (1, 2, (), "d6c3b40c3a52b2465e3f4f664f9d5debeeba437665afe37b71b4d05c5c175fa8"),
    "dp_io_3": (1, 21, (), "6d6dd9edfb2fd711bbedaa8b675b9139a559847c7c98569af493811c5deb7add"),
    "dp_io_4": (1, 5, (), "c757c5ec13818251e9c384e83be3c98fb1874a625cf624bd265de161475838be"),
    "dp_io_5": (5, 33, (), "acf21bf6f9d45ae65c8cb4c1724ab9221d737e6d5b65ed66502d8afcc321c7bf"),
    "bare_host_1": (70, 179, (), "1f0666ae237a7866ff6180f7eb0ae3c2f89f757c887fdfc2d45c54987addbab4"),
    "bare_host_2": (6, 12, (), "0c2bb836d0abaa2544bffa14ed30e5329299dc152d7fdf2e9830e436fdf886f7"),
    "bare_host_3": (1, 9, (), "98e4ebb983d521996763d4db27f54138b298e421fa5bbf4053513e24c8efd18a"),
    "bare_host_4": (1, 10, (), "1d85714b0b546c878fb26aa4ce0eeb407764f921c3feaea0c930a60712388da6"),
    "bare_host_5": (21, 71, (), "0c0c4f88b95bd7dddd874a0d4dc692ee51d14655a608c1665760696a0bf5f177"),
    "bare_host_6": (21, 75, (), "98f3b89e40e571dd542c9381d12a1470e3fe223477ec70985914c5f20068b69a"),
    "gatt_dle_1": (71, 447, (), "d33aa051aa47fc4d97837330254bdc7e26118a4b13993709b5c80f6e2347fbd6"),
    "gatt_dle_2": (21, 80, (), "8ff1bc11e67fe0aeeb6ea9dc4087fcbc3e41b09222c567c285d966b3094b8357"),
    "gatt_dle_3": (21, 84, (), "e4912a3a642add0946cc2318ec5bd1639b0fc44f2c0e499917f61bfd952c3228"),
    "psram_1": (10, 95, ("actual_role_slot_images_resume_and_confirm_or_roll_back",), "58e6650ca956d4380a1a4e2feefbce1276503a28c790d2b1dff16002200cfad9"),
    "receivers_1": (21, 121, ("built_images_upgrade_in_both_directions", "built_role_images_update_and_roll_back_in_each_slot"), "8d12aadfc23d293a34dc59ec0ade858b542ee0ce8b5cc9a007e552c50c6818c1"),
    "receivers_2": (1, 11, (), "f5b4d416eb6ec8129a28f4aa81e995ae0c8682157047b90893b6b70b91aafcda"),
    "receivers_3": (2, 23, ("built_images_upgrade_in_both_directions", "built_role_images_update_and_roll_back_in_each_slot"), "0983646004fd919cdcbdd13494f99d752ef5ada0501430e58e634d792a886bb3"),
}


def inventory(output):
    suites, passed, ignored = [], [], []
    total = None
    for line in output.splitlines():
        if line.startswith("running "):
            match = re.fullmatch(r"running (\d+) tests?", line)
            if total is not None or not match:
                raise ValueError("missing test summary or invalid suite")
            total = int(match[1])
        elif line.startswith("test result:"):
            match = re.fullmatch(r"test result: ok\. (\d+) passed; 0 failed; (\d+) ignored; "
                                 r"0 measured; 0 filtered out;(?: .*)?", line)
            if (not match or (len(passed), len(ignored)) != tuple(map(int, match.groups()))
                    or total != len(passed)+len(ignored) or total != len(set(passed+ignored))):
                raise ValueError("incomplete, duplicate, filtered or failed suite")
            suites.append((sorted(passed), sorted(ignored)))
            total, passed, ignored = None, [], []
        elif line.startswith("test "):
            match = re.fullmatch(r"test (.+?) \.\.\. (ok|ignored(?:, .*)?)", line)
            if total is None or not match:
                raise ValueError("unexpected test result")
            name = re.sub(r" \(line [0-9]+\)$", "", match[1])
            (passed if match[2] == "ok" else ignored).append(name)
    hits = sum(len(names) for names, _ in suites)
    if total is not None or not hits:
        raise ValueError("empty or truncated Cargo invocation")
    digest = sha256(json.dumps(suites, separators=(",", ":")).encode()).hexdigest()
    return len(suites), hits, tuple(case for _, deferred in suites for case in deferred), digest


def summary(key):
    suites, passed, ignored, _ = CASES[key]
    return f"{key} verified {suites} suites, {passed} passed, {len(ignored)} deferred"


def verify(key, output):
    observed = inventory(output)
    if observed != CASES[key]:
        raise ValueError(f"review {key} case inventory: {observed[0]} suites, {observed[1]} passed, "
                         f"{len(observed[2])} deferred, SHA-256 {observed[3]}")
    print(summary(key))


if __name__ == "__main__":
    output = sys.stdin.read()
    print(output, end="", flush=True)
    verify(sys.argv[1], output)
