PYTHON ?= python3
TARGET ?= thumbv8m.main-none-eabi

.PHONY: check fmt format lint test doc boundary python-tests build example memory ui-config core-compat i2c-compat portable assets-input device-foundation ui-low-memory packages independent supply-chain secrets hooks-install hooks

check: assurance fmt lint test doc boundary skills python-tests example memory ui-config ui-low-memory core-compat i2c-compat portable assets-input device-foundation packages independent

# Limit debug changes to ordinary Cargo jobs. Resource checks verify the
# original compiler environment and use their own fixed release profiles.
ifneq ($(MOTEFRAME_CHECK_DIR),)
lint test doc example independent: export CARGO_PROFILE_DEV_DEBUG = 1
lint test doc example independent: export CARGO_PROFILE_TEST_DEBUG = 1
lint test doc example independent: export CARGO_INCREMENTAL = 0
endif

.PHONY: cache-report cache-prune-dry cache-prune check-lean
cache-report:
	"$(PYTHON)" -B scripts/build_cache.py report

cache-prune-dry:
	"$(PYTHON)" -B scripts/build_cache.py preview

cache-prune:
	"$(PYTHON)" -B scripts/build_cache.py prune "$$PLAN"

check-lean: export MOTEFRAME_MAKE := $(MAKE)
check-lean:
	"$(PYTHON)" -B scripts/build_cache.py lean "$$MOTEFRAME_MAKE"
ifeq ($(origin PLAN),command line)
	"$(PYTHON)" -B scripts/build_cache.py prune "$$PLAN"
endif

fmt:
	cargo fmt --all -- --check
	cargo fmt --manifest-path devices/runtimes/Cargo.toml --all -- --check

format:
	cargo fmt --all
	cargo fmt --manifest-path devices/runtimes/Cargo.toml --all

lint:
	cargo clippy --manifest-path devices/runtimes/Cargo.toml --frozen --workspace --all-targets -- -D warnings
	cargo clippy --workspace --all-targets --all-features --offline --locked -- -D warnings
	cargo clippy --workspace --lib --all-features --target $(TARGET) --offline --locked -- -D warnings

test:
	cargo test --manifest-path devices/runtimes/Cargo.toml --frozen --workspace
	cargo test --manifest-path devices/runtimes/Cargo.toml --frozen -p moteframe-runtime-freertos --release
	cargo test --manifest-path devices/runtimes/Cargo.toml --frozen -p mh1902t-uart-irq --all-features
	cargo test --manifest-path devices/runtimes/Cargo.toml --frozen -p mh1902t-uart-irq --all-features --release
	cargo test --workspace --all-targets --all-features --offline --locked
	cargo test --workspace --doc --all-features --offline --locked

doc:
	RUSTDOCFLAGS='-D warnings' cargo doc --manifest-path devices/runtimes/Cargo.toml --frozen --workspace --no-deps
	RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --all-features --offline --locked

.PHONY: doctor doctor-strict
doctor:
	"$(PYTHON)" -B scripts/doctor.py

doctor-strict:
	"$(PYTHON)" -B scripts/doctor.py --strict

.PHONY: fr29-combo
fr29-combo:
	"$(PYTHON)" -B scripts/assurance.py fault-replay --seed 0x8029d001 --rounds 8 --threads 8
	"$(PYTHON)" -B scripts/assurance.py fault-replay --seed 0xffffffff --rounds 2 --threads 1

.PHONY: assurance
assurance:
	"$(PYTHON)" -B scripts/assurance.py

.PHONY: skills guide-tests external-product firmware-summary migration-baseline
skills:
	"$(PYTHON)" -B scripts/check_skills.py

guide-tests: skills
	"$(PYTHON)" -B scripts/guide_cases.py

.PHONY: mh1902t-layout
mh1902t-layout:
	"$(PYTHON)" -B -m scripts.layout_probe

external-product:
	"$(PYTHON)" -B scripts/check_product.py

migration-baseline:
	"$(PYTHON)" -B -m scripts.migration_baseline

.PHONY: sdk-switch sdk-sanitize callback-miri power-replay peripheral-summary
sdk-sanitize:
	"$(PYTHON)" -B scripts/sdk_probe.py sanitize

callback-miri:
	"$(PYTHON)" -B scripts/sdk_probe.py miri

power-replay:
	"$(PYTHON)" -B scripts/contract_review.py joint scripts/probes/joint-example.json
	"$(PYTHON)" -B scripts/contract_review.py power scripts/probes/power-example.json
	"$(PYTHON)" -B -m unittest scripts.tests.test_acceptance.PowerTests

.PHONY: sdk-local sdk-fingerprint
sdk-fingerprint:
	"$(PYTHON)" -B scripts/sdk_probe.py fingerprint

sdk-local:
	"$(PYTHON)" -B scripts/sdk_probe.py headers

sdk-switch:
	"$(PYTHON)" -B scripts/delivery.py

peripheral-summary:
	@"$(PYTHON)" -B scripts/profile_budget.py mh

firmware-summary:
	@"$(PYTHON)" -B scripts/acceptance.py services --summary

boundary:
	"$(PYTHON)" scripts/check_boundary.py

python-tests:
	"$(PYTHON)" -B -m scripts.python_cases full

build:
	cargo build --workspace --lib --target $(TARGET) --release --offline --locked

example:
	"$(PYTHON)" -c "from pathlib import Path; Path('target').mkdir(exist_ok=True)"
	cargo run -p moteframe-ui --example offline --offline --locked -- "$(or $(MOTEFRAME_CHECK_DIR),target)/moteframe-demo.ppm"
	"$(PYTHON)" scripts/check_example.py "$(or $(MOTEFRAME_CHECK_DIR),target)/moteframe-demo.ppm"

ui-config:
	"$(PYTHON)" scripts/check_ui_configuration.py
	"$(PYTHON)" scripts/check_ui_memory.py

core-compat:
	"$(PYTHON)" scripts/check_core_compatibility.py

i2c-compat:
	"$(PYTHON)" scripts/check_i2c_compatibility.py

ui-low-memory:
	"$(PYTHON)" scripts/check_ui_low_memory.py

portable:
	"$(PYTHON)" scripts/check_portable_modules.py

assets-input:
	"$(PYTHON)" scripts/check_assets_input.py

device-foundation:
	"$(PYTHON)" scripts/check_device_foundation.py

packages:
	"$(PYTHON)" scripts/check_packages.py

memory:
	"$(PYTHON)" scripts/check_memory.py

independent:
	cargo test --manifest-path crates/moteframe-core/Cargo.toml --all-targets --offline --locked
	cargo test --manifest-path crates/moteframe-display/Cargo.toml --all-targets --offline --locked
	cargo test --manifest-path crates/moteframe-ui/Cargo.toml --all-targets --offline --locked
	cargo test --manifest-path crates/moteframe-i2c/Cargo.toml --all-targets --offline --locked
	cargo test --manifest-path crates/moteframe-storage/Cargo.toml --all-targets --offline --locked
	cargo test --manifest-path crates/moteframe-ble/Cargo.toml --all-targets --offline --locked
	cargo test --manifest-path crates/moteframe-assets/Cargo.toml --all-targets --offline --locked
	cargo test --manifest-path crates/moteframe-input/Cargo.toml --all-targets --offline --locked

.PHONY: firmware-budget
firmware-budget:
	@"$(PYTHON)" -B scripts/acceptance.py services

supply-chain:
	cargo deny --offline --locked check --disable-fetch
	@set -e; for manifest in devices/Cargo.toml devices/runtimes/Cargo.toml devices/firmware/*/Cargo.toml; do \
		echo "Auditing $$manifest"; \
		cargo deny --manifest-path "$$manifest" --offline --locked check --config devices/deny.toml --disable-fetch; \
	done
	@set -e; for manifest in examples/*/Cargo.toml; do \
		echo "Auditing $$manifest"; \
		cargo deny --manifest-path "$$manifest" --offline --locked check --config deny.toml --disable-fetch; \
	done
	@"$(PYTHON)" -B scripts/assurance.py audit-passed

secrets:
	"$(PYTHON)" scripts/check_secrets.py

hooks-install:
	pre-commit install --hook-type pre-commit --hook-type commit-msg

hooks:
	"$(PYTHON)" -c "import subprocess; files = subprocess.check_output(['git', 'ls-files', '--cached', '--others', '--exclude-standard', '-z']).decode().split('\0'); subprocess.run(['pre-commit', 'run', '--files'] + [f for f in files if f], check=True)"
