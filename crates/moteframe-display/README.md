# moteframe-display

Caller-configured RGB565 DCS display transport. Supports checked address windows,
64-byte pixel streaming, unchanged-axis caching, dedicated SPI+CS+DC, and shared
SPI transactions. Rendering errors invalidate the panel state until explicit
reinitialization. Initialization command sequences, offsets, power/reset timing
and compatible panel selection belong to the caller.

The public `Rgb565` re-export is the upstream embedded-graphics-core color type.
`DcsDisplay::Color` is RGB565; MSB-first encoding remains in this crate. It is
not a universal driver for every format accepted by the generic UI.

No product-specific initialization table or assets are bundled. Synchronous
transports must fully finish before returning; shared SPI is foreground-only
and all devices use the same configured mode and frequency.

Use `begin_initialize` or `begin_suspend` when the scheduler must continue
running other work during panel settling. Each `CommandSequence::step` takes a
monotonic microsecond reading and may send one command. It asks the caller for
admission only before a command. A wait returns its deadline to the caller,
allowing the task to service other work. Drawing becomes available after the
initialization sequence completes. A failed or cancelled sequence leaves
drawing disabled until the caller reinitializes the panel.

Use `into_initialize` or `into_suspend` when the scheduler owns the display
and stores the transition between callbacks. The returned
`OwnedCommandSequence` uses the same command and settling rules.
`into_display` returns the transport without I/O. A wake enables drawing
only after the sequence reports completion.

For explicit recovery, `DcsDisplay::into_bus` returns its transport.
`GuardedSpiPanelBus` latches a fault if driving CS high fails. The failing
transaction reports its first error. Later commands and pixel writes return
`GuardedSpiError::RecoveryRequired` before touching SPI, CS or D/C. Take the SPI
controller and pins through `GuardedSpiPanelBus::into_parts`, restore idle CS and
the board's panel state, then build and initialize a fresh driver.

`SharedPanelBus::into_parts` then returns its device and DC pin; take the CS
with `Device::into_select`, and reclaim all devices before taking the shared
controller/delay through `SharedBus::into_parts`. These ownership moves do no
I/O and do not guarantee idle hardware. Board code repairs/reinitializes it;
UI sessions must use a fresh generation and explicitly rebind afterward.

Runtime: no_std, no allocation, unsafe forbidden. License: Apache-2.0; see LICENSE and NOTICE.
