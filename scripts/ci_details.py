"""Inspect bounded, privately exported Actions job logs. Do not execute or echo their contents."""
from datetime import datetime
import re

if __package__:
    from . import device_evidence as evidence
else:
    import device_evidence as evidence


FAULT_COMMAND = "python3 -B devices/firmware/mh1902t-bringup/check_faults.py -v"
MIRI = "Miri verified Rust callback and resource ownership"
SPECIAL = {"offline-regression": "miri", "device-regression": "mh1902t"}


def identity(sha, run, attempt, job, ref):
    return f"MoteFrame evidence {sha} run {run} attempt {attempt} job {job} ref {ref}"


def analyze(key, body):
    if "##[error]" in body:
        raise ValueError("step logged an error")
    if key == "miri":
        if body.splitlines().count(MIRI) != 1:
            raise ValueError("missing or duplicate callback verification")
        return "Miri · callback and resource ownership 1/1"
    model, faults = re.split("^"+re.escape(FAULT_COMMAND)+"$", body, flags=re.M)
    evidence.qemu(model)
    evidence.python_suite(faults, evidence.FAULTS)
    cases = len(evidence.FAULTS)
    profiles = len(evidence.REPLAY)
    return (f"QEMU · bare and FreeRTOS each 1/1 startup + {profiles}/{profiles} SDK replays"
            f" · model faults {cases}/{cases}")


def in_window(stamp, step):
    # Actions metadata truncates fractional seconds.
    low, high = (datetime.fromisoformat(step[key]) for key in ("started_at", "completed_at"))
    return low <= datetime.fromisoformat(stamp).replace(microsecond=0) <= high


def extract(log, doc, step, command):
    """Locate the exact command and its output within the recorded UTC step window."""
    rows = [line.partition(" ") for line in log.splitlines()]
    lines = [line for _, _, line in rows]
    if [s for s in lines if s.startswith("Complete job name: ")] != ["Complete job name: "+doc["name"]]:
        raise ValueError("wrong job")
    receipt, = [s for s in doc["steps"] if s["name"] == "Require execution receipts"]
    group, = [i for i, line in enumerate(lines)
              if line == "##[group]Run python3 -B scripts/assurance.py receipts " + doc["name"]]
    stop = next((i for i in range(group+1, len(lines))
                 if lines[i].startswith(("##[group]Run ", "Post job cleanup."))), len(lines))
    begin = lines.index("##[endgroup]", group+1, stop) + 1
    marker, = [i for i, line in enumerate(lines) if line.startswith("MoteFrame evidence ")]
    expected = identity(doc["head_sha"], doc["run_id"], doc["run_attempt"], doc["name"],
                        "refs/heads/"+doc["head_branch"])
    if not (begin <= marker < stop and lines[marker] == expected and in_window(rows[marker][0], receipt)):
        raise ValueError("missing or mixed job identity")
    start, = [i for i, line in enumerate(lines) if line == "##[group]Run "+command]
    end = next(i for i in range(start+1, len(lines)) if lines[i].startswith("##[group]Run "))
    body = lines.index("##[endgroup]", start, end) + 1
    if end > group or any(not in_window(stamp, step) for stamp, _, _ in rows[start:end]):
        raise ValueError("mixed step windows")
    return "\n".join(lines[body:end])


def incomplete(key, body):
    if key == "miri":
        return "Miri · missing, failed or duplicate verification"
    counts = []
    for runtime in ("bare", "freertos"):
        startup = body.splitlines().count(f"PASS {runtime} 3, corrupted startup data rejected")
        replays = body.splitlines().count(f"PASS {runtime} reference handoff, IRQ9, three beats and bad init rejection")
        counts.append(f"{runtime} startup {startup}, SDK {replays}")
    statuses = re.findall(r"^test_\w+ \(([\w.]+)\) \.\.\. (.*)$", body, re.M)
    passed = 0
    for case in evidence.FAULTS:
        hits = [s for name, s in statuses if name == case]
        if hits == ["ok"]:
            passed += 1
        else:
            state = ("missing" if not hits else "duplicate" if len(hits) > 1 else
                     "skipped" if hits[0].startswith("skipped") else "failed")
            counts.append(case.split(".")[-1]+" "+state)
    return f"QEMU · incomplete · model faults {passed}/{len(evidence.FAULTS)} · " + ", ".join(counts)


def details(folder, doc, name, command):
    key = SPECIAL[doc["name"]]
    path = folder / (doc["name"]+".log")
    try:
        step, = [s for s in doc["steps"] if s["name"] == name]
        if step["conclusion"] == "skipped":
            return False, key+" · skipped"
        if path.is_symlink() or not path.is_file() or not 0 < path.stat().st_size <= 32*1024*1024:
            raise ValueError("missing or oversized job log")
        body = extract(path.read_text(encoding="utf-8-sig"), doc, step, command)
    except (KeyError, ValueError, TypeError, OSError, StopIteration):
        return False, key+" · unverified step or log identity"
    try:
        if step["status"] == "completed" and step["conclusion"] == "success":
            return True, analyze(key, body)
    except (ValueError, IndexError):
        pass
    return False, incomplete(key, body)
