"""Inspect bounded, privately exported Actions job logs. Do not execute or echo their contents."""
from datetime import datetime
import re

if __package__:
    from . import device_evidence as evidence
else:
    import device_evidence as evidence


FAULT_COMMAND = "python3 -B devices/firmware/mh1902t-bringup/check_faults.py -v"
MIRI = "Miri verified Rust callback and resource ownership"
SPECIAL = {"offline-regression": "miri", "device-regression": "mh1902t", "mac-probe-regression": "swift"}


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


def job_output(log, doc):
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
    return rows, lines, group


def command_output(output, step, command):
    rows, lines, group = output
    start, = [i for i, line in enumerate(lines) if line == "##[group]Run "+command]
    end = next(i for i in range(start+1, len(lines)) if lines[i].startswith("##[group]Run "))
    body = lines.index("##[endgroup]", start, end) + 1
    if end > group or any(not in_window(stamp, step) for stamp, _, _ in rows[start:end]):
        raise ValueError("mixed step windows")
    return start, "\n".join(lines[body:end])


def swift_details(output, steps, commands):
    # Compile/typecheck steps prove command success only. Self-tests additionally
    # require their own unique transcript, including the two-line peripheral case.
    _, lines, receipt = output
    groups = [line for line in lines if line.startswith("##[group]Run ")]
    log_error = any(line.startswith("##[error]") for line in lines)
    if groups and re.fullmatch(r"##\[group\]Run actions/checkout@[a-f0-9]{40}", groups[0]):
        groups.pop(0)
    ordered = groups == ["##[group]Run "+cmd for _, cmd, _ in commands] + [lines[receipt]]
    passed = compiled = skipped = failed = tests = 0
    last = -1
    for name, command, expected in commands:
        tests += expected is not None
        step, = [s for s in steps if s["name"] == name]
        if step["conclusion"] == "skipped":
            skipped += 1
            continue
        if step["status"] != "completed" or step["conclusion"] != "success":
            failed += 1
            continue
        try:
            position, body = command_output(output, step, command)
            if position <= last or "##[error]" in body:
                raise ValueError("wrong Swift step order or failure")
            last = position
            if expected is not None:
                # The verifier checks stdout exactly. Actions also interleaves stderr.
                result = [line for line in body.splitlines()
                          if not re.fullmatch(r".+\.swift:\d+:\d+: warning: .+", line)]
                if (result != expected.splitlines()
                        or any(lines.count(line) != 1 for line in expected.splitlines())):
                    raise ValueError("Swift self-test output differs")
                passed += 1
            else:
                compiled += 1
        except (StopIteration, ValueError):
            failed += 1
    builds = len(commands)-tests
    valid = (ordered and not log_error and (tests, builds) == (8, 5)
             and passed == tests and compiled == builds)
    return valid, (f"Swift · self-tests {passed}/{tests} · compile/typecheck {compiled}/{builds}"
                   f" · skipped {skipped} · failed or unverified {failed}"
                   + ("" if ordered else " · command inventory differs")
                   + (" · job error marker" if log_error else ""))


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


def details(folder, doc, name=None, command=None, *, swift=()):
    key = SPECIAL[doc["name"]]
    path = folder / (doc["name"]+".log")
    try:
        if path.is_symlink() or not path.is_file() or not 0 < path.stat().st_size <= 32*1024*1024:
            raise ValueError("missing or oversized job log")
        output = job_output(path.read_text(encoding="utf-8-sig"), doc)
        if key == "swift":
            return swift_details(output, doc["steps"], swift)
        step, = [s for s in doc["steps"] if s["name"] == name]
        if step["conclusion"] == "skipped":
            return False, key+" · skipped"
        _, body = command_output(output, step, command)
    except (KeyError, ValueError, TypeError, OSError, StopIteration):
        return False, key+" · unverified step or log identity"
    try:
        if step["status"] == "completed" and step["conclusion"] == "success":
            return True, analyze(key, body)
    except (ValueError, IndexError):
        pass
    return False, incomplete(key, body)
