"""FR8029D T3. Default is read-only. Live mode needs a separately audited lab adapter."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import signal
import subprocess
import time

import bench_stage2 as logs
from bench_logs import replay, require


@contextmanager
def transaction(invoke, check_restore):
    # The installer may have written only part of its overlay.
    try:
        invoke("install")
        yield
    finally:
        invoke("restore")
        check_restore()


def run(archive, live=None):
    result = replay(archive)
    print(json.dumps(result, indent=2), flush=True)
    if live is not None:
        live()


def execute(adapter, runtime, op, work):
    # Wait for the adapter and its debugger to leave before starting recovery.
    # A terminal interrupt must not send a second writer into an active session.
    process = subprocess.Popen([str(adapter), runtime, op], cwd=work, start_new_session=True)
    try:
        code = process.wait(timeout=900)
    except (KeyboardInterrupt, subprocess.TimeoutExpired):
        try:
            os.killpg(process.pid, signal.SIGTERM)
            process.wait(timeout=10)
        except (ProcessLookupError, subprocess.TimeoutExpired):
            pass
        finally:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            process.wait()
        raise
    if code:
        raise subprocess.CalledProcessError(code, op)


def live(archive, adapter, work, runtime, suite="all"):
    import fcntl
    import tempfile

    require(adapter.is_absolute() and adapter.is_file() and os.access(adapter, os.X_OK)
            and archive.resolve() not in adapter.resolve().parents, "separate reviewed adapter required")
    work = work.resolve()
    require(work.is_dir() and work.stat().st_uid == os.getuid()
            and work.stat().st_mode & 0o077 == 0 and not any(work.iterdir())
            and archive.resolve() not in (work, *work.parents), "fresh owner-only lab directory required")
    stages = logs.SUITES[suite]
    lock = Path(tempfile.gettempdir()) / f"moteframe-fr29-{os.getuid()}.lock"
    fd = os.open(lock, os.O_CREAT | os.O_NOFOLLOW | os.O_RDWR, 0o600)
    with os.fdopen(fd, "r+") as handle, (work / "events.jsonl").open("x") as journal:
        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)

        def invoke(op):
            print(runtime, op, flush=True)
            for phase in ("start", "complete"):
                print(json.dumps(dict(time_ns=time.time_ns(), op=op, phase=phase,
                                      runtime=runtime, suite=suite)), file=journal, flush=True)
                if phase == "start":
                    execute(adapter, runtime, op, work)

        invoke("prepare")
        logs.baseline(work, runtime, suite)
        with transaction(invoke, lambda: logs.recovered(work, runtime)):
            for case in stages:
                invoke(case)
                logs.stage(work / runtime, case, stages, suite)
        print(json.dumps(logs.stage2(work, runtime, suite)), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    sub = parser.add_subparsers()
    board = sub.add_parser("live")
    board.add_argument("adapter", type=Path)
    board.add_argument("work", type=Path)
    board.add_argument("runtime", choices=["bare", "freertos"])
    board.add_argument("--suite", choices=logs.SUITES, default="all")
    board.add_argument("--allow-temporary-flash", action="store_true", required=True)
    args = parser.parse_args()
    run(args.archive, (lambda: live(args.archive, args.adapter, args.work, args.runtime, args.suite))
        if hasattr(args, "adapter") else None)
