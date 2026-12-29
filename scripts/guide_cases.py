"""Run only reviewed, exact host tests. Markdown is never passed to a shell."""
from pathlib import Path
import argparse
import os
import sys
import unittest
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
# guide, manifest, package, test target, test function, additional Cargo options
CASES = (
    ("architecture", "devices/Cargo.toml", "moteframe-gx112", "temperature",
     "failed_pointer_selection_returns_the_original_error_before_reading", ()),
    ("module-manager", "devices/Cargo.toml", "moteframe-services", "services",
     "permission_conflict_and_uncertain_release",
     ("--no-default-features", "--features", "resources,logging,diagnostics")),
    ("port-contract", "devices/Cargo.toml", "ble-controller", "controller",
     "full_tx_queue_disconnect_and_late_ack_cannot_complete_a_new_write", ()),
    ("sdk-adapter", "devices/Cargo.toml", "mh1902t-chip", "peripherals",
     "bounded_uart_no_implicit_retry", ()),
    ("no-std", "Cargo.toml", "moteframe-core", "faults",
     "uncertain_write_blocks_the_next_operation_and_other_chip_selects", ()),
)


def argv(case):
    _, manifest, package, target, name, flags = case
    return ["cargo", "test", "--frozen", "--manifest-path", manifest, "-p", package,
            *flags, "--test", target, name, "--", "--exact"]


def check_binding(block, command):
    if block.splitlines().count(" ".join(command)) != 1:
        raise ValueError("missing reviewed exact host case")


def verify(name, output):
    results = re.findall(r"^test result: (.*)$", output, re.M)
    progress = f"test {name} has been running for over 60 seconds"
    outcomes = [line for line in output.splitlines()
                if line.startswith("test ") and not line.startswith("test result: ") and line != progress]
    if len(results) != 1 or not re.fullmatch(
        r"ok\. 1 passed; 0 failed; 0 ignored; 0 measured; \d+ filtered out(?:; .*)?", results[0]
    ) or outcomes != [f"test {name} ... ok"]:
        raise ValueError(f"{name}: expected exactly one passing test, no skips")


# The first five bindings remain literal commands in the original guides.
# Each pair exercises the expected behavior and a rejection or fault.
RUST = (
    ("peripheral-drivers", "devices/Cargo.toml", "moteframe-gx112", "temperature",
     "extended_samples_use_the_format_bit_in_the_temperature_word", ()),
    ("board-bringup", "devices/Cargo.toml", "fr8026d-chip", "radio",
     "single_reference_populates_both_phy_banks_without_truncation", ("--features", "radio")),
    ("ble-protocol", "devices/Cargo.toml", "ble-controller", "controller",
     "test_should_reject_stale_work_and_invalidate_inflight_on_disconnect", ()),
    ("flash-storage", "Cargo.toml", "moteframe-storage", "deferred",
     "read_failure_after_commit_stays_pending_then_confirms_without_rewriting", ()),
    ("ota-recovery", "devices/Cargo.toml", "moteframe-ota", "receiver",
     "incomplete_finish_is_rejected_before_a_permissive_installer_can_accept", ()),
    ("display-input", "Cargo.toml", "moteframe-ui", "damage",
     "test_should_reject_short_scratch_and_stop_on_service_failure", ()),
)
COMPANIONS = {
    "architecture": "normal_samples_keep_the_sign_and_sixteenth_degree_resolution",
    "module-manager": "bounded_and_filtered",
    "port-contract": "test_should_retry_full_fifo_and_credit_only_matching_air_ack",
    "sdk-adapter": "sdk_clock_gates_mux_and_divisor",
    "no-std": "selected_operation_flush_release_fault_matrix",
    "peripheral-drivers": "failed_sample_read_discards_partial_data_and_propagates_the_bus_error",
    "board-bringup": "cold_start_requires_undivided_24_mhz_and_apb0",
    "ble-protocol": "completes_one_host_packet_after_both_radio_fragments_are_acknowledged",
    "flash-storage": "active_changes_immediately_and_only_latest_is_written",
    "ota-recovery": "tiny_target_accepts_a_multi_page_write_once_in_single_page_windows",
    "display-input": "test_should_find_exact_damage_without_a_framebuffer",
}
PYTHON = {
    "schematic-reader": ("hardware_review.Extract", "header_and_mcu_same_row_are_separate",
                         "ambiguous_pin_is_not_guessed"),
    "datasheet-extractor": ("hardware_review.Extract", "rotated_labels_and_shared_pad",
                            "hardware_review.Selection.test_split_dp_suffix_not_used_as_d"),
    "circuit-check": ("hardware_review.Compare", "alternatives_do_not_conflict_until_selected",
                      "wrong_bond_mux_or_connector_blocks"),
    "spec-reader": ("product_spec.ProductSpec", "trace_preserves_zero_notes_and_column_order",
                    "formula_is_not_a_verified_value"),
    "bench-workflow": ("bench.Gate", "restore_and_verify_after_transfer",
                       "restore_even_when_install_fails_or_interrupted"),
    "log-analysis": ("bench.Replay", "mac_error_needs_board_decision",
                     "missing_and_duplicate_counter_are_not_zero"),
    "verification": ("firmware_budget.BudgetTest", "absolute_and_relative_limits",
                     "unaccounted_ram_is_rejected"),
}


# The original pair remains stable. These tests directly exercise additional
# obligations that a single peripheral or controller example cannot verify.
MORE_RUST = (
    ("display-input", "Cargo.toml", "moteframe-input", "coordinate_map",
     "each_rotation_maps_all_four_corners_on_a_nonsquare_surface", ()),
    ("display-input", "Cargo.toml", "moteframe-input", "input",
     "touch_full_preserves_release_hold_and_cancel_for_retry", ()),
)
MORE_PYTHON = {
    "architecture": ("boundary.BoundaryTests.test_portable_member_cannot_import_a_device",),
    "module-manager": ("delivery.Delivery.test_order_and_exclusivity",
                       "agent_gates.ImageTests.test_transitive_reenable_reports_path"),
    "no-std": ("portable_modules.ModuleEvidenceTests.test_runtime_rejects_std_or_alloc_via_transitive_features",),
    "port-contract": ("acceptance.PowerTests.test_sleep_race_and_failed_restore",),
    "verification": ("acceptance.ProductTests.test_product_limits_and_reservations",),
}


def coverage():
    result = {}
    for guide, _, package, target, name, _ in CASES + RUST:
        result["embedded-" + guide] = [f"{package}/{target}/{n}" for n in (name, COMPANIONS[guide])]
    for guide, (suite, *names) in PYTHON.items():
        result["embedded-" + guide] = [
            "scripts.tests.test_" + (n if "." in n else f"{suite}.test_{n}") for n in names
        ]
    if (len(result) != len(CASES + RUST) + len(PYTHON)
            or any(len(set(pair)) != 2 for pair in result.values())):
        raise ValueError("duplicate or incomplete guide pair")
    for guide, _, package, target, name, _ in MORE_RUST:
        result["embedded-" + guide].append(f"{package}/{target}/{name}")
    for guide, extra in MORE_PYTHON.items():
        result["embedded-" + guide].extend("scripts.tests.test_" + case for case in extra)
    cases = [case for row in result.values() for case in row]
    if len(set(cases)) != 44 or len(cases) != 44:
        raise ValueError("duplicate or missing guide checks")
    return result


LAYOUT = "release_packager_matches_device_layout_for_all_roles_and_slots"
OTA = {
    "signed": (LAYOUT, "signed_role_images_resume_and_roll_back_in_each_slot"),
    "digest": ("built_images_upgrade_in_both_directions", "built_role_images_update_and_roll_back_in_each_slot"),
    "manifest": (LAYOUT,),
    "dp": ("actual_role_slot_images_resume_and_confirm_or_roll_back",),
}


def run_case(name, command, cwd):
    env = os.environ.copy()
    env.pop("GITHUB_OUTPUT", None)
    # These short, exact host runs need no incremental session on the build volume.
    env["CARGO_INCREMENTAL"] = "0"
    result = subprocess.run(command, cwd=cwd, env=env, text=True, stdout=subprocess.PIPE, timeout=300)
    if result.returncode:
        print(result.stdout, file=sys.stderr)
        raise SystemExit(f"{name}: Cargo failed ({result.returncode})")
    verify(name, result.stdout)
    print(f"{name}: 1 passed, 0 skipped")


def ota(group):
    if __package__:
        from . import device_evidence
    else:
        import device_evidence
    # Keep the actual selection tied to the separately reviewed deferred tests.
    expected = {
        "digest": device_evidence.IMAGES,
        "signed": device_evidence.SIGNED_IMAGES[2:],
        "manifest": (device_evidence.SIGNED_IMAGES[2],),
        "dp": ("actual_role_slot_images_resume_and_confirm_or_roll_back",),
    }
    if not OTA[group] or OTA[group] != expected[group]:
        raise ValueError("unexpected OTA test inventory")
    # The tests themselves load and validate every required image/manifest.
    dp = group == "dp"
    package, target = ("fr8029dp", "ab_ota") if dp else ("fr8029d", "ota_ab")
    feature = "ab-ota" if dp else "ota-ab" if group == "digest" else "ota-release-auth"
    for name in OTA[group]:
        run_case(name, ["cargo", "test", "--frozen", "--features", feature, "--test", target,
                        name, "--", "--ignored", "--exact"],
                 ROOT / "devices/firmware" / (package + "-bringup"))


def check_manifest_fixture():
    # The layout case also passes on signed role images. Require the four
    # non-role payloads from the digest fixture in this directory as well.
    root = Path(os.environ.get("FR29_AB_TEST_IMAGES", ""))
    if not root.is_absolute():
        raise ValueError("expected an absolute digest image directory")
    for runtime in ("bare", "freertos"):
        for slot in ("a", "b"):
            payload = root / f"{runtime}-{slot}.bin"
            if payload.is_symlink() or not payload.is_file() or not payload.stat().st_size:
                raise ValueError("missing digest fixture payload")


def run_ota(group):
    if __package__:
        from .assurance import receipt
    else:
        from assurance import receipt
    if group == "manifest":
        check_manifest_fixture()
    ota(group)
    receipt("ota_" + group)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--ota", choices=OTA)
    args = parser.parse_args()
    if args.ota:
        return run_ota(args.ota)
    pairs = coverage()
    for case in CASES + RUST:
        for name in (case[4], COMPANIONS[case[0]]):
            run_case(name, argv((*case[:4], name, case[5])), ROOT)
    for case in MORE_RUST:
        run_case(case[4], argv(case), ROOT)
    sys.path.insert(0, str(ROOT))
    for names in pairs.values():
        for name in names:
            if not name.startswith("scripts.tests."):
                continue
            suite = unittest.defaultTestLoader.loadTestsFromName(name)
            result = unittest.TestResult()
            suite.run(result)
            if (result.testsRun != 1 or not result.wasSuccessful() or result.skipped
                    or result.expectedFailures or result.unexpectedSuccesses):
                raise SystemExit(f"{name}: expected one successful offline case: {result.errors + result.failures}")
            print(f"{name}: 1 passed, 0 skipped")
    print(f"{len(pairs)} guides, {sum(map(len, pairs.values()))} offline cases")


if __name__ == "__main__":
    main()
    from assurance import receipt
    if len(sys.argv) == 1:
        receipt("guides")
