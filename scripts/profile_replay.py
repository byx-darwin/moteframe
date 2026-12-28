"""Independent command and output contract for exported device profiles."""
import re

TARGET = "thumbv8m.main-none-eabi"
FORMAT = " --message-format=json-render-diagnostics"
RTOS = ",ble-gatt-freertos"
DLE = ",ble-gatt-dle"
RADIO = "sh ../fr8029d-bringup/build-radio.sh --bin {} --offline --features "
BINARY = "fr8029d-ble-adv"
MODEL = "{model} -B "
STIG = "12 SRAM STIG replays passed (JEDEC/OTP, IRQ mask, ready and timeout)."


def contract(key, profiles, tests):
    """Yield (invocation, host case, ordered evidence). A hash belongs to its producing command."""
    def test(name):
        flags = tests[name]
        cmd = "cargo test --locked --offline "+flags if flags else "{lab}/map-tests"
        return cmd, name, ()

    def link(variant, features, binary=BINARY, pack=False):
        digest = (f"{key} {variant} {{digest}}",)
        yield RADIO.format(binary)+features+FORMAT, None, () if pack else digest
        if pack:
            yield ("{python} -B tools/gatt_notify_memory.py pack {lab}/target/"
                   + TARGET+"/release/"+binary+" {lab}/"+variant+".tcl"), None, digest

    if key == "central":
        for packet in ("short", "long"):
            yield test(packet+"-tests")
            opts = tests[packet+"-tests"].partition(" -- ")[0]
            yield "cargo clippy --locked --offline "+opts+FORMAT+" -- -D warnings", None, ()
        for suffix in ("", RTOS):
            yield (f"cargo clippy --locked --offline --release --target {TARGET} --bin {BINARY} "
                   "--features ble-central-board,ble-gatt-event-driven,ble-gatt-xip"+suffix+FORMAT+" -- -D warnings"), None, ()
    elif key == "fr26":
        yield MODEL+"-c import sys; sys.exit(sys.flags.optimize)", None, ()
        yield test("heartbeat-tests")
        yield (f"cargo build --locked --release --target {TARGET} --manifest-path ../../Cargo.toml "
               "-p fr8026d-chip --all-features"+FORMAT), None, ()
        yield test("ota-tests")
        yield test("chip-tests")
        for name in profiles.EXPECTED[key]:
            if "/" in name:
                package, feature = name.split("/")
                yield (f"cargo check --locked --target {TARGET} --manifest-path ../../Cargo.toml "
                       f"-p {package} --no-default-features --features {feature}"+FORMAT), None, ()
        yield test("backend-tests")
        variants = [(v, (DLE if v.endswith("-long") else "")+(RTOS if v.startswith("freertos") else ""))
                    for v in profiles.FOUR]
        for variant, extra in variants:
            yield from link(variant, "fr8026d-radio"+extra, "fr8026d-ble")
        yield "sh check_profiles.sh", None, tuple(
            f"Cortex-M33 model: {name} passed for bare startup and FreeRTOS first-task SVC."
            for name in ("heartbeat", "i2c", "jedec", "full"))
        yield "rustc --edition 2024 --test build/product_map.rs -o {lab}/map-tests", None, ()
        for case in ("map-tests", "product-tests", "pack-tests"):
            yield test(case)
        yield ("cargo run --locked --offline --release --features product-tools --bin fr8026d-pack-manifests "
               "-- {lab}/a.bin {lab}/b.bin a {lab}/provisioned"), None, ()
        build = "cargo build --locked --offline --release --target "+TARGET+FORMAT
        yield build+" --no-default-features --features product-ota --bin fr8026d-boot", None, ("boot {digest}",)
        for variant, extra in variants:
            yield (build+" --manifest-path ../fr8029d-bringup/Cargo.toml --features fr8026d-maintenance"
                   +extra+" --bin fr8026d-ble"), None, ()
            yield (MODEL+"check_stig.py {lab}/target/"+TARGET+"/release/fr8026d-ble"), None, (
                STIG, "stig-"+variant+" {digest}")
    elif key == "secure_gatt":
        yield ("cargo run --offline --locked --manifest-path ../../Cargo.toml -p moteframe-wearable-protocol "
               "--example bench_credentials -- provision {lab}/credentials"), None, ()
        for runtime, suffix in zip(profiles.BOTH, ("", RTOS), strict=True):
            yield from link(runtime+"-short", "wearable-secure-probe"+suffix)
            yield from link(runtime+"-long", "wearable-secure-probe"+suffix+DLE)
    elif key == "mic1":
        yield test("scheduler")
        yield from link("bare", "mic1-config-layout-v1")
        yield from link("freertos", "mic1-config-layout-v1"+RTOS)
    elif key in ("touch", "m4"):
        yield test(key)
        base = "touchkey-feedback," if key == "touch" else "m4-peripherals,"
        yield from link("bare-sram", base+"ble-gatt-board,ble-gatt-mac-probe", pack=True)
        yield from link("freertos-sram", base+"ble-gatt-freertos,ble-gatt-mac-probe", pack=True)
        yield from link("bare-flash", base+"ble-gatt-xip-compact")
        yield from link("freertos-flash", base+"ble-gatt-xip-compact"+RTOS)
        errors = [
            ("ble-adv-probe", "requires the ble-gatt-board firmware entry"),
            ("ble-gatt-ota", "require separate firmware images"),
            ("ble-gatt-board,mic1-acquisition", "requires FreeRTOS Flash with short BLE packets"),
            ("mic1-config-layout-v1", "requires FreeRTOS Flash with short BLE packets"),
            ("ble-gatt-freertos,ble-gatt-dle", "requires a Flash image"),
        ] if key == "touch" else [
            ("ble-gatt-board,ble-gatt-dle", "m4-peripherals with long BLE packets requires a Flash image")]
        for flags, error in errors:
            yield RADIO.format(BINARY)+base+flags, None, ("rejected: "+error,)
    else:
        raise ValueError("unknown device profile")


def normalize(command, paths):
    # The private workspace and interpreter can change between profiles, never within one.
    def bind(match):
        path = match[0]
        field = match.lastgroup
        if paths.setdefault(field, path) != path:
            raise ValueError("mixed profile paths")
        return "{"+field+"}"

    return re.sub(r"(?<!\S)(?:(?P<lab>/(?:[\w.-]+/)*mf-profile-[\w-]+)(?=/)"
                  r"|(?P<model>/(?:[\w.-]+/)*fr80-model/bin/python)(?= )"
                  r"|(?P<python>/(?:[\w.-]+/)*python3(?:\.\d+)?)(?= ))", bind, command)


def records(lines, profiles, *, outside=False):
    prefixes = tuple(group+" " for group in profiles.EXPECTED) + ("boot ", "stig-", "rejected:", "accepted:",
                                                                  "Cortex-M33 model:", "+ ")
    if outside:
        # Diff output in unrelated commands may also start with a plus.
        prefixes = prefixes[:-1] + ("+ cargo ", "+ sh ", "+ rustc ", "+ /")
    if any("{digest}" in line for line in lines):
        raise ValueError("literal digest placeholder")
    return [re.sub(r" [0-9a-f]{64}$", " {digest}", line)
            for line in lines if line.lstrip().startswith(prefixes) or "SRAM STIG replays" in line]
