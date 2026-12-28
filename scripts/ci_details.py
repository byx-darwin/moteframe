"""Inspect bounded, privately exported Actions job logs. Do not execute or echo their contents."""
from datetime import datetime
import json
import re

if __package__:
    from . import device_evidence as evidence, python_cases, acceptance
else:
    import device_evidence as evidence, python_cases, acceptance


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
    # The step identity follows its environment. Do not accept fields printed
    # by a command, another step or a different run attempt.
    if __package__:
        from .assurance import fields, variable
    else:
        from assurance import fields, variable
    expected = {f"  {variable(key)}: {value}" for key, _, value in fields(doc["name"])}
    actual = [i for i, line in enumerate(lines) if line.lstrip().startswith("MF_")]
    env, = [i for i in range(group+1, begin) if lines[i] == "env:"]
    if (any(not in_window(row[0], receipt) for row in rows[group:marker+1])
            or len(actual) != len(expected) or {lines[i] for i in actual} != expected
            or any(not env < i < begin-1 for i in actual)
            or any(line.startswith("##[error]") for line in lines)):
        raise ValueError("missing or conflicting execution receipts")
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


BUDGET_STEPS = {"signed": "signed", "dp": "psram", "digest": "digest",
                "mh": "summaries", "services": "summaries"}


def budget_windows(lines, receipt):
    """Identify multi-line command blocks. The first command alone can repeat."""
    if __package__:
        from .assurance import commands
    else:
        from assurance import commands
    starts = {"signed": "umask 077", "summaries": 'model="$RUNNER_TEMP/fr80-model/bin/python"',
              "psram": "set -eo pipefail", "digest": "target=thumbv8m.main-none-eabi"}
    groups = [i for i, line in enumerate(lines[:receipt+1]) if line.startswith("##[group]Run ")]
    windows = {}
    for start, stop in zip(groups, groups[1:]):
        for key, first in starts.items():
            if lines[start] != "##[group]Run "+first:
                continue
            end = lines.index("##[endgroup]", start+1, stop)
            block = [re.sub(r"\x1b\[[0-9;]*m", "", line) for line in lines[start+1:end]]
            expected = commands(key, "")
            if [line for line in block if line in expected] != expected:
                continue
            if key in windows:
                raise ValueError("duplicate budget command")
            windows[key] = start, end, stop
    if windows.keys() != starts.keys():
        raise ValueError("missing budget command")
    return windows


def budget_details(output, doc, labels):
    rows, lines, receipt = output
    context = [doc["head_sha"], str(doc["run_id"]), str(doc["run_attempt"])]
    groups = {group: [] for group in acceptance.MATRIX}
    versions, step_tools = {}, {}
    windows = budget_windows(lines, receipt)
    for index, line in enumerate(lines):
        if not line.startswith("MoteFrame ELF "):
            continue
        if index >= receipt or not line.startswith(acceptance.BUDGET_PREFIX) or len(line) > 2048:
            raise ValueError("misplaced or invalid budget")
        data = json.loads(line[len(acceptance.BUDGET_PREFIX):], object_pairs_hook=acceptance.unique)
        if (not isinstance(data, dict) or data.keys() != {"context", "tools", "image"}
                or data["context"] != context):
            raise ValueError("mixed budget run")
        image, tools = data["image"], data["tools"]
        group = image["group"]
        key = BUDGET_STEPS[group]
        step, = [s for s in doc["steps"] if s["name"] == labels[key]]
        start, end, stop = windows[key]
        if (not end < index < stop or not in_window(rows[start][0], step)
                or not in_window(rows[index][0], step) or not isinstance(tools, dict)
                or tools.keys() != {"rustc", "cargo", "clang", "rust-lld"}
                or not all(re.fullmatch(r"\d+\.\d+\.\d+", v) for v in tools.values())
                or step_tools.setdefault(key, tools) != tools):
            raise ValueError("wrong budget step or toolchain")
        versions[group] = tools
        groups[group].append(image)
    for group, images in groups.items():
        acceptance.check_rows(group, images)
    return dict(schema=1, revision=context[0], run=doc["run_id"], attempt=doc["run_attempt"],
                tools=versions, groups=groups)


def details(folder, doc, name=None, command=None, *, swift=(), python=None, labels=None, budgets=None):
    key = SPECIAL[doc["name"]]
    path = folder / (doc["name"]+".log")
    try:
        if path.is_symlink() or not path.is_file() or not 0 < path.stat().st_size <= 32*1024*1024:
            raise ValueError("missing or oversized job log")
        output = job_output(path.read_text(encoding="utf-8-sig"), doc)
        fields = sum(line.startswith("  MF_") for line in output[1])
        note = f" · {fields} receipts"
        if key == "swift":
            passed, detail = swift_details(output, doc["steps"], swift)
            return passed, detail + note
        if python:
            title, cmd, full = python
            runner, = [s for s in doc["steps"] if s["name"] == title]
            _, transcript = command_output(output, runner, cmd)
            if (runner["status"] != "completed" or runner["conclusion"] != "success" or
                    sum(line.lstrip().startswith("Python cases:") for line in output[1]) != 1):
                raise ValueError("invalid Python step")
            counts = python_cases.summary(transcript.splitlines(), full, ci=True)
            note += f" · Python {counts['passed']} passed ({counts['required']} required), 0 deferred"
        if key == "mh1902t":
            archive = budget_details(output, doc, labels)
            note += f" · {sum(map(len, archive['groups'].values()))} ELF budgets"
            if budgets is not None:
                budgets.update(archive)
        step, = [s for s in doc["steps"] if s["name"] == name]
        if step["conclusion"] == "skipped":
            return False, key+" · skipped"
        _, body = command_output(output, step, command)
    except (KeyError, ValueError, TypeError, OSError, StopIteration, RecursionError):
        return False, key+" · unverified step or log identity"
    try:
        if step["status"] == "completed" and step["conclusion"] == "success":
            return True, analyze(key, body) + note
    except (ValueError, IndexError):
        pass
    return False, incomplete(key, body)
