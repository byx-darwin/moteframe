#!/bin/sh
# Run from any directory. Requires the pinned FreeRTOS kernel, pyelftools and Unicorn.
set -eu
cd "$(dirname "$0")"
target=thumbv8m.main-none-eabi
base=${CARGO_TARGET_DIR:-target}/profiles
for profile in heartbeat i2c jedec full; do
    case "$profile" in
        heartbeat) set -- --no-default-features ;;
        i2c|jedec) set -- --no-default-features --features "$profile" ;;
        full) set -- ;; # Original bring-up defaults: I²C and JEDEC.
    esac
    if [ "$profile" = heartbeat ]; then
        for runtime in "" freertos; do
            deps=$(cargo tree --locked --target "$target" "$@" --features "$runtime" -e normal --prefix none --format '{lib}')
            if printf '%s\n' "$deps" | grep -Eq '^(fr8026d_chip|fr802x_common|moteframe_i2c|critical_section)$'; then
                echo "Heartbeat unexpectedly depends on peripherals (features: $runtime)" >&2
                exit 1
            fi
        done
    fi
    dir="$base/$profile"
    cargo build --release --locked --target "$target" --target-dir "$dir" "$@" --bin fr8026d-bare
    cargo build --release --locked --target "$target" --target-dir "$dir" "$@" --features freertos --bin fr8026d-freertos
    elf="$dir/$target/release"
    echo "$profile"
    "${PYTHON:-python3}" check_images.py --profile "$profile" "$elf/fr8026d-bare" "$elf/fr8026d-freertos"
    "${PYTHON:-python3}" check_startup.py --profile "$profile" "$elf/fr8026d-bare" "$elf/fr8026d-freertos"
done
