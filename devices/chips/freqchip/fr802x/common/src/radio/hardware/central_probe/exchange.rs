//! Bounded ATT MTU and disconnect acceptance over the shared link transport.

use super::{Diagnostics, LinkProgress, LinkReceive, LinkSession};
use crate::radio::initiator::{CONNECTION_INTERVAL_1_25_MS, SUPERVISION_10_MS};

const EXCHANGE_EVENTS: u32 = 16;
const CONTROL_DRAIN_EVENTS: u32 = 4;
// Include the first event whose start follows publishing the PDU.
const SUPERVISION_EVENTS: u32 =
    (SUPERVISION_10_MS as u32 * 8).div_ceil(CONNECTION_INTERVAL_1_25_MS as u32) + 1;
const ATT_TIMEOUT: u32 = 28;
const TERMINATE_TIMEOUT: u32 = 29;
const PEER_TERMINATED: u32 = 30;
const MTU_TOKEN: u32 = 1;
const TERMINATE_TOKEN: u32 = 2;
const VERSION_TOKEN: u32 = 3;
const PARAM_REJECT_TOKEN: u32 = 4;
const FEATURES_TOKEN: u32 = 5;
const PEER_ATT_MTU: usize = 24;
const TERMINATE_ACKNOWLEDGED: usize = 25;
const PEER_TERMINATE_REASON: usize = 26;

const MTU_REQUEST: [u8; 7] = [3, 0, 4, 0, 0x02, 23, 0];
// Match the 4.2 short-packet controller identity used by the FR8029D bench.
const VERSION_IND: [u8; 6] = [0x0c, 0x08, 0xff, 0xff, 1, 0];
// This fixed-anchor probe has no Host to authorize a connection parameter change.
const PARAM_REJECT: [u8; 3] = [0x11, 0x0f, 0x1a];
// The short LE 1M test does not negotiate any optional features.
const FEATURES_RSP: [u8; 9] = [0x09, 0, 0, 0, 0, 0, 0, 0, 0];
const TERMINATE: [u8; 2] = [0x02, 0x13];

pub(super) fn verify_data<D: Diagnostics>(
    link: &mut LinkSession<'_, D>,
    diag: &D,
) -> Result<(), u32> {
    let first = loop {
        let observed = wait_for_event(link, diag, true)?;
        if observed.connected {
            break observed;
        }
    };
    let result = if diag.should_cancel() {
        MtuOutcome::Cancelled
    } else {
        exchange_mtu(link, diag, first)?
    };
    terminate(link, diag)?;
    if diag.should_cancel() {
        return Err(super::CANCELLED);
    }
    match result {
        MtuOutcome::Received => Ok(()),
        MtuOutcome::Cancelled => Err(super::CANCELLED),
        MtuOutcome::NoResponse => Err(ATT_TIMEOUT),
    }
}

enum MtuOutcome {
    Received,
    Cancelled,
    NoResponse,
}

#[derive(Default)]
struct Observation {
    connected: bool,
    ack: Option<u32>,
    mtu: Option<u16>,
    peer_terminate: Option<u8>,
    version_requested: bool,
    connection_params_requested: bool,
    features_requested: bool,
}

impl Observation {
    fn receive(&mut self, event: LinkReceive<'_>) {
        match event {
            LinkReceive::Connected => self.connected = true,
            LinkReceive::Acknowledged(token) => self.ack = Some(token),
            LinkReceive::Received(rx) => match (rx.kind, rx.bytes) {
                (2, [3, 0, 4, 0, 0x03, lo, hi]) => {
                    let mtu = u16::from_le_bytes([*lo, *hi]);
                    if mtu >= 23 {
                        self.mtu.get_or_insert(mtu);
                    }
                }
                (3, [0x0c, _, _, _, _, _]) => self.version_requested = true,
                (3, [0x0e, _, _, _, _, _, _, _, _]) => self.features_requested = true,
                (3, [0x0f, data @ ..]) if data.len() == 23 => {
                    self.connection_params_requested = true;
                }
                (3, [0x02, reason]) => {
                    self.peer_terminate.get_or_insert(*reason);
                }
                _ => {}
            },
        }
    }
}

fn wait_for_event<D: Diagnostics>(
    link: &mut LinkSession<'_, D>,
    diag: &D,
    abort_pending: bool,
) -> Result<Observation, u32> {
    for _ in 0..600_000 {
        if abort_pending && diag.should_cancel() {
            return Err(super::CANCELLED);
        }
        let mut observed = Observation::default();
        let step = link.poll(|event| observed.receive(event))?;
        if let Some(reason) = observed.peer_terminate {
            diag.store(PEER_TERMINATE_REASON, u32::from(reason));
            return Err(PEER_TERMINATED);
        }
        if !matches!(step, LinkProgress::Pending) {
            return Ok(observed);
        }
    }
    Err(4)
}

fn exchange_mtu<D: Diagnostics>(
    link: &mut LinkSession<'_, D>,
    diag: &D,
    first: Observation,
) -> Result<MtuOutcome, u32> {
    let mut in_flight = None;
    let mut mtu_sent = false;
    let mut mtu_acked = false;
    let mut version_pending = first.version_requested;
    let mut version_sent = false;
    let mut param_reject_pending = first.connection_params_requested;
    let mut features_pending = first.features_requested;
    let mut mtu = None;

    // The peer may gate its MTU response on reading our version and features.
    // Give each confirmed procedure time to unblock ATT, with an absolute bound
    // even if a peer repeats control requests.
    let mut deadline = EXCHANGE_EVENTS;
    let max_deadline = SUPERVISION_EVENTS + 3 * EXCHANGE_EVENTS;
    let mut retry_until = 0;
    for event in 0..max_deadline + CONTROL_DRAIN_EVENTS {
        // A controller-owned response may still be retransmitting. Applying
        // the short ATT timeout here can reset the radio before the peer ACKs.
        let servicing_control = mtu.is_none()
            && event < retry_until
            && matches!(in_flight, Some(VERSION_TOKEN | FEATURES_TOKEN));
        if event >= deadline + CONTROL_DRAIN_EVENTS && !servicing_control {
            break;
        }
        if event >= deadline
            && !servicing_control
            && !(mtu_acked
                && mtu.is_some()
                && ((version_pending && !version_sent)
                    || param_reject_pending
                    || features_pending
                    || in_flight.is_some()))
        {
            break;
        }
        if in_flight.is_none() {
            // Some peers start the version procedure before accepting ATT.
            // Keep one outstanding TX and do not overwrite unacknowledged ATT.
            let next = if version_pending && !version_sent {
                version_sent = true;
                Some((VERSION_TOKEN, 3, VERSION_IND.as_slice()))
            } else if features_pending {
                features_pending = false;
                Some((FEATURES_TOKEN, 3, FEATURES_RSP.as_slice()))
            } else if param_reject_pending {
                param_reject_pending = false;
                Some((PARAM_REJECT_TOKEN, 3, PARAM_REJECT.as_slice()))
            } else if !mtu_sent {
                mtu_sent = true;
                Some((MTU_TOKEN, 2, MTU_REQUEST.as_slice()))
            } else {
                None
            };
            if let Some((token, kind, bytes)) = next {
                if !link.try_transmit(token, kind, bytes)? {
                    return Err(ATT_TIMEOUT);
                }
                if mtu.is_none() && matches!(token, VERSION_TOKEN | FEATURES_TOKEN) {
                    retry_until = (event + SUPERVISION_EVENTS).min(max_deadline);
                }
                in_flight = Some(token);
            }
        }

        let observed = wait_for_event(link, diag, false)?;
        mtu = mtu.or(observed.mtu);
        version_pending |= observed.version_requested;
        param_reject_pending |= observed.connection_params_requested;
        features_pending |= observed.features_requested;
        if observed.ack.is_some() && observed.ack == in_flight {
            mtu_acked |= observed.ack == Some(MTU_TOKEN);
            if mtu.is_none() && matches!(observed.ack, Some(VERSION_TOKEN | FEATURES_TOKEN)) {
                deadline = (event + 1 + EXCHANGE_EVENTS).min(max_deadline);
            }
            in_flight = None;
        }
        if in_flight.is_none() {
            if diag.should_cancel() {
                return Ok(MtuOutcome::Cancelled);
            }
            if mtu_acked
                && (!version_pending || version_sent)
                && !param_reject_pending
                && !features_pending
            {
                if let Some(mtu) = mtu {
                    diag.store(PEER_ATT_MTU, u32::from(mtu));
                    return Ok(MtuOutcome::Received);
                }
            }
        }
    }
    if mtu_acked && in_flight.is_none() {
        Ok(MtuOutcome::NoResponse)
    } else {
        Err(ATT_TIMEOUT)
    }
}

fn terminate<D: Diagnostics>(link: &mut LinkSession<'_, D>, diag: &D) -> Result<(), u32> {
    if !link.try_transmit(TERMINATE_TOKEN, 3, &TERMINATE)? {
        return Err(TERMINATE_TIMEOUT);
    }
    for _ in 0..SUPERVISION_EVENTS {
        if wait_for_event(link, diag, false)?.ack == Some(TERMINATE_TOKEN) {
            diag.store(TERMINATE_ACKNOWLEDGED, 1);
            return Ok(());
        }
    }
    Err(TERMINATE_TIMEOUT)
}
