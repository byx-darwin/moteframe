//! Board-owned foreground entry for the reference radio runner.

#[cfg(feature = "ab-slot")]
#[used]
#[unsafe(link_section = ".dp_identity")]
static DP_IMAGE_IDENTITY: [u8; crate::ab_layout::IDENTITY_BYTES] =
    *include_bytes!(concat!(env!("OUT_DIR"), "/dp-identity.bin"));

/// Service the selected radio mode on the firmware's sole radio owner.
///
/// The same board object is retained for trial self-tests, bounded peripheral
/// work and local role requests. A GATT session may retain this foreground
/// until a diagnostic stop, reset or fault. With `ble-ota-unit-start` the
/// selected GATT role is queued automatically on startup.
///
/// # Safety
/// Invoke only on an initialized FR8029DP at the qualified clock rate. The
/// caller must provide the chip's startup and vector layout, the selected
/// runtime's stack, and exclusive ownership of the radio, its interrupts and
/// timing hardware. Signed OTA also exclusively owns QSPI0 and the boot
/// watchdog on this path. Do not invoke concurrently, from an ISR, or from a
/// board callback. Link the time and critical-section implementations supplied
/// by this runtime when using a GATT profile.
pub unsafe fn service(
    #[cfg(any(feature = "ble-gatt-peripheral", feature = "ble-gatt-dual"))]
    board: &mut impl crate::board_work::BoardWork,
) {
    crate::ble_scan::service(
        #[cfg(any(feature = "ble-gatt-peripheral", feature = "ble-gatt-dual"))]
        board,
    );
}
