//! Portable, bounded legacy BLE Controller logic and chip backend contracts.
#![no_std]
#![forbid(unsafe_code)]

mod packet;
mod parameters;
mod queue;
pub use packet::{FrameKind, InvalidFrame, LinkFrame};
pub use parameters::{
    AdvertisingData, AdvertisingParameters, ConnectionParameters, InvalidParameters, RandomAddress,
};
pub use queue::{OwnedQueue, QueueFull};

mod data_length;
#[cfg(feature = "data-length")]
mod dle_queues;
pub use data_length::DataLength;
#[cfg(feature = "central")]
mod central;
/// Legacy advertising event kind from an LE scan.
#[cfg(feature = "central")]
pub use bt_hci::param::LeAdvEventKind;
/// Local link role as encoded by LE Connection Complete.
pub use bt_hci::param::LeConnRole as ConnectionRole;
#[cfg(feature = "central")]
pub use central::{Initiation, ScanReport, ScanRequest};
#[cfg(feature = "att-write-receipt")]
mod att_write_receipt;
mod backend;
mod controller;
#[cfg(feature = "data-length")]
pub use backend::LengthResponseStatus;
pub use backend::{Advertisement, LinkBackend, LinkEvent, Peer, TxAdmission};
#[cfg(feature = "encryption")]
pub use backend::{EncryptionObservation, EncryptionTransition, LongTermKeyReference};
pub use controller::{ConnectionId, Controller, ControllerError, ControllerEvent, Version};
#[cfg(feature = "att-write-receipt")]
pub use {att_write_receipt::AttWriteReply, hci::AttWriteReceipt};
mod command;
mod event;
mod hci;
pub use command::CommandReply;
pub use event::HciBuffer;
#[cfg(any(
    feature = "central",
    feature = "external-wake",
    feature = "data-length"
))]
pub use hci::HciControllerRef;
pub use hci::{HciController, HciError};

#[cfg(feature = "smp-trace")]
mod smp_trace;
#[cfg(feature = "smp-trace")]
pub use smp_trace::{SmpCommand, SmpObservation};
