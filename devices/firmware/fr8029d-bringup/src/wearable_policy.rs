//! Product policy for a commissioned test installation on the FR8029D EVB.
use moteframe_wearable_protocol::{
    Status,
    business::{BusinessBackend, DeviceRequest},
    endpoint::{DataQueue, Grant, Product},
    history::HistoryBackend,
};

pub(crate) struct BoardPolicy {
    upgrade: [u8; 16],
    battery: Option<(u8, bool)>,
    suspend: bool,
}

impl BoardPolicy {
    pub(crate) fn new(upgrade: [u8; 16], battery: Option<(u8, bool)>) -> Self {
        Self {
            upgrade,
            battery,
            suspend: false,
        }
    }
    pub(crate) fn take_suspension(&mut self) -> bool {
        core::mem::take(&mut self.suspend)
    }
}
impl BusinessBackend for BoardPolicy {
    fn device(&mut self, request: DeviceRequest, out: &mut [u8; 16]) -> Result<usize, Status> {
        if !matches!(request, DeviceRequest::Battery) {
            return Err(Status::Unsupported);
        }
        let (percent, charging) = self
            .battery
            .filter(|(p, _)| *p <= 100)
            .ok_or(Status::Unavailable)?;
        out[..2].copy_from_slice(&[percent, u8::from(charging)]);
        Ok(2)
    }
}
impl HistoryBackend for BoardPolicy {}
impl Product for BoardPolicy {
    fn end_session(&mut self) {
        self.suspend = true;
    }
    fn permitted(&self, id: &[u8; 16], grant: Grant) -> bool {
        grant == Grant::Upgrade && *id == self.upgrade
    }
    // No optical hardware or queued data notifications in this bench image.
    fn stop_raw_sampling(&mut self) {}
    fn discard_queued_data(&mut self, _: DataQueue) {}
}

/// Per-boot diagnostic counters in `FR29_WEARABLE_OBSERVATIONS`, in debugger word order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum OtaObservation {
    /// The encrypted link had no authenticated App installation.
    GuestDenied = 0,
    /// The authenticated installation had no upgrade grant.
    UpgradeDenied = 1,
    /// The image receiver accepted BEGIN after checking its manifest.
    BeginAccepted = 2,
    /// The image receiver completed its FINISH verification and publication.
    FinishAccepted = 3,
    /// ATT denied an OTA Write Request on a cleartext link.
    #[cfg_attr(
        test,
        allow(dead_code, reason = "Observed at the GATT security boundary")
    )]
    CleartextDenied = 4,
}

pub(crate) fn poll_ota(
    admission: Result<moteframe_wearable_protocol::ota::OtaFrame<'_>, Status>,
    receive: impl FnOnce() -> core::task::Poll<Result<(), Status>>,
    mut observe: impl FnMut(OtaObservation),
) -> core::task::Poll<Result<(), Status>> {
    use moteframe_wearable_protocol::ota::OtaFrame;
    let frame = admission.inspect_err(|error| match error {
        Status::Unauthenticated => observe(OtaObservation::GuestDenied),
        Status::Forbidden => observe(OtaObservation::UpgradeDenied),
        _ => {}
    })?;
    core::task::ready!(receive())?;
    match frame {
        OtaFrame::Begin { .. } => observe(OtaObservation::BeginAccepted),
        OtaFrame::Finish => observe(OtaObservation::FinishAccepted),
        _ => {}
    }
    core::task::Poll::Ready(Ok(()))
}
