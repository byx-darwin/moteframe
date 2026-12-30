"""Verify actual unittest execution; ordinary additions do not need a new baseline."""
from collections import Counter
import os
import re
import shutil
import sys
import unittest

REVIEWED = ("skills", "agent_gates", "contract_review", "delivery", "acceptance", "assurance",
            "profiles", "verification", "maintenance", "firmware_budget", "linux_release")
# Use complete test IDs, independent of module discovery and output formatting.
REQUIRED = {
    "test_skills.GuideTests.test_only_visible_guide_entries_count",
    "test_agent_gates.GuideTests.test_exact_case_required",
    "test_contract_review.ReviewTests.test_all_contract_fields_and_unknowns",
    "test_delivery.Delivery.test_missed_ota_case_is_not_success",
    "test_acceptance.GateTests.test_miri_is_offline_and_never_calls_native_build",
    "test_acceptance.PowerTests.test_sleep_race_and_failed_restore",
    "test_assurance.Assurance.test_actual_execution",
    "test_assurance.Assurance.test_device_outcomes_cannot_be_substituted",
    "test_assurance.ProbeAndHistoryTests.test_nonzero_exit_cannot_issue_swift_receipt",
    "test_assurance.ProbeAndHistoryTests.test_product_history_independent_of_framework",
    "test_profiles.IdentityTests.test_framework_history_real_git",
    "test_profiles.IdentityTests.test_history_checks_in_commit_hooks",
    "test_profiles.IdentityTests.test_foreign_history_cannot_prove_an_upgrade",
    "test_profiles.IdentityTests.test_runtime_and_stack_inventory",
    "test_profiles.ProfileTests.test_every_subcase_is_required",
    "test_verification.RustCases.test_dp_matrix_cannot_lose_or_repeat_a_build",
    "test_verification.RustCases.test_dp_loop_body_cannot_ignore_the_selected_profile",
    "test_verification.Attributes.test_explicit_isa_tags",
    "test_verification.Logs.test_full_report_and_fault_skip",
    "test_maintenance.CheckoutTests.test_checkout_must_stay_clean",
    "test_maintenance.ImageAndFeatures.test_isa_contract_by_target",
    "test_maintenance.ImageAndFeatures.test_transitive_feature_change",
    "test_maintenance.ImageAndFeatures.test_default_dependency_activation",
    "test_maintenance.ImageAndFeatures.test_elf_reader_contract",
    "test_maintenance.SwiftEvidence.test_mac_evidence",
    "test_maintenance.PythonTests.test_required_execution",
    "test_maintenance.PythonTests.test_both_jobs_require_test_receipts",
    "test_maintenance.MigrationAndRules.test_build_edges_and_entry_points",
    "test_maintenance.MigrationAndRules.test_policy_inventory",
    "test_verification.Logs.test_archive_rechecks_producer_limits",
    "test_maintenance.MigrationAndRules.test_policy_evidence_routes",
    "test_maintenance.MigrationAndRules.test_strengthening_requires_its_own_evidence",
    "test_maintenance.MigrationAndRules.test_strengthened_rollback_checks_both_histories",
    "test_maintenance.MigrationAndRules.test_private_sources_and_target_moves",
    "test_maintenance.MigrationAndRules.test_link_changes_keep_normative_text",
    "test_maintenance.MigrationAndRules.test_local_outcomes_and_skips",
    "test_maintenance.MigrationAndRules.test_live_guides_link_to_tasks",
    "test_verification.Logs.test_digest_must_describe_one_image",
    "test_verification.Logs.test_contradictory_special_results",
    "test_maintenance.MigrationAndRules.test_fresh_decisions_cannot_move_between_clauses",
    "test_maintenance.MigrationAndRules.test_release_profile_changes",
    "test_maintenance.MigrationAndRules.test_evidence_route_changes",
    "test_maintenance.MigrationAndRules.test_custom_build_profiles",
    "test_maintenance.MigrationAndRules.test_stage_history",
    "test_firmware_budget.BudgetTest.test_missing_service_and_partial_combination_are_rejected",
    "test_verification.Logs.test_prior_attempt_metadata",
    "test_verification.Logs.test_archive_recomputes_free_intervals",
}
SECRET_CASE = "test_secrets.WorktreeScanTests.test_only_public_metadata_in_real_checkouts_is_exempt"
TCL_CASE = "test_assurance.Assurance.test_nor_tail_must_cover_distinct_states"
LOCK_CASE = "test_build_cache.CacheTests.test_busy_or_missing_build_lock_skips_profile"


def fixture_git_env(folder):
    """Keep temporary Git writes isolated even if the delivery reader regresses."""
    env = {k: v for k, v in os.environ.items() if not k.startswith(("GIT_", "GITHUB_"))}
    env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_ALLOW_PROTOCOL="",
               XDG_CONFIG_HOME=os.path.join(folder, ".fixture-config"))
    return env


def inventory(full, *, ci=None):
    required, allowed = set(REQUIRED), set()
    # CI installs the scan tool in the full job and must exercise the Tcl probe.
    local = os.environ.get("GITHUB_ACTIONS") != "true" if ci is None else not ci
    for case, unavailable in [(TCL_CASE, not shutil.which("tclsh")),
                              (SECRET_CASE, not shutil.which("gitleaks")),
                              (LOCK_CASE, sys.platform == "win32")]:
        if full or case == TCL_CASE:
            (allowed if local and unavailable else required).add(case)
    return required, allowed


def summary(lines, full, *, ci):
    """Cross-check the runner and the mandatory-case summary from one command."""
    required, allowed = inventory(full, ci=ci)
    index, = [i for i, line in enumerate(lines) if line.lstrip().startswith("Python cases:")]
    if full and ci:
        launches = [i for i, line in enumerate(lines) if "-m scripts.python_cases" in line]
        if (len(launches) != 1 or launches[0] >= index-3
                or lines[launches[0]] != '"python3" -B -m scripts.python_cases full'):
            raise ValueError("full Python invocation changed")
    outcomes = [i for i, line in enumerate(lines) if re.match(r"^(?:Ran \d+ tests?\b|OK(?:$| \()|FAILED\b)", line.strip())]
    if outcomes != [index-3, index-1]:
        raise ValueError("conflicting unittest outcomes")
    match = re.fullmatch(r"Python cases: ([1-9]\d{0,6}) passed, (\d+) required, (\d+) deferred (.*)", lines[index])
    if not match or index < 3:
        raise ValueError("missing Python case counts")
    passed, mandatory, deferred = map(int, match.groups()[:3])
    skipped = sorted(case for case in allowed if repr(case) in match[4])
    ok = "OK" if not deferred else f"OK (skipped={deferred})"
    if (mandatory != len(required) or passed < mandatory or len(skipped) != deferred
            or repr(skipped) != match[4] or lines[index-2:index] != ["", ok]
            or not re.fullmatch(rf"Ran {passed+deferred} tests in \d+(?:\.\d+)?s", lines[index-3])):
        raise ValueError("Python outcomes disagree")
    return dict(passed=passed, required=mandatory, skipped=skipped, allowed=sorted(allowed))


def name(test):
    return test.id().removeprefix("scripts.tests.")


def collect(suite):
    for item in suite:
        if isinstance(item, unittest.TestSuite):
            yield from collect(item)
        else:
            yield name(item)


class Results(unittest.TextTestResult):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.started = Counter()
        self.passed = Counter()

    def startTest(self, test):
        self.started[name(test)] += 1
        super().startTest(test)

    def addSuccess(self, test):
        self.passed[name(test)] += 1
        super().addSuccess(test)


def verify(suite, required, allowed, stream):
    expected = Counter(collect(suite))
    missing = (required | allowed) - expected.keys()
    if not expected or missing or any(n != 1 for n in expected.values()):
        raise ValueError(f"empty or duplicate Python suite, or missing cases: {sorted(missing)}")
    result = unittest.TextTestRunner(stream=stream, resultclass=Results).run(suite)
    skipped = Counter(name(test) for test, _ in result.skipped)
    if (not result.wasSuccessful() or result.started != expected or result.testsRun != len(expected)
            or result.passed + skipped != expected or skipped.keys() - allowed
            or required - result.passed.keys() or not result.passed):
        raise ValueError(f"unexpected Python outcomes; mandatory cases not passed: {sorted(required-result.passed.keys())}")
    print(f"Python cases: {len(result.passed)} passed, {len(required)} required, "
          f"{len(skipped)} deferred {sorted(skipped)}", file=stream)


def main(mode):
    if not __debug__ or mode not in ("full", "reviewed"):
        raise ValueError("expected an unoptimized full or reviewed run")
    # Do not pass the step receipt to tests, their fixtures or subprocesses.
    output = os.environ.pop("GITHUB_OUTPUT", None)
    os.environ.pop("GITHUB_STEP_SUMMARY", None)
    full = mode == "full"
    loader = unittest.TestLoader()
    suite = (loader.discover("scripts/tests") if full else
             loader.loadTestsFromNames(["scripts.tests.test_"+m for m in REVIEWED]))
    verify(suite, *inventory(full), sys.stderr)
    if output:
        with open(output, "a", encoding="utf-8") as stream:
            print("python=passed", file=stream)


if __name__ == "__main__":
    main(*sys.argv[1:])
