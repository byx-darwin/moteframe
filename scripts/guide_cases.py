"""Run only reviewed, exact host tests. Markdown is never passed to a shell."""
from pathlib import Path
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
    if len(results) != 1 or not re.fullmatch(
        r"ok\. 1 passed; 0 failed; 0 ignored; 0 measured; \d+ filtered out(?:; .*)?", results[0]
    ) or output.splitlines().count(f"test {name} ... ok") != 1:
        raise ValueError(f"{name}: expected exactly one passing test, no skips")


def main():
    for case in CASES:
        result = subprocess.run(argv(case), cwd=ROOT, text=True, stdout=subprocess.PIPE, timeout=300)
        name = case[4]
        if result.returncode:
            raise SystemExit(f"{name}: Cargo failed ({result.returncode})")
        verify(name, result.stdout)
        print(f"{case[0]}: 1 passed, 0 skipped ({name})")


if __name__ == "__main__":
    main()
