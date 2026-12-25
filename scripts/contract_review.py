"""Offline review of normalized SDK contracts and observed ownership events."""
import argparse
import json
from pathlib import Path
import re
import sys

FIELDS = ("abi", "unit", "completion", "context", "lifetime", "errors")


def unique(pairs):
    if len(dict(pairs)) != len(pairs):
        raise ValueError("duplicate field")
    return dict(pairs)


def label(value):
    if not isinstance(value, str) or not re.fullmatch(r"[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,79}", value):
        raise ValueError("expected a public identifier")
    return value


def sdk(data):
    """Return field names only. Never echo contract contents."""
    if not isinstance(data, dict) or set(data) != {"before", "after"}:
        raise ValueError("expected two SDK revisions")
    for revision in data.values():
        if not isinstance(revision, dict) or set(revision) != {"version", "operations"}:
            raise ValueError("expected a version and operations")
        label(revision["version"])
        ops = revision["operations"]
        if not isinstance(ops, dict) or not ops:
            raise ValueError("expected operations")
        for name, operation in ops.items():
            label(name)
            if not isinstance(operation, dict) or not operation.keys() <= set(FIELDS):
                raise ValueError("unexpected contract fields")
            for value in operation.values():
                if value is not None and (not isinstance(value, str) or not value.strip()):
                    raise ValueError("expected a nonempty contract value or null")
    old, new = (data[side]["operations"] for side in ("before", "after"))
    report = {"added": sorted(new.keys() - old.keys()), "removed": sorted(old.keys() - new.keys()),
              "changed": {}, "unknown": {}}
    for name in sorted(old.keys() | new.keys()):
        for field in FIELDS:
            left, right = old.get(name, {}).get(field), new.get(name, {}).get(field)
            if (name not in old and right is not None) or (name not in new and left is not None):
                continue
            if left is None or right is None:
                report["unknown"].setdefault(name, []).append(field)
            elif left != right:
                report["changed"].setdefault(name, []).append(field)
    return report


def replay(events):
    """One physical buffer. Each ID encodes a unique session and generation."""
    if not isinstance(events, list) or not events:
        raise ValueError("expected events")
    seen = set()
    owner = None
    late = 0
    for index, event in enumerate(events, 1):
        if not isinstance(event, list) or len(event) != 2:
            raise ValueError("expected event and ticket")
        action, token = event
        label(token)
        if action == "submit" and owner is None and token not in seen:
            owner = token
            seen.add(token)
            terminal = idle = False
        elif action == "ignored" and token in seen and (token != owner or terminal):
            # A deliberately observed, discarded late callback produces no new result.
            late += 1
        elif owner == token and action in ("complete", "cancel", "timeout") and not terminal:
            terminal = True
        elif owner == token and action == "idle" and not idle:
            idle = True
        elif owner == token and action == "release" and terminal and idle:
            owner = None
        else:
            raise ValueError(f"invalid ownership transition at event {index}")
    if owner is not None:
        raise ValueError("unreleased buffer")
    return {"released": len(seen), "ignored": late}


def power(events):
    """Check one shared rail. One transfer per session, one physical DMA channel."""
    if not isinstance(events, list) or not events or events[0] != "on":
        raise ValueError("expected one powered session")
    active, seen, started = set(), set(), set()
    dma = None
    terminal = False
    phase = "ready"
    armed = False
    pending = blocked = ignored = recovered = 0
    for index, event in enumerate(events[1:], 2):
        action, sep, session = label_event(event)
        ready = phase == "ready"
        if armed and action not in ("irq", "blocked", "sleep"):
            raise ValueError(f"missing sleep decision at event {index}")
        if sep:
            if action == "ignored" and session in started and (
                    session != dma or terminal):
                ignored += 1
            elif ready and action == "open" and session not in seen:
                seen.add(session)
                active.add(session)
            elif ready and action == "dma" and session in active and session not in started and dma is None:
                dma, terminal = session, False
                started.add(session)
            elif ready and action == "complete" and session == dma and not terminal:
                terminal = True
            elif ready and action == "idle" and session == dma and terminal:
                dma = None
            elif ready and action == "stop" and session in active:
                active.remove(session)
                if session == dma:
                    terminal = True  # Cancel intent keeps DMA and the rail held until idle.
            else:
                raise ValueError(f"invalid session transition at event {index}")
        elif action == "irq" and phase != "off":
            pending += 1
            if phase == "asleep":
                phase = "restoring"
        elif action == "arm" and phase in ("ready", "failed"):
            armed = True
        elif armed and action in ("sleep", "blocked"):
            can_sleep = ready and dma is None and not pending
            if (action == "sleep") != can_sleep:
                raise ValueError(f"wrong sleep decision at event {index}")
            armed = False
            if can_sleep:
                phase = "asleep"
            else:
                blocked += 1
        elif action == "restore_failed" and phase == "restoring":
            phase = "failed"
        elif action == "restored" and phase in ("restoring", "failed"):
            phase = "ready"
            recovered += 1
        elif action == "ack" and ready and pending:
            pending -= 1
        elif (action == "off" and ready and seen and not active and dma is None
              and not pending and index == len(events)):
            phase = "off"
        else:
            raise ValueError(f"invalid power transition at event {index}")
    if phase != "off":
        raise ValueError("incomplete power recovery")
    return dict(blocked=blocked, ignored=ignored, recovered=recovered, stopped=len(seen))


def label_event(event):
    if not isinstance(event, str):
        raise ValueError("expected power event")
    action, separator, token = event.partition(":")
    if separator:
        label(token)
    return action, separator, token


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["sdk", "replay", "power"])
    parser.add_argument("input", type=Path)
    args = parser.parse_args()
    try:
        path = args.input
        if path.is_symlink() or not path.is_file() or path.stat().st_size > 1048576:
            raise ValueError("invalid input")
        data = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique)
        report = {"sdk": sdk, "replay": replay, "power": power}[args.mode](data)
    except (OSError, ValueError, RecursionError):
        print("invalid review input or ownership sequence", file=sys.stderr)
        return 2
    print(json.dumps(report, sort_keys=True))
    return int(args.mode == "sdk" and any(report.values()))


if __name__ == "__main__":
    sys.exit(main())
