---
name: embedded-peripheral-drivers
description: Implement or test reusable I²C and SPI device drivers, transaction ordering, conversions and failure propagation in MoteFrame.
---

# Peripheral transactions

Use the part revision, bus timing, address rules and output units. Keep register
transactions in devices/crates and take a configured bus and address from
the caller. Pin routing and electrical recovery belong to board and chip code.

Turn the datasheet transaction into a fixture that checks every address,
direction, byte count and boundary. For SPI include CS lifetime, flush and
release on failure. For GX112 select register 0x00 with a write ending in STOP,
then read two bytes separately. Decode the format bit and sign before scaling.
The public integer counts sixteenths of a degree Celsius. For example, FF F0
in normal format yields -1. See [temperature tests](../../../devices/crates/moteframe-gx112/tests/temperature.rs).

Run at the MoteFrame root on the host, default features.

```sh
cargo test --locked --offline --manifest-path devices/Cargo.toml -p moteframe-gx112 --test temperature
```

Verify normal and extended formats, negative values and boundary cases.
AddressNack on pointer selection must return immediately with zero reads
and no implicit recovery. An incomplete read may have touched the buffer.
Discard that sample and propagate the first error.

Deliver a transaction trace and expected integer readings. In the downstream
board workspace, verify the selected controller, address straps, voltage and
pull-ups against the schematic. With board authorization, compare a real sample
to a reference and check disconnect, recovery and a fresh sample.
