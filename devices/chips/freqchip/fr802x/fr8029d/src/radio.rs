//! FR8029D modem, baseband and packet RAM.
#[cfg(feature = "factory-trim")]
pub use fr802x_common::radio::trim;
pub use fr802x_common::radio::{
    CLOCK_MASK, IRQ_EVENT_END, IRQ_STATUS, PACKET_RAM, SLOT_STRIDE, connection, encryption,
    phy_control_word, records,
};

#[cfg(all(feature = "radio-scan", target_arch = "arm"))]
pub use fr802x_common::radio::hardware::passive_probe;
#[cfg(all(feature = "radio-initiator", target_arch = "arm"))]
pub use fr802x_common::radio::hardware::{LegacyDataTx, central_probe};
#[cfg(feature = "radio-initiator")]
pub use fr802x_common::radio::initiator;
#[cfg(feature = "radio-scan")]
pub use fr802x_common::radio::scanner;
#[cfg(all(feature = "radio", target_arch = "arm"))]
mod cold;
#[cfg(all(feature = "radio", target_arch = "arm"))]
pub use cold::{configure_baseband, initialize};
#[cfg(all(feature = "radio", target_arch = "arm"))]
pub use fr802x_common::radio::hardware::{
    arm_slot, clear_completed_event, clock, clock_snapshot, event_end_pending, packet_byte,
    packet_halfword, packet_word, pending_slot, scheduler_fault, set_packet_byte,
    set_packet_halfword, set_phy, set_rx_queue, submit_slot, take_event_end, write_record,
};
