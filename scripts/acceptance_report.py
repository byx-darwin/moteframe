"""Offline acceptance summary. Only consume local exports, never call a GitHub or device API."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys

if __package__:
    from . import ci_details, doctor
    from .assurance import JOBS, SWIFT_PASS
    from .check_product import ROOT, fingerprint
    from .contract_review import unique
else:
    import ci_details, doctor
    from assurance import JOBS, SWIFT_PASS
    from check_product import ROOT, fingerprint
    from contract_review import unique

LOCAL = ("check", "build", "external-product", "sdk-switch", "sdk-sanitize", "power-replay", "guide-tests",
         "supply-chain", "secrets")
ACTIONS = "https://github.com/byx-darwin/moteframe/actions/runs/"
LIMITS = "Hardware, production SDK qualification and the separate MH1902T P1 remain unverified."


def local():
    """Collect results at one source fingerprint. Keep stdout suitable for a private JSON file."""
    if not doctor.check():
        return False
    before = fingerprint()
    env = dict(os.environ, FREERTOS_KERNEL_DIR=str(doctor.kernel_path()), CARGO_NET_OFFLINE="true", RUSTUP_NO_UPDATE_CHECK="1")
    for key in ("GITHUB_OUTPUT", "GITHUB_STEP_SUMMARY", "MAKEFLAGS", "MFLAGS", "MAKEFILES",
                "GNUMAKEFLAGS", "MAKEOVERRIDES", "MAKELEVEL", "MAKE"):
        env.pop(key, None)
    results = {}
    for task in LOCAL:
        status = subprocess.run(["make", "-f", "Makefile", f"PYTHON={sys.executable}", "TARGET=thumbv8m.main-none-eabi", task],
                                cwd=ROOT, env=env, stdout=sys.stderr).returncode
        results[task] = "failed" if status else "passed"
    if before != fingerprint():
        raise ValueError("candidate changed during local checks")
    print(json.dumps(dict(base=before[0], source=before[1], checks=results, limits=LIMITS)))
    return all(status == "passed" for status in results.values())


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


def special_details(folder, doc, wanted):
    job = doc["name"]
    key = ci_details.SPECIAL[job]
    if key == "swift":
        commands = [(name, command, SWIFT_PASS.get(step))
                    for name, (step, (command, _)) in zip(wanted, JOBS[job].items())
                    if step != "checkout"]
        return ci_details.details(folder, doc, swift=commands)
    return ci_details.details(folder, doc, wanted[list(JOBS[job]).index(key)], JOBS[job][key][0])


def report(folder, revision, source, branch="main"):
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
    local_path = folder/"local.json"
    if local_path.exists():
        record = read(local_path)
        if (record["source"] != source or not re.fullmatch("[a-f0-9]{40}", record["base"])
                or record["checks"].keys() != set(LOCAL)):
            raise ValueError("local candidate or task inventory differs")
        failed = [k for k in LOCAL if record["checks"][k] != "passed"]
        passed &= not failed
        lines.append(f"- Local · base {record['base']} · sources {source} · {len(LOCAL)-len(failed)}/{len(LOCAL)} command exits successful")
        if failed:
            lines.append("- Failed or unverified locally · " + ", ".join(failed))
    else:
        lines.append("- Local · unverified")
        passed = False
    ids = set()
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
            valid, note = special_details(folder, doc, wanted)
            ok &= valid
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
    lines.append(f"- Overall · {'passed' if passed else 'incomplete or failed'}")
    lines.append("- Local counts cover command exits only. Review logs for internal skips. "
                 "Specialized counts use matched private CI logs.")
    lines.extend(["", LIMITS])
    return "\n".join(lines), passed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["local", "report"])
    parser.add_argument("folder", type=Path, nargs="?")
    parser.add_argument("--branch", default="main", help="required push branch for report (default main)")
    args = parser.parse_args()
    if args.mode == "local" and not args.folder:
        return local()
    if args.mode == "report" and args.folder:
        if subprocess.check_output(["git", "status", "--porcelain", "--untracked-files=all"], cwd=ROOT):
            raise ValueError("use a clean candidate checkout")
        candidate = fingerprint()
        text, passed = report(args.folder, *candidate, branch=args.branch)
        if candidate != fingerprint():
            raise ValueError("checkout changed during report")
        print(text)
        return passed
    parser.error("use local or report DIRECTORY")


if __name__ == "__main__":
    try:
        sys.exit(0 if main() else 1)
    except (ValueError, KeyError, TypeError, OSError, AttributeError, subprocess.SubprocessError):
        sys.exit("Acceptance summary unverified. Check the source, run and job identities.")
