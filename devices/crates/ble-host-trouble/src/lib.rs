//! Thin integration of the upstream `TrouBLE` Host; callers supply all GATT services.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(any(feature = "extended-mtu", feature = "smp"))]
mod extended_pool;
#[cfg(any(feature = "extended-mtu", feature = "smp"))]
pub use extended_pool::HostPacketPool;
#[cfg(not(any(feature = "extended-mtu", feature = "smp")))]
pub use host::prelude::DefaultPacketPool as HostPacketPool;

// Register the software primitives used by LE Secure Connections. Bare-metal
// boards supply the entropy driver; hosted builds use the OS random source.
#[cfg(all(feature = "smp", not(target_os = "none")))]
use embassy_crypto_rand as _;
#[cfg(feature = "smp")]
use embassy_crypto_rustcrypto as _;

#[cfg(feature = "central")]
pub mod central_client;
#[cfg(feature = "central")]
pub mod central_probe;

mod polling;
pub use polling::{HostRunners, HostRunnersClosed, poll_host_runners};

use ble_controller::RandomAddress;
/// Upstream Host APIs, including caller-defined attribute tables and GATT events.
pub use trouble_host as host;
// TrouBLE also uses the in-RAM bond table to answer the LTK request during
// non-bonding pairing. Its disconnect handler removes this temporary entry.
const TEMPORARY_KEYS: usize = cfg!(feature = "smp") as usize;
/// One connection and three L2CAP channels. SMP reserves one transient key slot.
pub type Resources = host::HostResources<HostPacketPool, 1, 3, 1, TEMPORARY_KEYS>;
/// Builds the actual upstream Host with a validated static random identity.
///
/// The default compact Peripheral profile exposes advertising and accepting
/// connections with a two-entry receive queue. Enable `central` with defaults
/// disabled for the upstream scan and Central APIs. Choose `dual-role` with
/// defaults disabled for both APIs and enough RX space for a write response
/// followed by consecutive notifications. Scanning and direct initiation
/// require a capable radio backend.
/// Poll the runner concurrently with role and GATT futures. The final board
/// binary must supply real critical sections and an embassy monotonic time
/// driver. On bare-metal targets with `smp`, register an `embassy-crypto`
/// RNG backed by device entropy before starting the Host.
pub fn build<C: host::Controller>(
    controller: C,
    resources: &mut Resources,
    address: RandomAddress,
) -> host::Stack<'_, C, HostPacketPool> {
    host::new(controller, resources)
        .set_random_address(host::Address::random(address.bytes()))
        .build()
}
