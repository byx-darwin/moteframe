//! Legacy baseband RX ring ownership shared by both link roles.
use super as radio;
use crate::radio::{
    PACKET_RAM,
    records::{
        RX_COARSE, RX_COUNT, RX_FINE_AND_LINK, RX_HEADER, RX_OFFSET, RX_PAYLOAD, RX_READY,
        RX_STATUS, receive_ring, rx_descriptor_address, rx_fine_countdown, rx_link_id,
    },
};
use core::sync::atomic::{Ordering, fence};

const RX_RATE_WORD: usize = 6;

pub(super) struct Receiver {
    buffers: [u16; RX_COUNT],
    next: usize,
}

pub(super) struct Captured {
    pub(super) status: u16,
    pub(super) header: u16,
    pub(super) link: u16,
    pub(super) phy: u8,
    pub(super) coarse: u32,
    pub(super) fine: u16,
    pub(super) payload: [u8; 37],
}

impl Receiver {
    pub(super) fn install() -> Self {
        let ring = receive_ring();
        // SAFETY: The scheduler was initialized and no event uses the RX ring yet.
        unsafe {
            for (index, record) in ring.iter().enumerate() {
                radio::write_record(rx_descriptor_address(index), record);
            }
            radio::set_rx_queue(RX_OFFSET);
            radio::clear_completed_event();
        }
        Self {
            buffers: ring.map(|record| record[RX_PAYLOAD / 2]),
            next: 0,
        }
    }

    #[cfg(feature = "radio-initiator")]
    pub(super) fn drain(&mut self, on_frame: &mut dyn FnMut(Captured)) -> Result<(), u32> {
        for _ in 0..RX_COUNT {
            let Some(rx) = self.next()? else { break };
            on_frame(rx);
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn next(&mut self) -> Result<Option<Captured>, u32> {
        let address = rx_descriptor_address(self.next);
        // SAFETY: The ownership word can be read while the ring is active.
        let owner = unsafe { radio::packet_halfword(address) };
        if owner & RX_READY == 0 {
            return Ok(None);
        }
        fence(Ordering::Acquire);
        // SAFETY: RX_READY grants CPU ownership of this initialized record.
        let (buffer, header, status, rate, coarse, fine_link) = unsafe {
            (
                radio::packet_halfword(address + RX_PAYLOAD),
                radio::packet_halfword(address + RX_HEADER),
                radio::packet_halfword(address + RX_STATUS),
                radio::packet_halfword(address + RX_RATE_WORD),
                radio::packet_word(address + RX_COARSE),
                radio::packet_halfword(address + RX_FINE_AND_LINK),
            )
        };
        if buffer != self.buffers[self.next] {
            return Err(17);
        }
        let mut payload = [0; 37];
        if let Some(bytes) = payload.get_mut(..usize::from(header >> 8)) {
            for (index, byte) in bytes.iter_mut().enumerate() {
                // SAFETY: The checked descriptor and bounded legacy payload are CPU-owned.
                *byte = unsafe { radio::packet_byte(PACKET_RAM + usize::from(buffer) + index) };
            }
        }
        fence(Ordering::Release);
        // SAFETY: The same owner returns the consumed descriptor.
        unsafe { radio::set_packet_halfword(address, owner & !RX_READY) };
        self.next = (self.next + 1) % RX_COUNT;
        Ok(Some(Captured {
            status,
            header,
            link: rx_link_id(fine_link),
            phy: (rate >> 14).to_le_bytes()[0],
            coarse,
            fine: rx_fine_countdown(fine_link),
            payload,
        }))
    }
}
