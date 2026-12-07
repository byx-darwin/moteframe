//! Bounded single-peer LE 1M scan, connection, and ATT qualification.
use core::{
    num::NonZeroU16,
    sync::atomic::{Ordering, fence},
};

use super::{
    self as radio,
    receiver::{Captured, Receiver},
};
use crate::radio::{
    CLOCK_MASK, PACKET_RAM, SLOT_STRIDE,
    initiator::{DirectInitiator, INIT_MIN_LEAD_OFFSET, InitiatorRx, trial_scan_window},
    records::{CONTROL_OFFSET, TX_DONE, TX_OFFSET, TX_PAYLOAD_OFFSET, slot_complete, status_slot},
    scanner::PassiveScanWindow,
};

mod exchange;
mod link;
pub use crate::radio::initiator::TrialRequest;
pub use link::{LinkFrame, LinkProgress, LinkReceive, LinkSession};

const CANCELLED: u32 = 27;
const SCAN_ATTEMPTS: u32 = 64;
const INITIATOR_ATTEMPTS: u32 = 8;
// Passive discovery has already consumed the peer's last advertisement.
// Allow up to 1.6 s at a 25 ms period for later advertisements, including
// packets that fall between the 12.5 ms listening windows.
const EXTENDED_INITIATOR_ATTEMPTS: u32 = 64;
const SCAN_INTERVAL_TICKS: u32 = 80;
const LEAD_TICKS: u32 = 12;
const EVENT_TIMEOUT_TICKS: u32 = 100;
const HALF_CLOCK: u32 = CLOCK_MASK.div_ceil(2);

/// Native coarse-clock observations during initial Central synchronization.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CentralTiming {
    /// The initiator descriptor returned and the first data anchor was calculated.
    Anchor {
        /// Timestamp of the advertisement that triggered the connection request.
        advertisement: u32,
        /// Minimum calendar lead returned by the initiator, in 1.25 ms units.
        min_lead_units: u16,
        /// Calculated time of data event zero.
        first: u32,
    },
    /// Clock sample used when admitting data event zero.
    FirstSubmitted(u32),
    /// Hardware timestamp of the first valid packet received on the data link.
    Synchronized(u32),
    /// Clock sample when initial synchronization expired.
    Expired(u32),
}

/// Board observations and cancellation of the Central qualification attempt.
///
/// The runner writes the existing probe's observation indices 2–8, 10,
/// 12–14, and 22–26. Implementations must leave radio and exchange RAM
/// untouched.
pub trait Diagnostics {
    /// Read a previous observation word for saturation.
    fn load(&self, index: usize) -> u32;
    /// Publish one observation.
    fn store(&self, index: usize, value: u32);
    /// Whether a cancellation request is pending.
    fn should_cancel(&self) -> bool;

    /// Sample bounded local input after a scan or unsuccessful initiation
    /// window has returned. This callback must leave before the next slot and
    /// must not use the radio, Flash or packet RAM.
    fn between_open_events(&self) {}

    /// Record an initial timing observation using bounded diagnostic writes.
    /// Implementations must leave the radio and packet RAM untouched.
    fn central_timing(&self, _event: CentralTiming) {}

    /// Increase an existing count without wrapping.
    fn count(&self, index: usize) {
        self.store(index, self.load(index).saturating_add(1));
    }
}

/// Run the matching-advertisement, connection, ATT MTU, and disconnect check.
///
/// The board passes its qualified LE 1M RX timestamp correction in microseconds.
/// A successful return includes acknowledgement of the final termination frame.
///
/// # Safety
/// The caller owns an initialized, idle baseband and packet RAM for the
/// entire trial. Exclude radio IRQs and other owners, including the debugger.
/// Reset the scheduler after the trial before releasing these records.
///
/// # Errors
/// Returns the numeric stage failure or cancellation code. On failure the
/// caller must discard pending hardware records before retrying.
pub unsafe fn run_trial<D: Diagnostics>(
    request: &TrialRequest,
    receive_delay_us: NonZeroU16,
    diag: &D,
) -> Result<(), u32> {
    // SAFETY: This function has the same exclusive ownership contract as open_link.
    let mut link = unsafe { open_link(request, receive_delay_us, diag)? };
    exchange::verify_data(&mut link, diag)
}

/// Run the standalone trial with up to 64 initiation windows (about 1.6 s).
///
/// Select this when the target's next advertisement may be later than the
/// standard trial's eight windows. Passive scan and data timeouts are unchanged.
///
/// # Safety
/// The caller must meet the radio and packet RAM ownership contract of [run_trial].
///
/// # Errors
/// Returns the same stage failures and cancellation as [run_trial].
pub unsafe fn run_trial_with_extended_initiation<D: Diagnostics>(
    request: &TrialRequest,
    receive_delay_us: NonZeroU16,
    diag: &D,
) -> Result<(), u32> {
    // SAFETY: The caller owns the baseband and packet RAM for this entire trial.
    let mut link = unsafe {
        open_link_with_limit(request, receive_delay_us, diag, EXTENDED_INITIATOR_ATTEMPTS)?
    };
    exchange::verify_data(&mut link, diag)
}

/// Scan and initiate a single qualified 1M link, ready for the first data event.
///
/// Scanning and initiation are bounded. The returned session advances data
/// events separately and can carry any valid short LL control or ACL PDU.
/// # Safety
/// The caller owns an idle initialized baseband and packet RAM and excludes
/// other owners until the session ends and the scheduler has been reset.
/// Pure diagnostic callers can use [run_trial] to drive the session to completion.
/// # Errors
/// Reports a failed scan, invalid parameters or an unconfirmed initiator TX.
/// Reset the scheduler after any error before beginning another attempt.
pub unsafe fn open_link<'a, D: Diagnostics>(
    request: &TrialRequest,
    receive_delay_us: NonZeroU16,
    diag: &'a D,
) -> Result<LinkSession<'a, D>, u32> {
    // SAFETY: The caller owns the baseband and packet RAM for this entire trial.
    unsafe { open_link_with_limit(request, receive_delay_us, diag, INITIATOR_ATTEMPTS) }
}

unsafe fn open_link_with_limit<'a, D: Diagnostics>(
    request: &TrialRequest,
    receive_delay_us: NonZeroU16,
    diag: &'a D,
    initiate_windows: u32,
) -> Result<LinkSession<'a, D>, u32> {
    let scan = trial_scan_window()?;
    let initiator = request.initiator(scan)?;
    let mut receiver = Receiver::install();
    let mut slot = 0;
    let probe = Probe {
        receive_delay_us,
        diag,
    };
    probe.scan_for_peer(
        scan,
        initiator,
        request.link.initiator,
        &mut receiver,
        &mut slot,
    )?;
    let coarse = probe.initiate(initiator, &mut receiver, &mut slot, initiate_windows)?;
    diag.store(12, coarse);
    let link = request
        .link
        .central_data_link_on_calendar(coarse)
        .map_err(|_| 22_u32)?;
    Ok(LinkSession::install(link, receiver, slot, diag))
}

struct Probe<'a, D> {
    receive_delay_us: NonZeroU16,
    diag: &'a D,
}

impl<D: Diagnostics> Probe<'_, D> {
    fn scan_for_peer(
        &self,
        scan: PassiveScanWindow,
        initiator: DirectInitiator,
        local: [u8; 6],
        receiver: &mut Receiver,
        slot: &mut u32,
    ) -> Result<(), u32> {
        // SAFETY: No event owns the radio on the first scan.
        unsafe {
            radio::write_record(
                PACKET_RAM + usize::from(CONTROL_OFFSET),
                &scan.control_record(local),
            );
        };
        let mut start = advance(clock()?, LEAD_TICKS);
        for _ in 0..SCAN_ATTEMPTS {
            let words = scan.scheduler_slot(start, 0).ok_or(22_u32)?;
            let mut matched = false;
            self.submit_and_wait(slot, &words, 2, receiver, true, &mut |rx| {
                matched |= rx
                    .as_initiator()
                    .is_some_and(|candidate| initiator.matches_advertisement(candidate));
            })?;
            self.diag.between_open_events();
            self.cancelled()?;
            if matched {
                return Ok(());
            }
            start = advance(start, SCAN_INTERVAL_TICKS);
        }
        Err(24)
    }

    fn initiate(
        &self,
        initiator: DirectInitiator,
        receiver: &mut Receiver,
        slot: &mut u32,
        windows: u32,
    ) -> Result<u32, u32> {
        let mut start = advance(clock()?, LEAD_TICKS);
        for _ in 0..windows {
            let records = initiator.prepare(start, 0).ok_or(22_u32)?;
            let control = PACKET_RAM + usize::from(CONTROL_OFFSET);
            let descriptor = PACKET_RAM + usize::from(TX_OFFSET);
            // SAFETY: This foreground owns the shared control, descriptor and payload
            // until the slot is published. The last slot has returned.
            unsafe {
                radio::write_record(control, &records.control);
                for (index, byte) in records.ll_data.into_iter().enumerate() {
                    radio::set_packet_byte(
                        PACKET_RAM + usize::from(TX_PAYLOAD_OFFSET) + index,
                        byte,
                    );
                }
                radio::write_record(descriptor, &records.tx_descriptor);
            }
            let mut candidate = None;
            self.submit_and_wait(slot, &records.scheduler, 3, receiver, true, &mut |rx| {
                if candidate.is_none()
                    && rx
                        .as_initiator()
                        .is_some_and(|frame| initiator.matches_advertisement(frame))
                {
                    candidate = Some(rx);
                }
            })?;
            // SAFETY: The matching slot's return grants CPU access to both records.
            let (tx_status, min_lead) = unsafe {
                (
                    radio::packet_halfword(descriptor),
                    radio::packet_halfword(control + INIT_MIN_LEAD_OFFSET),
                )
            };
            if tx_status & TX_DONE != 0 {
                self.diag.count(13);
                // A request may already be on air. Reusing the attempt after a
                // missing candidate can overlap the peer's pending connection.
                return candidate
                    .as_ref()
                    .and_then(Captured::as_initiator)
                    .and_then(|rx| {
                        let first = initiator.completed_anchor(
                            rx,
                            tx_status,
                            self.receive_delay_us.get(),
                            min_lead,
                        )?;
                        self.diag.central_timing(CentralTiming::Anchor {
                            advertisement: rx.coarse,
                            min_lead_units: min_lead,
                            first,
                        });
                        Some(first)
                    })
                    .ok_or(23);
            }
            self.diag.between_open_events();
            self.cancelled()?;
            start = advance(start, SCAN_INTERVAL_TICKS);
        }
        Err(25)
    }

    fn cancelled(&self) -> Result<(), u32> {
        if self.diag.should_cancel() {
            Err(CANCELLED)
        } else {
            Ok(())
        }
    }
    fn wait_to_submit(&self, start: u32, abort_pending: bool) -> Result<(), u32> {
        for _ in 0..300_000 {
            if abort_pending {
                self.cancelled()?;
            }
            let ahead = start.wrapping_sub(clock()?) & CLOCK_MASK;
            if !(2..HALF_CLOCK).contains(&ahead) {
                return Err(18);
            }
            if ahead <= LEAD_TICKS {
                return Ok(());
            }
        }
        Err(4)
    }

    #[inline(never)]
    fn submit_and_wait(
        &self,
        slot: &mut u32,
        words: &[u16; 8],
        counter: usize,
        receiver: &mut Receiver,
        abort_pending: bool,
        on_frame: &mut dyn FnMut(Captured),
    ) -> Result<(), u32> {
        let start = u32::from(words[1]) | (u32::from(words[2]) << 16);
        self.wait_to_submit(start, abort_pending)?;
        // SAFETY: The CPU owns this slot, and a prior slot has already returned.
        unsafe { radio::submit_slot(*slot, words) };
        self.diag.count(counter);
        for _ in 0..600_000 {
            if abort_pending {
                self.cancelled()?;
            }
            // SAFETY: The probe exclusively owns the submitted event and its IRQ.
            if let Some(error) = unsafe { radio::scheduler_fault() } {
                self.diag.store(8, error);
                return Err(15);
            }
            receiver.drain(on_frame)?;
            // SAFETY: This is the sole acknowledgement path.
            if let Some(status) = unsafe { radio::take_event_end() }
                && status & 2 != 0
                && status_slot(status) == *slot
            {
                self.diag.store(7, status);
                // SAFETY: The scheduler returned this slot record.
                let flags =
                    unsafe { radio::packet_halfword(PACKET_RAM + *slot as usize * SLOT_STRIDE) };
                self.diag.store(10, u32::from(flags));
                *slot = (*slot + 1) & 15;
                fence(Ordering::Acquire);
                if !slot_complete(flags) {
                    return Err(5);
                }
                return receiver.drain(on_frame);
            }
            if (EVENT_TIMEOUT_TICKS..HALF_CLOCK)
                .contains(&(clock()?.wrapping_sub(start) & CLOCK_MASK))
            {
                break;
            }
        }
        Err(4)
    }
}

impl Captured {
    fn as_initiator(&self) -> Option<InitiatorRx<'_>> {
        Some(InitiatorRx {
            status: self.status,
            link_id: self.link,
            phy: self.phy,
            header: self.header,
            payload: self.payload.get(..usize::from(self.header >> 8))?,
            coarse: self.coarse,
            fine_countdown: self.fine,
        })
    }
}

fn advance(clock: u32, ticks: u32) -> u32 {
    clock.wrapping_add(ticks) & CLOCK_MASK
}

fn clock() -> Result<u32, u32> {
    // SAFETY: This foreground is the only owner of the scheduler clock latch.
    unsafe { radio::clock() }.ok_or(3)
}
