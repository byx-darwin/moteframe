"""Independent synthetic wire traces. Numbers are model fields, never MMIO."""
from dataclasses import dataclass
from enum import IntEnum
import struct

# start, ticks, steps, policy, length, 16 observations of 5 words each.
INPUT_BYTES = 85 * 4
REPORT_BYTES = 10 * 4
ID = 0x135AEF
IDLE = (1, 1, 0, 0, 0)


class Reason(IntEnum):
    """Wire result codes defined independently of the ARM implementation."""
    OK = 0
    BASELINE = 1
    INVALID_ID = 3
    UNKNOWN_ID = 4
    UNSUPPORTED_STATUS = 5
    STATUS = 6
    IDENTITY = 7
    BUDGET = 10
    ADMISSION_TIMEOUT = 11
    CACHE_TIMEOUT = 12
    CONTROLLER_TIMEOUT = 13
    COMPLETION_TIMEOUT = 14
    FLASH_TIMEOUT = 15
    OWNERSHIP = 16
    CACHE = 17
    FIFO = 18
    CONTROLLER = 19
    INVALID_LENGTH = 22


@dataclass(frozen=True)
class Case:
    name: str
    request: bytes
    expected: bytes


def trace(identity=ID, sr1=4, sr2=2, *, initially_busy=False):
    """First SR1 and ID, strict SR1 and ID, SR2, final SR1, then drain."""
    samples = []
    initial = ((0x805, sr1 | 1),) if initially_busy else ()
    checks = ((0x805, sr1), (0x189F, identity)) * 2 + ((0x835, sr2), (0x805, sr1))
    for tag, (frame, data) in enumerate(initial + checks, 1):
        samples.extend((IDLE, (9, 0, tag, frame, data)))
    return samples + [IDLE]


def case(name, samples, code, *, observed, issued, seen=ID, status=0, capacity=0,
         ticks=32, steps=32, policy=1, declared=None):
    length = len(samples) if declared is None else declared
    request = [0xFFFF_FFFA, ticks, steps, policy, length]
    request.extend(word for row in samples for word in row)
    request = struct.pack("<85I", *request, *([0] * (85 - len(request))))
    expected = struct.pack("<10I", 0x53494D31, code, int(seen is not None), seen or 0,
                           status, capacity, 256 if capacity else 0, 4096 if capacity else 0,
                           observed, issued)
    return Case(name, request, expected)


def cases():
    good = trace()
    yield case("reviewed", good, Reason.OK, observed=13, issued=6,
               status=0x204, capacity=524288, ticks=13, steps=13)
    yield case("other-profile", trace(0x12ACC8, 0, 0x42), Reason.OK, observed=13, issued=6,
               seen=0x12ACC8, status=0x4200, capacity=262144)
    yield case("unapproved-mode", good, Reason.BASELINE, observed=0, issued=0, seen=None, policy=0)
    yield case("zero-budget", good, Reason.BUDGET, observed=0, issued=0, seen=None, steps=0)
    yield case("ambiguous-clock", good, Reason.BUDGET, observed=0, issued=0, seen=None, ticks=1 << 31)
    yield case("wip-released", trace(initially_busy=True), Reason.OK, observed=15, issued=7,
               status=0x204, capacity=524288, ticks=15, steps=15)
    yield case("busy-with-write-enable", [IDLE, (9, 0, 1, 0x805, 7)], Reason.STATUS,
               observed=2, issued=1, seen=None)
    yield case("deadline-before-first-id", good, Reason.COMPLETION_TIMEOUT,
               observed=3, issued=2, seen=None, ticks=3)
    yield case("oversize", [], Reason.INVALID_LENGTH, observed=0, issued=0, seen=None, declared=17)
    yield case("empty-catalog", good, Reason.UNKNOWN_ID, observed=4, issued=2, policy=2)
    for name, identity, reason in [
        ("all-zero", 0, Reason.INVALID_ID), ("floating", 0xFFFFFF, Reason.INVALID_ID),
        ("reversed", 0xEF5A13, Reason.UNKNOWN_ID), ("unknown-vendor", 0x135A20, Reason.UNKNOWN_ID),
        ("unknown-type", 0x135BEF, Reason.UNKNOWN_ID), ("density", 0x145AEF, Reason.UNKNOWN_ID),
        ("mode-conflict", 0x1320C2, Reason.UNSUPPORTED_STATUS),
    ]:
        yield case(name, trace(identity), reason, observed=4, issued=2, seen=identity)
    # A compatibility retest never changes the first observation.
    for name, index, data, reason in [
        ("wel", 1, 6, Reason.STATUS), ("invalid-sr1", 1, 255, Reason.STATUS),
        ("policy", 1, 0, Reason.STATUS), ("busy-again", 5, 5, Reason.STATUS),
        ("swapped-id", 7, 0x12ACC8, Reason.IDENTITY), ("protection", 9, 0, Reason.STATUS),
        ("late-wel", 11, 6, Reason.STATUS),
    ]:
        samples = good.copy()
        samples[index] = (*samples[index][:4], data)
        length = 4 if name == "policy" else index + 1
        yield case(name, samples, reason, observed=length, issued=length // 2,
                   seen=ID if length >= 4 else None)
    yield case("no-drain", good[:-1], Reason.CONTROLLER, observed=12, issued=6)
    yield case("tick-deadline", good, Reason.COMPLETION_TIMEOUT, observed=9, issued=5, ticks=9)
    yield case("step-limit", good, Reason.ADMISSION_TIMEOUT, observed=8, issued=4, steps=8)
    yield case("no-final-issue", good, Reason.ADMISSION_TIMEOUT, observed=9, issued=4, steps=9)
    yield case("wip", [IDLE, (9, 0, 1, 0x805, 5)] + good, Reason.FLASH_TIMEOUT,
               observed=2, issued=1, seen=None, steps=2)
    for name, flag, reason, at in [("cache", 3, Reason.CACHE_TIMEOUT, 0),
                                   ("active", 5, Reason.CONTROLLER_TIMEOUT, 3),
                                   ("drain", 3, Reason.CACHE_TIMEOUT, 12)]:
        samples = good[:at] + [(flag, 0, 0, 0, 0)] * 3 + good[at:]
        yield case(name + "-stuck", samples, reason, observed=at + 3, issued=(at + 1) // 2,
                   seen=ID if at >= 4 else None, steps=at + 3)
        yield case(name + "-released", samples, Reason.OK, observed=16, issued=6,
                   status=0x204, capacity=524288)
    for name, at, row, reason in [
        ("old-done", 0, good[1], Reason.CONTROLLER), ("duplicate", 4, good[3], Reason.CONTROLLER),
        ("late-duplicate", 12, good[11], Reason.CONTROLLER), ("stale-tag", 5, good[1], Reason.CONTROLLER),
        ("fifo", 7, (25, 0, 4, 0x189F, ID), Reason.FIFO),
        ("lost-owner", 3, (8, 0, 2, 0x189F, ID), Reason.OWNERSHIP),
        ("cache-error", 10, (33, 0, 0, 0, 0), Reason.CACHE),
        ("controller", 2, (65, 0, 0, 0, 0), Reason.CONTROLLER),
        ("ownership-race", 8, (1, 0, 0, 0, 0), Reason.OWNERSHIP),
        ("cache-race", 4, (1, 3, 0, 0, 0), Reason.CACHE),
        ("wrong-width", 3, (9, 0, 2, 0x89F, ID), Reason.CONTROLLER),
        ("nonread", 1, (9, 0, 1, 0x806, 4), Reason.CONTROLLER),
        ("excess-data", 3, (9, 0, 2, 0x189F, ID | 0xFF000000), Reason.CONTROLLER),
    ]:
        samples = good.copy()
        samples[at] = row
        yield case(name, samples, reason, observed=at + 1, issued=(at + 1) // 2,
                   seen=ID if at >= 4 else None)


def check_report(item, actual):
    if actual != item.expected:
        raise ValueError(f"unexpected diagnostic result or side effects for {item.name}")
