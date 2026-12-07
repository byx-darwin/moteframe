#!/bin/sh
# Apply machine outlining only to the selected final BLE binary.
set -eu
manifest="$(dirname "$0")/Cargo.toml"
binary=fr8029d-ble-adv
if [ "${1:-}" = "--bin" ]; then
    case "${2:-}" in
        fr8026d-ble|fr8029d-ble-adv) binary=$2; shift 2 ;;
        *) echo "Expected --bin fr8026d-ble or --bin fr8029d-ble-adv" >&2; exit 2 ;;
    esac
fi
if [ "${1:-}" = "--role" ]; then
    case "${2:-}" in
        peripheral)
            role=ble-peripheral
            export TROUBLE_HOST_L2CAP_RX_QUEUE_SIZE=2
            ;;
        dual)
            role=ble-dual-role
            export TROUBLE_HOST_L2CAP_RX_QUEUE_SIZE=8
            ;;
        *) echo "Expected --role peripheral or dual" >&2; exit 2 ;;
    esac
    shift 2
    set -- --features "$role" "$@"
fi
exec cargo rustc --manifest-path "$manifest" --locked --release \
    --target thumbv8m.main-none-eabi --bin "$binary" "$@" \
    -- -Cllvm-args=-enable-machine-outliner=always
