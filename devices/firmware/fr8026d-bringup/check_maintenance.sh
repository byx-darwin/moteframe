#!/bin/sh
# Offline only. Deliberately synthetic ranges, timings and application vectors.
set -eu
cd "$(dirname "$0")"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
export FR26_PRODUCT_MAP="$tmp/board-map"
export FR26_MAINTENANCE_CREDENTIAL_OFFSET=0x90000
export FR26_BLE_EVENT_TIMING=01020304
cat > "$FR26_PRODUCT_MAP" <<'MAP'
slot_a=0x2000..0x10000
slot_b=0x10000..0x20000
maintenance=0x20000..0x60000
manifest=0x61000..0x62000
journal_a=0x62000..0x63000
journal_b=0x63000..0x64000
reserved=0x0..0x2000,0x80000..0xa0000
powered_sram=0x20000000..0x20018000
stack=0x20007000..0x20018000
erase_us=25000
program_us=3000
scan_us=500
journal_us=60000
MAP
target=thumbv8m.main-none-eabi
python=${PYTHON:-python3}
"$python" - "$tmp" <<'PY'
from pathlib import Path
import struct, sys
root = Path(sys.argv[1])
for slot, start in [("a", 0x10002000), ("b", 0x10010000)]:
    image = bytearray(512)
    struct.pack_into("<II", image, 0, 0x20017ff8, start + 0x111)
    image[0x110:0x112] = b"\xfe\xe7"
    (root / (slot + ".bin")).write_bytes(image)
PY
rustc --edition 2024 --test build/product_map.rs -o "$tmp/map-tests"
"$tmp/map-tests"
cargo test --locked --offline --no-default-features --features product-ota --lib
cargo test --locked --offline --features product-tools --bin fr8026d-pack-manifests
cargo run --locked --offline --release --features product-tools --bin fr8026d-pack-manifests -- \
    "$tmp/a.bin" "$tmp/b.bin" a "$tmp/provisioned"
cargo build --locked --offline --release --target "$target" --no-default-features --features product-ota --bin fr8026d-boot
for features in fr8026d-maintenance fr8026d-maintenance,ble-gatt-freertos \
    fr8026d-maintenance,ble-gatt-dle fr8026d-maintenance,ble-gatt-dle,ble-gatt-freertos; do
    cargo build --locked --offline --release --manifest-path ../fr8029d-bringup/Cargo.toml --target "$target" \
        --target-dir "$tmp/target" --features "$features" --bin fr8026d-ble
    "$python" check_stig.py "$tmp/target/$target/release/fr8026d-ble"
done
