"""Inspect bounded, privately exported Actions job logs. Do not execute or echo their contents."""
from datetime import datetime
import json
import re

if __package__:
    from . import device_evidence as evidence, python_cases, acceptance, ci_cases, guide_cases, profile_replay, budget_compare, release_link
else:
    import device_evidence as evidence, python_cases, acceptance, ci_cases, guide_cases, profile_replay, budget_compare, release_link


MODEL_COMMAND = "python3 -B devices/firmware/mh1902t-bringup/check.py"
FAULT_COMMAND = "python3 -B devices/firmware/mh1902t-bringup/check_faults.py -v"
MIRI = "Miri verified Rust callback and resource ownership"
MIRI_INSTALL = "rustup toolchain install nightly-2026-05-12 --profile minimal --component miri,rust-src"
MIRI_SETUP = "cargo +nightly-2026-05-12 miri setup"
SPECIAL = {"offline-regression": "miri", "device-regression": "mh1902t", "mac-probe-regression": "swift"}


def identity(sha, run, attempt, job, ref):
    return f"MoteFrame evidence {sha} run {run} attempt {attempt} job {job} ref {ref}"


def analyze(key, body):
    if "##[error]" in body:
        raise ValueError("step logged an error")
    if key == "miri":
        # The probe captures cargo's output and emits a single success line.
        lines = [line.strip() for line in body.splitlines() if line.strip()]
        if lines not in ([MIRI], ['"python3" -B scripts/sdk_probe.py miri', MIRI]):
            raise ValueError("missing or duplicate callback verification")
        return "Miri · callback and resource ownership 1/1"
    builds, faults = re.split("^"+re.escape(FAULT_COMMAND)+"$", body, flags=re.M)
    prelude, model = re.split("^"+re.escape(MODEL_COMMAND)+"$", builds, flags=re.M)
    evidence.reject_failures(prelude)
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


def command_span(output, step, command, *, ordered=False):
    rows, lines, group = output
    start, = [i for i, line in enumerate(lines) if line == "##[group]Run "+command]
    end = next(i for i in range(start+1, len(lines)) if lines[i].startswith("##[group]Run "))
    body = lines.index("##[endgroup]", start, end) + 1
    if end > group or any(not in_window(stamp, step) for stamp, _, _ in rows[start:end]):
        raise ValueError("mixed step windows")
    if ordered:
        times = [action_time(row[0]) for row in rows[start:end]]
        if any(a > b for a, b in zip(times, times[1:])):
            raise ValueError("out-of-order device evidence")
    return start, body, end


def command_output(output, step, command, *, ordered=False):
    start, body, end = command_span(output, step, command, ordered=ordered)
    return start, "\n".join(output[1][body:end])


def miri_setup(output, steps, title, run_start):
    step, = [step for step in steps if step["name"] == title]
    start, body = command_output(output, step, MIRI_INSTALL)
    lines = output[1]
    end = lines.index("##[endgroup]", start+1, run_start)
    header = [re.sub(r"\x1b\[[0-9;]*m", "", line) for line in lines[start+1:end]]
    commands = [line.strip() for line in header[:2]]
    metadata = header[2:]
    if metadata and metadata[0].startswith("shell: "):
        metadata = metadata[1:]
    if metadata and metadata[0] == "env:":
        metadata = [line for line in metadata[1:] if not re.fullmatch(r"  [^: ]+:.*", line)]
    if (step["status"] != "completed" or step["conclusion"] != "success" or metadata
            or commands != [MIRI_INSTALL, MIRI_SETUP]
            or any(line.startswith("##[group]Run ") for line in lines[end+1:run_start])):
        raise ValueError("incomplete pinned Miri setup")
    evidence.reject_failures(body)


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


BUDGET_STEPS = budget_compare.STEPS


def rust_commands(block):
    """Keep continued environment assignments, especially the FreeRTOS selection."""
    result = []
    for i, line in enumerate(block):
        if "scripts/ci_cases.py " in line:
            start = i
            while start and block[start-1].rstrip().endswith("\\"):
                start -= 1
            result.append("\n".join(part.strip() for part in block[start:i+1]))
    return result


def signed_environment(workflow):
    # Only the reviewed fixed-key step binds these fields. build_records also
    # checks the complete step hash and requires the matching producer record.
    if 'scripts/profile_budget.py signed "$budget"' not in workflow:
        return {}
    inputs = budget_compare.signed_inputs()
    return {"FR29_OTA_DEVICE_ID": inputs["device_id"], "FR29_RELEASE_CLASS": inputs["release_class"]}


def device_windows(lines, receipt, workflow):
    """Bind command headers to the checked workflow even for same-second steps."""
    if __package__:
        from .assurance import commands
    else:
        from assurance import commands
    starts = {"signed": "umask 077", "summaries": 'model="$RUNNER_TEMP/fr80-model/bin/python"',
              "psram": "set -eo pipefail", "digest": "target=thumbv8m.main-none-eabi"}
    source = (acceptance.ROOT/".github/workflows/check.yml").read_text()
    # Match the recorded step at the run's revision, never the directory named by the log.
    legacy_signed = not signed_environment(workflow)
    tests = {}
    for command in rust_commands(source.splitlines()):
        case = command.split()[-1]
        if case in tests:
            raise ValueError("duplicate workflow test")
        tests[case] = command
    if list(tests) != list(ci_cases.CASES):
        raise ValueError("unexpected Rust command inventory")
    groups = [i for i, line in enumerate(lines[:receipt+1]) if line.startswith("##[group]Run ")]
    windows, observed, headers = {}, [], []
    for start, stop in zip(groups, groups[1:]):
        head = lines[start].removeprefix("##[group]Run ")
        if head not in starts.values():
            continue
        end = lines.index("##[endgroup]", start+1, stop)
        block = [re.sub(r"\x1b\[[0-9;]*m", "", line).strip() for line in lines[start+1:end]]
        direct = rust_commands(block)
        if direct:
            keys = [line.split()[-1] for line in direct]
            key = keys[0].rsplit("_", 1)[0]
            expected = [line for case, line in tests.items() if case.rsplit("_", 1)[0] == key]
            if head != "set -eo pipefail" or direct != expected:
                raise ValueError("wrong Rust invocation")
            observed.extend(keys)
        else:
            matches = [k for k, first in starts.items() if first == head and k != "psram"]
            if not matches:
                continue
            key, = matches
        if key in starts:
            expected = commands(key, "", legacy_signed=legacy_signed)
            if [line for line in block if line in expected or "scripts/guide_cases.py --ota " in line] != expected:
                raise ValueError("wrong budget command")
        elif any("scripts/guide_cases.py --ota " in line for line in block):
            raise ValueError("OTA replay in unrelated step")
        if key in windows:
            raise ValueError("duplicate command")
        windows[key] = start, end, stop
        headers.extend(i for i in range(start+1, end) if "scripts/ci_cases.py " in lines[i]
                       or "scripts/guide_cases.py --ota " in lines[i])
    if headers != [i for i, line in enumerate(lines) if "scripts/ci_cases.py " in line
                   or "scripts/guide_cases.py --ota " in line]:
        raise ValueError("unmatched test command")
    if not starts.keys() <= windows.keys() or observed != list(ci_cases.CASES):
        raise ValueError("missing or reordered device command")
    return windows


def action_time(stamp):
    """Order UTC log rows without losing the seventh fractional digit to datetime."""
    match = re.fullmatch(r"([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2})"
                         r"(?:\.([0-9]{1,9}))?(?:Z|\+00:00)", stamp)
    if not match:
        raise ValueError("expected a UTC log timestamp")
    return datetime.fromisoformat(match[1]), (match[2] or "").ljust(9, "0")


# Keep the replay contract independent of the live profile runner. The map
# fixture is a fresh binary in a private temporary directory on every build.
PROFILE_TESTS = {
    "short-tests": "--features ble-central-board,ble-gatt-event-driven --test board_radio",
    "long-tests": "--features ble-central-board,ble-gatt-event-driven,ble-gatt-dle --test board_radio -- --test-threads=8",
    "heartbeat-tests": "--lib",
    "ota-tests": "--features ble-gatt-ota --lib",
    "chip-tests": "--manifest-path ../../Cargo.toml -p fr8026d-chip -p fr802x-common --all-features",
    "backend-tests": "--manifest-path ../fr8029d-bringup/Cargo.toml --features fr8026d-backend,ble-gatt-probe --test board_radio",
    "map-tests": None,
    "product-tests": "--no-default-features --features product-ota --lib",
    "pack-tests": "--features product-tools --bin fr8026d-pack-manifests",
    "scheduler": "--features mic1-acquisition --test board_radio --test mic-session",
    "touch": "--lib --features touchkey-feedback touch_feedback",
    "m4": "--features m4-peripherals,mic1-acquisition",
}


def reject_orphan_tests(lines):
    if any(line.lstrip().startswith(("test ", "test_", "running ")) for line in lines):
        raise ValueError("test output outside its command")


def device_group(lines, commands, checks):
    indexes = [i for i, line in enumerate(lines) if line.startswith(("cargo ", "python3 ", "tclsh "))]
    if [lines[i] for i in indexes] != list(commands):
        raise ValueError("missing or reordered group command")
    reject_orphan_tests(lines[:indexes[0]])
    for start, end, check in zip(indexes, indexes[1:]+[len(lines)], checks, strict=True):
        body = "\n".join(lines[start+1:end])
        if check:
            verify, *args = check
            if verify is evidence.rust:
                ci_cases.inventory(body)
            # analyze() keeps partial model and fault counts on failures.
            if lines[start] not in (MODEL_COMMAND, FAULT_COMMAND):
                verify(body, *args)
        else:
            reject_orphan_tests(lines[start+1:end])


def profile_group(lines, key, profiles):
    header = key+" verified "
    if not lines or not lines[-1].startswith(header):
        raise ValueError("missing terminal profile result")
    profiles.verify(key, lines[-1][len(header):].split())
    commands = [i for i, line in enumerate(lines) if line.startswith("+ ")]
    first = commands[0] if commands else len(lines)
    reject_orphan_tests(lines[:first])
    if profile_replay.records(lines[:first], profiles):
        raise ValueError("orphan profile record")
    expected = profile_replay.contract(key, profiles, PROFILE_TESTS)
    paths = {}
    for start, stop, (invocation, case, records) in zip(commands, commands[1:]+[len(lines)-1], expected, strict=True):
        cmd = lines[start][2:]
        if "{" in cmd or profile_replay.normalize(cmd, paths) != invocation:
            raise ValueError("wrong profile command or flags")
        body = lines[start+1:stop]
        if profile_replay.records(body, profiles) != list(records):
            raise ValueError("wrong or missing profile evidence")
        if case:
            text = "\n".join(body)
            ci_cases.inventory(text)
            profiles.tests(text, tuple(map(len, profiles.CASE_NAMES[case])), case)
        else:
            reject_orphan_tests(body)


def guide_evidence(lines, outside):
    """Match the names actually printed by guide_cases, independent of suite order."""
    pairs = guide_cases.coverage()
    names = [name.rsplit("/", 1)[-1] for group in pairs.values() for name in group]
    if len(set(names)) != len(names):
        raise ValueError("ambiguous guide case names")
    expected = {name+": 1 passed, 0 skipped" for name in names}
    summary = f"{len(pairs)} guides, {len(names)} offline cases"
    checked = f"Verified {len(pairs)} embedded guides offline."
    checker = '"python3" -B scripts/check_skills.py'
    runner = '"python3" -B scripts/guide_cases.py'
    markers = [i for i, line in enumerate(lines) if "embedded guides offline" in line
               or "offline cases" in line or "scripts/guide_cases.py" in line or "scripts/check_skills.py" in line]
    if (markers != [0, 1, 2, len(lines)-1] or
            [lines[i] for i in markers] != [checker, checked, runner, summary]):
        raise ValueError("missing or conflicting guide summary")
    prefixes = tuple(n+":" for n in names)
    if any(line.lstrip().startswith(prefixes) or "embedded guides offline" in line or "offline cases" in line
           or line.strip().endswith(("scripts/guide_cases.py", "scripts/check_skills.py")) for line in outside):
        raise ValueError("guide result outside guide step")
    results = [i for i, line in enumerate(lines)
               if line.lstrip().startswith(prefixes) or re.match(r"^[\w.:]+: \d+ passed,", line.strip())]
    if (len(results) != len(expected) or results[0] <= markers[2] or
            {lines[i] for i in results} != expected):
        raise ValueError("wrong, missing or repeated guide case")
    evidence.reject_failures("\n".join(lines))
    return summary


def device_runs(workflow):
    """Read literal run blocks from the repository's restricted Actions layout."""
    _, body = workflow.split("\n  device-regression:\n")
    job = re.split(r"(?m)^  [a-z-]+:$", body, maxsplit=1)[0]
    result = {}
    for block in re.split(r"(?m)^      - ", job):
        header, separator, command = block.partition("\n        run: ")
        if not separator or header.startswith("name: Require execution receipts\n"):
            continue
        key, = re.findall(r"(?m)^        id: (.+)$", header)
        if key in result:
            raise ValueError("duplicate device run")
        first, _, rest = command.rstrip().partition("\n")
        if first == "|":
            result[key] = [line.removeprefix("          ") for line in rest.splitlines()]
        else:
            result[key] = [first]
    return result


def check_header(lines, start, commands, expected_env=None):
    """Compare the actual script, including indentation, before runner metadata."""
    end = lines.index("##[endgroup]", start+1)
    actual = [re.sub(r"\x1b\[[0-9;]*m", "", line) for line in lines[start+1:end]]
    meta = actual[len(commands):]
    if meta and meta[0].startswith("shell: "):
        meta = meta[1:]
    if (not commands or lines[start] != "##[group]Run "+commands[0] or
            actual[:len(commands)] != commands or (meta and meta[0] != "env:")):
        raise ValueError("log command differs from workflow")
    # The reviewed device jobs set compiler flags inline, never via step
    # metadata. Keep setup-python and other unrelated runner fields valid.
    seen = set()
    for line in meta[1:]:
        field = re.fullmatch(r"  ([^: ]+):.*", line)
        if not field or field[1] in seen:
            raise ValueError("invalid or repeated device environment field")
        name = field[1]
        seen.add(name)
        if expected_env and name in expected_env and line != f"  {name}: {expected_env[name]}":
            raise ValueError("signed build metadata conflicts with the fixed inputs")
        if name in {"RUSTFLAGS", "RUSTUP_TOOLCHAIN", "RUSTC", "RUSTC_WRAPPER",
                    "RUSTC_WORKSPACE_WRAPPER", "CARGO_ENCODED_RUSTFLAGS", "FREERTOS_CLANG"} or (
                name.startswith(("CARGO_BUILD_", "CARGO_TARGET_", "CARGO_PROFILE_"))
                and name != "CARGO_TARGET_DIR"):
            raise ValueError("unexpected device build override")


def device_suites(output, doc, labels, windows, workflow):
    if __package__:
        from .assurance import DEVICE_GROUPS, JOBS, device_profiles
    else:
        from assurance import DEVICE_GROUPS, JOBS, device_profiles
    _, lines, _ = output
    steps = {s["name"]: s for s in doc["steps"]}
    positions = {key: start for key, (start, _, _) in windows.items()}
    job = JOBS["device-regression"]
    profiles = device_profiles.EXPECTED
    markers = [line.split()[0] for line in lines if re.match(r"^\s*(?:"+"|".join(profiles)+r")\s+verified\b", line)]
    if markers != list(profiles) or PROFILE_TESTS.keys() != device_profiles.CASE_NAMES.keys():
        raise ValueError("profile inventory mismatch")
    covered = set()
    for key in (*DEVICE_GROUPS, *profiles):
        start, begin, end = command_span(output, steps[labels[key]], job[key][0], ordered=True)
        positions[key] = start
        body = lines[begin:end]
        evidence.reject_failures("\n".join(body).partition(MODEL_COMMAND)[0] if key == "mh1902t" else "\n".join(body))
        if key in DEVICE_GROUPS:
            device_group(body, DEVICE_GROUPS[key][1], evidence.CHECKS[key])
        else:
            profile_group(body, key, device_profiles)
            covered.update(range(begin, end))
    outside = [line for i, line in enumerate(lines) if i not in covered]
    if profile_replay.records(outside, device_profiles, outside=True):
        raise ValueError("profile evidence outside profile step")
    positions["python_tests"], _ = command_output(output, steps[labels["python_tests"]], job["python_tests"][0])
    start, first, end = command_span(output, steps[labels["guides"]], job["guides"][0], ordered=True)
    positions["guides"] = start
    guides = guide_evidence(lines[first:end], lines[:first]+lines[end:])
    if sorted(positions, key=positions.get) != [k for k in job if k in positions]:
        raise ValueError("out-of-order device steps")
    runs = device_runs(workflow)
    for key, start in positions.items():
        check_header(lines, start, runs[key], signed_environment(workflow) if key == "signed" else None)
    return f"{len(DEVICE_GROUPS)} device groups, {len(profiles)} profiles, {len(PROFILE_TESTS)} profile test commands · {guides}"


def rust_details(output, doc, labels, windows):
    rows, lines, _ = output
    direct = ci_cases.CASES
    # Two receiver commands defer the same pair. Each distinct test must be
    # replayed once, after the last deferral, in the step that builds its images.
    replay = set(guide_cases.OTA["dp"] + guide_cases.OTA["digest"])
    pending = [name for _, _, ignored, _ in direct.values() for name in ignored]
    if set(pending) != replay:
        raise ValueError("unmatched ARM test deferral")
    steps = {step["name"]: step for step in doc["steps"]}
    summaries = [i for i, line in enumerate(lines)
                 if re.match(r"^\w+_\d+ verified\b", line.strip())]
    if [lines[i] for i in summaries] != [ci_cases.summary(case) for case in direct]:
        raise ValueError("missing or conflicting Rust result")
    for key, (start, _, stop) in windows.items():
        step = steps[labels[key]]
        stamps = [row[0] for row in rows[start:stop]]
        times = [action_time(stamp) for stamp in stamps]
        if (not all(in_window(stamp, step) for stamp in stamps)
                or any(a > b for a, b in zip(times, times[1:]))):
            raise ValueError("out-of-order or misplaced command output")
    last, starts = {}, {}
    for (case, expected), index in zip(direct.items(), summaries):
        key = case.rsplit("_", 1)[0]
        start, end, stop = windows[key]
        begin = starts.get(key, end+1)
        if (not begin <= index < stop or ci_cases.inventory("\n".join(lines[begin:index])) != expected):
            raise ValueError("wrong Rust suite or step")
        starts[key] = index+1
        for name in expected[2]:
            last[name] = index
    for key in ("signed", "digest"):
        starts[key] = windows[key][1]+1
    # A failed link or repeat check invalidates the signed step even if other
    # streams still contain two passing OTA cases and all eight measurements.
    evidence.reject_failures("\n".join(lines[starts["signed"]:windows["signed"][2]]))
    for key, begin in starts.items():
        if any(line.lstrip().startswith(("running ", "test ")) for line in lines[begin:windows[key][2]]):
            raise ValueError("unexpected trailing Rust test output")
    # GitHub merges stdout (OTA cases) and stderr (ELF budgets) asynchronously.
    # Bind each stream to the same step, preserving order within OTA stdout.
    # The layout case runs once on signed images and again on the digest manifest.
    ota_steps = {"psram": guide_cases.OTA["dp"], "signed": guide_cases.OTA["signed"],
                 "digest": guide_cases.OTA["digest"] + guide_cases.OTA["manifest"]}
    prefixes = tuple(name+":" for cases in ota_steps.values() for name in cases)
    results = [i for i, line in enumerate(lines) if line.lstrip().startswith(prefixes)]
    if len(results) != sum(map(len, ota_steps.values())):
        raise ValueError("missing or duplicate OTA result")
    for key, cases in ota_steps.items():
        _, end, stop = windows[key]
        indices = [i for i in results if end < i < stop]
        for name, index in zip(cases, indices, strict=True):
            if lines[index] != f"{name}: 1 passed, 0 skipped":
                raise ValueError("wrong OTA result or step")
            if name in last and (index <= last[name] or action_time(rows[index][0]) < action_time(rows[last[name]][0])):
                raise ValueError("OTA replay before last deferral")
    return (f"Rust {len(direct)} commands, {sum(v[1] for v in direct.values())} passed, "
            f"{len(pending)} deferrals · OTA {len(replay)}/{len(replay)} distinct replays")


def workflow_at(revision):
    import subprocess
    if not re.fullmatch("[0-9a-f]{40}", revision):
        raise ValueError("bad historical revision")
    try:
        return subprocess.check_output(["git", "--no-replace-objects", "show", revision+":.github/workflows/check.yml"],
                                       cwd=acceptance.ROOT, stderr=subprocess.DEVNULL, text=True, timeout=10)
    except (OSError, subprocess.SubprocessError):
        raise ValueError("no workflow for this run") from None


def build_records(lines, windows, context, workflow):
    # The workflow at the run's commit determines the evidence format, never
    # the presence or absence of rows in a log.
    prefix = budget_compare.PREFIX
    markers = [i for i, line in enumerate(lines) if line.lstrip().startswith("MoteFrame producer")]
    headers = [i for i, line in enumerate(lines) if "scripts/budget_compare.py" in line]
    if "scripts/budget_compare.py" not in workflow:
        if markers or headers:
            raise ValueError("unexpected producer on a legacy workflow")
        return {}
    fixed_signed = budget_compare.verify_steps(workflow, allow_legacy=True)
    captures = {}
    for step in sorted(set(BUDGET_STEPS.values()), key=lambda k: windows[k][0]):
        start, end, stop = windows[step]
        header, = [i for i in headers if start < i < end]
        index, = [i for i in markers if end < i < stop]
        command = re.sub(r"\x1b\[[0-9;]*m", "", lines[header]).strip()
        primary = re.sub(r"\x1b\[[0-9;]*m", "", lines[start+1]).strip()
        if (primary != lines[start].removeprefix("##[group]Run ") or header != start+2
                or command != budget_compare.invocation(step) or index != end+1
                or not lines[index].startswith(prefix) or len(lines[index]) > 1024):
            raise ValueError("wrong build environment capture")
        record = json.loads(lines[index][len(prefix):], object_pairs_hook=acceptance.unique)
        if (not isinstance(record, dict) or record.keys() != {"step", "producer", "context"} or record["context"] != context
                or record["step"] != step):
            raise ValueError("wrong build identity")
        signed = fixed_signed and step == "signed"
        captures[step] = budget_compare.producer(record["producer"], signed=signed)
        if signed and captures[step]["signed_inputs"] != budget_compare.signed_inputs():
            raise ValueError("wrong signed budget inputs")
    if len(captures) != len(headers) or len(headers) != len(markers):
        raise ValueError("extra build capture")
    return {group: captures[key] for group, key in BUDGET_STEPS.items()}


def budget_details(output, doc, labels, windows, workflow):
    rows, lines, receipt = output
    context = [doc["head_sha"], str(doc["run_id"]), str(doc["run_attempt"])]
    groups = {group: [] for group in acceptance.MATRIX}
    versions, step_tools = {}, {}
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
                or not all(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", v) for v in tools.values())
                or step_tools.setdefault(key, tools) != tools):
            raise ValueError("wrong budget step or toolchain")
        versions[group] = tools
        groups[group].append(image)
    identities = {}
    for group, images in groups.items():
        acceptance.check_rows(group, images, identities=identities)
    producers = build_records(lines, windows, context, workflow)
    proofs = [i for i, line in enumerate(lines)
              if re.sub(r"\x1b\[[0-9;]*m", "", line).lstrip().startswith("MoteFrame Linux signed")]
    if "scripts/release_linux.py budget" in workflow:
        # The container checks its tools again at link time. Bind the eight retained
        # files to the lock and the actual CI revision, independently of row order.
        _, end, stop = windows["signed"]
        proof = release_link.proof(context, release_link.signed_rows(groups["signed"]))
        # These two markers are stdout. The separate ELF measurement stream can interleave.
        first = next((i for i in range(end+1, stop) if lines[i].startswith(guide_cases.OTA["signed"][0]+":")), end)
        if (len(proofs) != 1 or not end+1 < proofs[0] < first or lines[proofs[0]] != proof
                or producers["signed"]["host"] != release_link.LOCK["host"]
                or producers["signed"]["tools"] != release_link.LOCK["tools"]):
            raise ValueError("missing or inconsistent Linux signed build evidence")
    elif proofs:
        raise ValueError("unexpected Linux evidence for the historical workflow")
    result = dict(schema=2, revision=context[0], run=doc["run_id"], attempt=doc["run_attempt"],
                  tools=versions, tool_differences=budget_compare.differences(versions), groups=groups)
    if producers:
        result.update(schema=4 if "signed_inputs" in producers["signed"] else 3, producers=producers)
    return result


def details(folder, doc, name=None, command=None, *, swift=(), python=None, labels=None, budgets=None):
    key = SPECIAL[doc["name"]]
    stage = key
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
            stage = "device Rust/OTA"
            workflow = workflow_at(doc["head_sha"])
            windows = device_windows(output[1], output[2], workflow)
            note += " · " + rust_details(output, doc, labels, windows)
            stage = "device suites"
            note += " · " + device_suites(output, doc, labels, windows, workflow)
            stage = "device ELF budgets"
            archive = budget_details(output, doc, labels, windows, workflow)
            note += f" · {sum(map(len, archive['groups'].values()))} ELF budgets"
            if "producers" not in archive:
                note += " · legacy archive, producer unknown"
            elif any(v["tools"] != archive["tools"][k] for k, v in archive["producers"].items()):
                note += " · producer/checker versions differ"
            if archive["tool_differences"]:
                note += " · groups not directly comparable (different checker versions: " + ", ".join(
                    archive["tool_differences"]) + ")"
        stage = key
        step, = [s for s in doc["steps"] if s["name"] == name]
        if step["conclusion"] == "skipped":
            return False, key+" · skipped"
        run_start, body = command_output(output, step, command)
        if key == "miri" and labels:
            miri_setup(output, doc["steps"], labels["setup"], run_start)
    except (KeyError, ValueError, TypeError, OSError, StopIteration, RecursionError):
        return False, stage+" · unverified step or log identity"
    try:
        if step["status"] == "completed" and step["conclusion"] == "success":
            result = analyze(key, body)
            if key == "mh1902t" and budgets is not None:
                budgets.update(archive)
            return True, result + note
    except (ValueError, IndexError):
        pass
    return False, incomplete(key, body)
