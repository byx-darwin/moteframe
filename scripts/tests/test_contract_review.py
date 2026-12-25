import copy
import json
from pathlib import Path
import subprocess
import sys
import unittest

from scripts import contract_review as review

ROOT = Path(__file__).resolve().parents[2]


class ReviewTests(unittest.TestCase):
    def test_all_contract_fields_and_unknowns(self):
        record = dict(version="v1", operations={"read": dict.fromkeys(review.FIELDS, "original")})
        pair = {"before": record, "after": copy.deepcopy(record)}
        self.assertFalse(any(review.sdk(pair).values()))
        for field in review.FIELDS:
            op = pair["after"]["operations"]["read"]
            op[field] = "changed"
            self.assertEqual(review.sdk(pair)["changed"], {"read": [field]})
            del op[field]
            self.assertEqual(review.sdk(pair)["unknown"], {"read": [field]})
            op[field] = "original"
        pair["after"]["operations"] = {"write": {}}
        self.assertEqual(review.sdk(pair)["added"], ["write"])
        self.assertEqual(review.sdk(pair)["removed"], ["read"])
        self.assertEqual(review.sdk(pair)["unknown"], {"write": list(review.FIELDS)})

    def test_bad_contract_is_not_equal(self):
        with self.assertRaises(ValueError):
            json.loads('{"abi":1,"abi":2}', object_pairs_hook=review.unique)
        for bad in [None, [], {}, {"before": {}, "after": {}},
                    dict.fromkeys(("before", "after"), dict(version="1", operations={"read": {"typo": "x"}}))]:
            with self.assertRaises(ValueError):
                review.sdk(bad)

    def test_release_requires_terminal_and_idle(self):
        for cause in ("cancel", "timeout", "complete"):
            events = [["submit", "A"], [cause, "A"], ["idle", "A"], ["release", "A"]]
            self.assertEqual(review.replay(events)["released"], 1)
            invalid = [events[:2], events[:2]+events[3:], events[:1]+events[2:],
                       events+events, events+[events[-1]], events[:2]+[["complete", "A"]],
                       events[:2]+[["submit", "B"]], events+[["submit", "B"], ["complete", "A"],
                                                               ["idle", "B"], ["release", "B"]]]
            for sequence in invalid:
                with self.assertRaises(ValueError):
                    review.replay(sequence)

    def test_malformed_is_distinct_from_contract_drift(self):
        proc = subprocess.run([sys.executable, "-B", "scripts/contract_review.py", "sdk",
                               "scripts/probes/replay-example.json"],
                              cwd=ROOT, text=True, capture_output=True)
        self.assertEqual(proc.returncode, 2)
        self.assertEqual(proc.stdout, "")

    def test_public_fixtures(self):
        for mode, expected in (("sdk", 1), ("replay", 0)):
            proc = subprocess.run([sys.executable, "-B", "scripts/contract_review.py", mode,
                                   f"scripts/probes/{mode}-example.json"],
                                  cwd=ROOT, text=True, capture_output=True)
            self.assertEqual(proc.returncode, expected, proc.stderr)
            result = json.loads(proc.stdout)
            if mode == "sdk":
                self.assertEqual(result["changed"], {"read": ["unit", "context"]})
                self.assertEqual(result["unknown"], {"read": ["lifetime"]})
            else:
                self.assertEqual(result, {"ignored": 1, "released": 2})
