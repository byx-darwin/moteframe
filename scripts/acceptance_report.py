"""Offline acceptance summary. Only consume local exports, never call a GitHub or device API."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

if __package__:
    from . import ci_details, doctor, python_cases
    from .assurance import JOBS, SWIFT_PASS
    from .check_product import ROOT, fingerprint
    from .contract_review import unique
else:
    import ci_details, doctor, python_cases
    from assurance import JOBS, SWIFT_PASS
    from check_product import ROOT, fingerprint
    from contract_review import unique

LOCAL = ("check", "build", "external-product", "sdk-switch", "sdk-sanitize", "power-replay", "guide-tests",
         "supply-chain", "secrets")
ACTIONS = "https://github.com/byx-darwin/moteframe/actions/runs/"
LIMITS = "Hardware, production SDK qualification and the separate MH1902T P1 remain unverified."


def local():
    """Collect results at one source fingerprint. Keep stdout suitable for a private JSON file."""
    deferred = []
    if not doctor.check(deferred=deferred):
        return False
    versions = doctor.versions()
    before = fingerprint()
    env = dict(os.environ, FREERTOS_KERNEL_DIR=str(doctor.kernel_path()), CARGO_NET_OFFLINE="true", RUSTUP_NO_UPDATE_CHECK="1")
    for key in ("GITHUB_OUTPUT", "GITHUB_STEP_SUMMARY", "MAKEFLAGS", "MFLAGS", "MAKEFILES",
                "GNUMAKEFLAGS", "MAKEOVERRIDES", "MAKELEVEL", "MAKE"):
        env.pop(key, None)
    env.pop("FORCE_COLOR", None)
    env["PYTHON_COLORS"] = "0"
    results, cases = {}, None
    for task in LOCAL:
        command = ["make", "-f", "Makefile", f"PYTHON={sys.executable}", "TARGET=thumbv8m.main-none-eabi", task]
        if task == "check":
            with tempfile.TemporaryFile(mode="w+", encoding="utf-8", errors="replace") as log:
                status = subprocess.run(command, cwd=ROOT, env=env, stdout=sys.stderr, stderr=log).returncode
                log.seek(0)
                lines = log.read().splitlines()
                for line in lines:
                    print(line, file=sys.stderr)
                if not status:
                    try:
                        cases = python_cases.summary(lines, True, ci=False)
                    except ValueError:
                        print("Missing or inconsistent full Python results", file=sys.stderr)
                        status = 1
        else:
            status = subprocess.run(command, cwd=ROOT, env=env, stdout=sys.stderr).returncode
        results[task] = "failed" if status else "passed"
    if before != fingerprint():
        raise ValueError("candidate changed during local checks")
    print(json.dumps(dict(base=before[0], source=before[1], checks=results, tools=versions, python=cases,
                          deferred=deferred, limits=LIMITS)))
    return all(status == "passed" for status in results.values())


def local_details(record):
    tools, deferred, cases = record["tools"], record["deferred"], record["python"]
    if (not isinstance(tools, dict) or tools.keys() != {"python", "rustc", "cargo", "clang"}
            or not all(isinstance(v, str) and re.fullmatch(r"\d+\.\d+\.\d+", v) for v in tools.values())
            or not isinstance(deferred, list) or deferred != [x for x in doctor.OPTIONAL if x in deferred]):
        raise ValueError("invalid local environment")
    notes = ["- Local tools · " + ", ".join(f"{k} {tools[k]}" for k in sorted(tools)),
             "- Deferred prerequisites · " + (", ".join(deferred) or "none")]
    if cases is None and record["checks"]["check"] == "failed":
        return notes + ["- Local Python · unverified"]
    optional = {python_cases.TCL_CASE, python_cases.LOCK_CASE}
    if (not isinstance(cases, dict) or cases.keys() != {"passed", "required", "skipped", "allowed"}
            or type(cases["passed"]) is not int or type(cases["required"]) is not int
            or not isinstance(cases["allowed"], list)
            or cases["allowed"] != sorted(optional.intersection(cases["allowed"]))
            or not isinstance(cases["skipped"], list)
            or not all(isinstance(v, str) and v in cases["allowed"] for v in cases["skipped"])
            or sorted(set(cases["skipped"])) != cases["skipped"]
            or cases["required"] != len(python_cases.inventory(True, ci=True)[0])-len(cases["allowed"])
            or cases["passed"] < cases["required"]):
        raise ValueError("invalid local Python results")
    return notes + [f"- Local Python · {cases['passed']} passed ({cases['required']} required)"
                    f" · {len(cases['skipped'])} skipped" + "".join(" · "+s for s in cases["skipped"])]


def read(path):
    if path.is_symlink() or not path.is_file() or path.stat().st_size > 4*1024*1024:
        raise ValueError("expected a bounded local export")
    return json.loads(path.read_bytes(), object_pairs_hook=unique)


def number(value):
    if type(value) is not int or value <= 0:
        raise ValueError("invalid run, attempt or job")
    return value


def step_names(job):
    workflow = (ROOT/".github/workflows/check.yml").read_text()
    body = re.split(r"^  [a-z-]+:$", workflow.split(f"  {job}:\n", 1)[1], maxsplit=1, flags=re.M)[0]
    pairs = re.findall(r"^      - name: (.*)\n        id: (.+)$", body, re.M)
    if [key for _, key in pairs] != list(JOBS[job]):
        raise ValueError("workflow step inventory differs")
    return [name for name, _ in pairs] + ["Require execution receipts"]


def state(doc):
    # Never interpolate arbitrary export strings into Markdown.
    def label(value):
        return value if isinstance(value, str) and re.fullmatch("[a-z_]{1,32}", value) else "unknown"
    return f"{label(doc.get('status'))}/{label(doc.get('conclusion'))}"


def special_details(folder, doc, wanted, budgets=None):
    job = doc["name"]
    key = ci_details.SPECIAL[job]
    if key == "swift":
        commands = [(name, command, SWIFT_PASS.get(step))
                    for name, (step, (command, _)) in zip(wanted, JOBS[job].items())
                    if step != "checkout"]
        return ci_details.details(folder, doc, swift=commands)
    full = job == "offline-regression"
    py = "portable" if full else "python_tests"
    labels = dict(zip(JOBS[job], wanted))
    return ci_details.details(folder, doc, labels[key], JOBS[job][key][0],
                              labels=labels, budgets=budgets, python=(labels[py], JOBS[job][py][0], full))


def attempt_history(run, folders):
    """Annotate retries with metadata only. Never read a prior job, log or local record."""
    current = number(run["run_attempt"])
    earlier = {}
    for folder in folders:
        previous = read(folder/"run.json")
        if not isinstance(previous, dict):
            raise ValueError("invalid attempt metadata")
        attempt = number(previous["run_attempt"])
        if (attempt >= current or attempt in earlier or number(previous["id"]) != run["id"]
                or any(previous[key] != run[key] for key in ("head_sha", "head_branch", "html_url", "event", "name", "path"))
                or previous["status"] != "completed" or previous["conclusion"] not in (
                    "success", "failure", "cancelled", "timed_out", "neutral", "skipped", "action_required", "stale", "startup_failure")):
            raise ValueError("wrong or duplicate previous attempt")
        earlier[attempt] = previous
    if current == 1:
        return ["- First attempt"]
    notes = [f"- Retry · previous attempts documented {len(earlier)}/{current-1} · "
             f"{current-1-len(earlier)} missing · current attempt alone determines acceptance"]
    notes.extend(f"  - [Attempt {n}]({run['html_url']}/attempts/{n}) · {state(earlier[n])} · metadata only"
                 for n in sorted(earlier))
    return notes


def report(folder, revision, source, branch="main", *, budgets=None, history=()):
    """Check one attempt only. Partial reruns must not borrow a job from a previous attempt."""
    run = read(folder/"run.json")
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9./_-]*", branch) or run.get("head_branch") != branch:
        raise ValueError("wrong push branch")
    run_id, attempt = number(run["id"]), number(run["run_attempt"])
    url = ACTIONS + str(run_id)
    if (run.get("event") != "push" or run["html_url"] != url or run["name"] != "portable-check" or run["path"] != ".github/workflows/check.yml"
            or not re.fullmatch("[a-f0-9]{40}", revision) or run["head_sha"] != revision):
        raise ValueError("expected push evidence for this repository, workflow and checkout")
    lines = [f"## MoteFrame verification · {branch} · {revision}", f"[Run {run_id}, attempt {attempt}]({url}/attempts/{attempt})"]
    passed = run["status"] == "completed" and run["conclusion"] == "success"
    lines.append(f"- Workflow · {state(run)}")
    lines.extend(attempt_history(run, history))
    local_path = folder/"local.json"
    if local_path.exists():
        record = read(local_path)
        if (record["source"] != source or not re.fullmatch("[a-f0-9]{40}", record["base"])
                or record["checks"].keys() != set(LOCAL)):
            raise ValueError("local candidate or task inventory differs")
        failed = [k for k in LOCAL if record["checks"][k] != "passed"]
        passed &= not failed
        lines.append(f"- Local · base {record['base']} · sources {source} · {len(LOCAL)-len(failed)}/{len(LOCAL)} command exits successful")
        lines.extend(local_details(record))
        if failed:
            lines.append("- Failed or unverified locally · " + ", ".join(failed))
    else:
        lines.append("- Local · unverified")
        passed = False
    archive = {}
    ids, verified = set(), set()
    for job in JOBS:
        path = folder/(job+".json")
        if not path.exists():
            lines.append(f"- {job} · unverified")
            passed = False
            continue
        doc = read(path)
        ident = number(doc["id"])
        if (doc.get("head_branch") != branch or doc["name"] != job or doc["workflow_name"] != run["name"] or doc["head_sha"] != revision
                or number(doc["run_id"]) != run_id or number(doc["run_attempt"]) != attempt
                or ident in ids or doc["html_url"] != f"{url}/job/{ident}"):
            raise ValueError("mixed workflow job evidence")
        ids.add(ident)
        steps = doc["steps"]
        skipped = [s["name"] for s in steps if s.get("conclusion") == "skipped"]
        successes = sum(s.get("status") == "completed" and s.get("conclusion") == "success" for s in steps)
        wanted = step_names(job)
        selected = [step["name"] for step in steps if step["name"] in wanted]
        ok = (doc["status"] == "completed" and doc["conclusion"] == "success"
              and successes == len(steps) and selected == wanted)
        note = None
        if job in ci_details.SPECIAL:
            valid, note = special_details(folder, doc, wanted, archive)
            ok &= valid
        if ok:
            verified.add(job)
        passed &= ok
        lines.append(f"- [{job}]({url}/job/{ident}) · {'passed' if ok else 'incomplete or failed'} · "
                     f"{state(doc)} · {successes}/{len(steps)} steps")
        for issue, names in [("missing", [n for n in wanted if n not in selected]),
                             ("skipped", [n for n in wanted if n in skipped]),
                             ("failed or unfinished", [s["name"] for s in steps if s["name"] in wanted
                                                       and s.get("conclusion") not in {"success", "skipped"}])]:
            if names:
                lines.append("  - " + issue + " · " + ", ".join(names))
        if note:
            lines.append("  - " + note)
        if skipped:
            lines.append(f"  - {len(skipped)} steps skipped in total")
        if selected != [n for n in wanted if n in selected]:
            lines.append("  - Duplicate or reordered required steps")
    if local_path.exists():
        for item, job, label in [(doctor.OPTIONAL[2], "device-regression", "QEMU"),
                                 (doctor.OPTIONAL[3], "offline-regression", "Miri")]:
            if item in record["deferred"]:
                lines.append(f"- {label} · deferred locally · CI " + ("verified" if job in verified else "unverified"))
    if passed and budgets is not None:
        budgets.update(archive)
    lines.append(f"- Overall · {'passed' if passed else 'incomplete or failed'}")
    lines.append("- Local task counts are command exits. Python outcomes are listed separately. "
                 "Specialized counts use matched private CI logs.")
    lines.extend(["", LIMITS])
    return "\n".join(lines), passed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["local", "report"])
    parser.add_argument("folder", type=Path, nargs="?")
    parser.add_argument("--branch", default="main", help="required push branch for report (default main)")
    parser.add_argument("--budgets", action="store_true", help="report only: emit verified ELF budget JSON")
    parser.add_argument("--history", type=Path, action="append", default=[],
                        help="report only: folder of an earlier run.json for this run (repeatable)")
    args = parser.parse_args()
    if args.mode == "local" and not args.folder and not args.budgets and not args.history:
        return local()
    if args.mode == "report" and args.folder:
        if subprocess.check_output(["git", "status", "--porcelain", "--untracked-files=all"], cwd=ROOT):
            raise ValueError("use a clean candidate checkout")
        candidate = fingerprint()
        budgets = {}
        text, passed = report(args.folder, *candidate, branch=args.branch, budgets=budgets, history=args.history)
        if candidate != fingerprint():
            raise ValueError("checkout changed during report")
        if args.budgets:
            if not passed or not budgets:
                raise ValueError("unverified budget archive")
            print(json.dumps(budgets, sort_keys=True, indent=2))
        else:
            print(text)
        return passed
    parser.error("use local or report DIRECTORY")


if __name__ == "__main__":
    try:
        sys.exit(0 if main() else 1)
    except (ValueError, KeyError, TypeError, OSError, AttributeError, subprocess.SubprocessError):
        sys.exit("Acceptance summary unverified. Check the source, run and job identities.")
