//! Thin integration of the upstream `TrouBLE` Host; callers supply all GATT services.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(any(feature = "extended-mtu", feature = "smp"))]
mod extended_pool;
#[cfg(any(feature = "extended-mtu", feature = "smp"))]
pub use extended_pool::HostPacketPool;
#[cfg(not(any(feature = "extended-mtu", feature = "smp")))]
pub use host::prelude::DefaultPacketPool as HostPacketPool;

mod polling;
pub use polling::{HostRunners, HostRunnersClosed, poll_host_runners};

use ble_controller::RandomAddress;
/// Upstream Host APIs, including caller-defined attribute tables and GATT events.
pub use trouble_host as host;
// TrouBLE also uses the in-RAM bond table to answer the LTK request during
// non-bonding pairing. Its disconnect handler removes this temporary entry.
const TEMPORARY_KEYS: usize = cfg!(feature = "smp") as usize;
/// One peripheral and three L2CAP channels. SMP reserves one transient key slot.
pub type Resources = host::HostResources<HostPacketPool, 1, 3, 1, TEMPORARY_KEYS>;
/// Builds the actual upstream Host with a validated static random identity.
///
/// Poll its runner concurrently with peripheral/GATT futures. The final board
/// binary must supply real critical sections and an embassy monotonic time
/// driver. No service, application protocol or scene is created here.
pub fn build<C: host::Controller>(
    controller: C,
    resources: &mut Resources,
    address: RandomAddress,
) -> host::Stack<'_, C, HostPacketPool> {
    host::new(controller, resources)
        .set_random_address(host::Address::random(address.bytes()))
        .build()
}
