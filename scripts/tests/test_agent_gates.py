"""Negative controls for the offline guide, product and image gates."""
import os
import unittest
import tempfile
import subprocess
import sys
from pathlib import Path
from unittest.mock import patch

from devices.scripts import firmware_budget as budget
from scripts import check_skills, guide_cases, check_product


TOOLS = {k: "1.2.3" for k in ("rustc", "cargo", "clang", "rust-lld")}


class ImageTests(unittest.TestCase):
    def test_transitive_reenable_reports_path(self):
        graph = "0fw v1|\n1driver v1|\n2moteframe-services v1|logging"
        with self.assertRaisesRegex(ValueError, "fw -> driver -> moteframe-services"):
            budget.service_paths(graph, ())
        with self.assertRaises(ValueError):
            budget.service_paths(graph, ("diagnostics",))

    def test_unified_feature_lists_every_branch_and_activation(self):
        graph = ("0fw v1|resources\n1moteframe-services v1|resources,logging\n"
                 "1driver v1|\n2moteframe-services v1|resources,logging (*)")
        with patch.object(subprocess, "check_output", side_effect=[graph, 'driver feature "logging"']) as run:
            with self.assertRaises(ValueError) as caught:
                budget.resolved_services(["cargo", "tree"], {}, ("resources",))
            self.assertIn("fw -> driver -> moteframe-services", str(caught.exception))
            self.assertIn('driver feature "logging"', str(caught.exception))
            self.assertIn("normal,features", run.call_args.args[0])

    def test_summary_lists_diagnostic_region(self):
        rows = [dict(chip="fr8029d", runtime=rt, services=opts, storage="Flash", load=1,
                     delta_load=0, static=1, delta_static=0, msp=1, task_stacks=0,
                     reserved_diagnostics=256, ram=dict(free=32, largest_gap=16), sha256="b"*64, payload_sha256="a"*64)
                for rt in ("bare", "freertos") for opts in budget.PROFILES]
        report = budget.summary(rows, ["fr8029d"], TOOLS)
        self.assertEqual(report.count("| 256 |"), 16)
        self.assertEqual(report.count("b"*64), 16)
        for key in TOOLS:
            self.assertIn(key + " 1.2.3", report)
            with self.assertRaises(ValueError):
                budget.summary(rows, ["fr8029d"], {k:v for k,v in TOOLS.items() if k != key})
        for digest in ("", "b"*63, "x"*64):
            with self.assertRaisesRegex(ValueError, "digest"):
                budget.summary([dict(rows[0], sha256=digest), *rows[1:]], ["fr8029d"], TOOLS)
        with self.assertRaises(ValueError):
            budget.summary(rows[:-1] + [rows[0]], ["fr8029d"], TOOLS)

    def test_missing_duplicate_and_extra_features(self):
        root = "0fw v1|resources\n"
        provider = "1moteframe-services v1|resources\n"
        self.assertEqual(budget.service_paths(root + provider, ("resources",)), ["fw -> moteframe-services"])
        for invalid in ("", root, root + provider + provider.replace("v1", "v2"),
                        root + provider.rstrip() + ",logging", "0fw v1|\n" + provider,
                        "0fw v1|ble-gatt-dual,ble-gatt-peripheral\n"):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                budget.service_paths(invalid, ("resources",) if "resources" in invalid else ())

    def test_retained_symbols_must_match(self):
        for options, board, boot in [((), 12, 0), ((), 0, 16), (("resources",), 0, 0),
                                     (("logging",), 0, 16), (("diagnostics",), 12, 16)]:
            with self.assertRaises(ValueError):
                budget.check_symbols(options, board, boot)
        budget.check_symbols(budget.FEATURES, 12, 48)

    def test_summary_cannot_omit_images(self):
        with self.assertRaises(ValueError):
            budget.summary([], ["fr8026d"], TOOLS)


class GuideTests(unittest.TestCase):
    def test_exact_case_required(self):
        good = "test expected ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out"
        guide_cases.verify("expected", good)
        for wrong in ["", good.replace("expected", "other"), good.replace("1 passed", "0 passed"),
                      good.replace("0 ignored", "1 ignored"), good + "\n" + good]:
            with self.assertRaises(ValueError):
                guide_cases.verify("expected", wrong)

    def test_guide_cannot_replace_approval(self):
        with self.assertRaises(ValueError):
            guide_cases.check_binding("cargo test --test controller other -- --exact",
                                      ["cargo", "test", "--test", "controller", "expected", "--", "--exact"])

    def test_resource_changes_break_lock(self):
        root = Path(check_skills.__file__).resolve().parents[1]
        hashes = check_skills.resource_hashes(root)
        self.assertIn("scripts/guide_cases.py", hashes)
        self.assertIn("devices/firmware/fr8029dp-bringup/tests/product-link/Cargo.toml", hashes)
        with patch.object(check_skills, "resource_hashes", return_value={}), \
                patch.object(check_skills, "commands"), patch.object(check_skills, "metadata", return_value={}):
            with self.assertRaisesRegex(ValueError, "drift"):
                check_skills.verify_lock(root, check_skills.candidate(root))

    def test_product_rejects_unexpected_dependencies(self):
        with self.assertRaises(ValueError):
            check_product.check_features("external-services v0.1.0|\nmoteframe-services v0.1.0|logging", ())

    @unittest.skipIf(sys.version_info < (3, 11), "external link requires Python 3.11")
    def test_external_lock_only_allows_removal(self):
        with tempfile.TemporaryDirectory() as tmp:
            source, derived = Path(tmp) / "original", Path(tmp) / "derived"
            package = '[[package]]\nname="fixture"\nversion="1"\nchecksum="a"\n'
            source.write_text(package + package.replace("fixture", "unused"))
            derived.write_text(package)
            check_product.check_lock_subset(source, derived)
            for change in (package.replace('"a"', '"b"'), package.replace('"1"', '"2"')):
                derived.write_text(change)
                with self.assertRaises(ValueError):
                    check_product.check_lock_subset(source, derived)

    def test_arbitrary_build_failure_cannot_confirm_a_conflict(self):
        for rc in (0, 101):
            with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess(
                    [], rc, stderr="unrelated build failure")), self.assertRaises(ValueError):
                check_product.check_conflict(".", {})

    def test_conflict_is_injected_in_the_independent_product(self):
        with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess(
                [], 101, stderr="select exactly one FR8029DP GATT qualification profile")) as run:
            check_product.check_conflict("external", {})
            self.assertIn("peripheral,dual", run.call_args.args[0])
            self.assertNotIn("--manifest-path", run.call_args.args[0])
            self.assertEqual(run.call_args.kwargs["cwd"], "external")

    def test_pinned_checkout_rejects_drift(self):
        revision = "a" * 40
        with patch.object(subprocess, "check_output", return_value=b""):
            check_product.check_revision(revision, revision)
            with self.assertRaises(ValueError):
                check_product.check_revision(revision, revision[:7])
        with patch.object(subprocess, "check_output", return_value=b" M modified"):
            with self.assertRaises(ValueError):
                check_product.check_revision(revision, revision)

    def test_pinned_checkout_must_stay_clean(self):
        revision = "b" * 40
        with patch.dict(os.environ, MOTEFRAME_PRODUCT_REVISION=revision), \
                patch.object(check_product, "fingerprint", return_value=(revision, "unchanged")), \
                patch.object(check_product, "check_revision", side_effect=[None, ValueError("mode changed")]), \
                patch.object(check_product, "host_product"), patch.object(check_product, "arm_product"), \
                patch.object(check_product, "mh_product"), patch.object(check_product, "check_conflict"), \
                patch.object(subprocess, "check_output", return_value="toolchain"), \
                patch.object(subprocess, "run") as launch, \
                self.assertRaisesRegex(ValueError, "mode changed"):
            check_product.main()
        probe = [sys.executable, "-B", "-m", "scripts.layout_probe"]
        self.assertEqual([call.args[0] for call in launch.call_args_list],
                         [probe, [*probe, "--qspi-read"], [*probe, "--qspi-model"], [*probe, "--ota"],
                          [sys.executable, "-B", "-m", "scripts.boot_probe"],
                          [sys.executable, "-B", "-m", "scripts.sram_probe"]])
        for call in launch.call_args_list:
            self.assertTrue(call.kwargs["check"])
            self.assertEqual(call.kwargs["env"]["CARGO_NET_OFFLINE"], "true")

    def test_skip_pass_and_failure_are_distinct(self):
        for status in ("ignored", "FAILED"):
            with self.assertRaises(ValueError):
                guide_cases.verify("case", f"test case ... {status}")
