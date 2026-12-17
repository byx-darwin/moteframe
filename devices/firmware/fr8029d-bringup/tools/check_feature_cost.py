"""Build matched FR8029D XIP pairs offline. Emit one JSON record per linked ELF."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from gatt_notify_memory import ELF_HEADER, elf_sections_and_symbols, inspect_image

FIRMWARE = Path(__file__).resolve().parents[1]
# Parent first. Each edge adds one explicit switch, including its dependencies.
PAIRS = {
    "long": ("short", "ble-gatt-dle"),
    "one": ("short", "ble-gatt-1m-only"),
    "compact": ("short", "ble-gatt-xip-compact"),
    "touch": ("compact", "touchkey-feedback"),
    "m4": ("touch", "m4-peripherals"),
    "mic": ("compact", "mic1-acquisition"),
    "config": ("mic", "mic1-config-layout-v1"),
    "i2c": ("compact", "i2c0-probe"),
    "ota": ("compact", "ble-gatt-ota"),
    "otalong": ("ota", "ble-gatt-dle"),
}
METRICS = ("image_payload_bytes", "text_bytes", "static_bytes", "stack_reserved_total_bytes")


def measure(blob, features):
    image = inspect_image(blob, xip=True)
    _, sections, symbols = elf_sections_and_symbols(blob, ELF_HEADER.unpack_from(blob))
    for marker, feature in {
        "__gatt_freertos": "ble-gatt-freertos", "__gatt_dle": "ble-gatt-dle",
        "__gatt_mic1": "mic1-acquisition", "__gatt_m4": "m4-peripherals",
        "__gatt_ota": "ble-gatt-ota",
    }.items():
        if (marker in symbols) != (feature in features):
            raise ValueError(f"unexpected {marker} for {features}")
    flash = symbols["__image_length"][0]
    ram = symbols["__ram_limit"][0] - symbols["__ram_origin"][0]
    if (not image.event_driven or symbols["__image_origin"][0] != 0x10002000
            or symbols["__fr29_image_end"][0] != 0x10002000 + image.payload_bytes
            or image.payload_bytes > min(flash, 0x3A000) or image.static_bytes > ram):
        raise ValueError(f"invalid GATT XIP layout or budget for {features}")
    return image, dict(image.report(), text_bytes=sections[".text"][5],
                       flash_limit_bytes=flash, static_limit_bytes=ram)


def build(features, env):
    # Obtain the artifact from this invocation, never a previous target file.
    result = subprocess.run(
        ["sh", "build-radio.sh", "--offline", "--features", ",".join(features),
         "--message-format=json-render-diagnostics"],
        cwd=FIRMWARE, env=env, stdout=subprocess.PIPE, text=True, check=True,
    )
    artifacts = (json.loads(line) for line in result.stdout.splitlines())
    artifact, = (a for a in artifacts if a["reason"] == "compiler-artifact"
                 and a["target"]["name"] == "fr8029d-ble-adv" and a["executable"])
    if not set(features).issubset(artifact["features"]):
        raise ValueError("requested features missing from build")
    return Path(artifact["executable"]).read_bytes(), artifact["features"]


def compare(runtime, output, fixture):
    env = os.environ.copy()
    env.pop("FR29_OTA_IMAGE", None)
    base = ["ble-gatt-xip", "ble-gatt-event-driven"]
    if runtime == "rtos":
        base.append("ble-gatt-freertos")
    profiles = {"short": base}
    for name, (parent, switch) in PAIRS.items():
        profiles[name] = [*profiles[parent], switch]
    reports = {}
    for name, features in profiles.items():
        if "ble-gatt-ota" in features:
            env["FR29_OTA_IMAGE"] = str(fixture)
        blob, enabled = build(features, env)
        image, report = measure(blob, features)
        if name == "compact":
            fixture.write_bytes(b"".join(data for _, data in image.loads))
        reports[name] = report
        parent, switch = PAIRS.get(name, (None, None))
        delta = {k: report[k] - reports[parent][k] for k in METRICS} if parent else {}
        path = output / f"{runtime}-{name}.elf"
        with path.open("xb") as file:
            file.write(blob)
        print(json.dumps(dict(elf=path.name, base=parent, switch=switch, requested=features,
                              enabled=enabled, delta=delta, **report)), flush=True)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("usage: check_feature_cost.py NEW_IMAGE_DIRECTORY")
    directory = Path(sys.argv[1]).resolve()
    directory.mkdir(mode=0o700)
    with tempfile.TemporaryDirectory() as tmp:
        for variant in ("bare", "rtos"):
            compare(variant, directory, Path(tmp) / f"{variant}-next.bin")
