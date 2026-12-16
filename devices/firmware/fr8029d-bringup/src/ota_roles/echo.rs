//! Synthetic GATT peer acceptance for the FR8029D dual-role firmware.

use super::runner::CentralApplication;
use crate::gatt_runner::GattRunError;
use ble_controller::{HciControllerRef, LinkBackend};
use ble_host_trouble::{
    HostPacketPool,
    central_probe::GattEchoProfile,
    host::{
        Address,
        prelude::{
            ConnectConfig, Connection, ConnectionEvent, Error, EventHandler, RequestedConnParams,
            ScanConfig, Stack,
        },
        scan::{LeAdvReportsIter, Scanner},
    },
};
use bt_hci::param::LeAdvEventKind;
use core::{cell::Cell, convert::Infallible, fmt};
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, signal::Signal};
use embassy_time::{Duration, Timer, with_timeout};

/// UUID of the test peer's echo service, in ATT byte order.
pub const SERVICE: [u8; 16] = 0x2f80_29d2_7ff7_48b0_a64e_d6eb_c735_b251_u128.to_le_bytes();
/// UUID of its read, write and notify characteristic, in ATT byte order.
pub const VALUE: [u8; 16] = 0x2f80_29d3_7ff7_48b0_a64e_d6eb_c735_b251_u128.to_le_bytes();

const ECHO: GattEchoProfile = GattEchoProfile::new(SERVICE, VALUE);

const RADIO_PERIOD: Duration = Duration::from_millis(25);
const RADIO_WINDOW: Duration = Duration::from_micros(12_500);
// Avoid repeatedly aligning this test link with 15 ms peer radio activity.
const ECHO_INTERVAL: Duration = Duration::from_micros(31_250);
const RECONNECT_DELAY: Duration = Duration::from_millis(250);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(5);

/// Test Central. All payloads are synthetic, and each connection discovers its own handles.
#[derive(Default)]
pub struct EchoCentral {
    peer: Signal<NoopRawMutex, Address>,
    sequence: Cell<u8>,
    completed: Cell<u32>,
    failed: Cell<u32>,
}

impl fmt::Debug for EchoCentral {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EchoCentral")
            .field("completed", &self.completed())
            .field("failed", &self.failed())
            .finish_non_exhaustive()
    }
}

impl EchoCentral {
    /// Begin without a retained peer address or connection state.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            peer: Signal::new(),
            sequence: Cell::new(0),
            completed: Cell::new(0),
            failed: Cell::new(0),
        }
    }

    /// Successful rounds, each including the fixture read, 20 B echo and split reply.
    #[must_use]
    pub fn completed(&self) -> u32 {
        self.completed.get()
    }

    /// Failed connection or exchange attempts.
    #[must_use]
    pub fn failed(&self) -> u32 {
        self.failed.get()
    }
}

impl EventHandler for EchoCentral {
    fn on_adv_reports(&self, reports: LeAdvReportsIter<'_>) {
        if let Some(report) = reports.flatten().find(|report| {
            report.event_kind == LeAdvEventKind::AdvInd && ECHO.matches_advertisement(report.data)
        }) && !self.peer.signaled()
        {
            self.peer
                .signal(Address::new(report.addr_kind, report.addr));
        }
    }
}

impl<B: LinkBackend> CentralApplication<B> for EchoCentral {
    async fn run(
        &self,
        stack: &Stack<'_, HciControllerRef<'_, B>, HostPacketPool>,
    ) -> Result<Infallible, GattRunError<B::Error>> {
        let mut central = stack.central();
        loop {
            self.peer.reset();
            let mut scanner = Scanner::new(&mut central);
            let scan_config = ScanConfig {
                active: false,
                interval: RADIO_PERIOD,
                window: RADIO_WINDOW,
                ..ScanConfig::default()
            };
            let scan = scanner
                .scan(&scan_config)
                .await
                .map_err(GattRunError::Host)?;
            let peers = [self.peer.wait().await];
            scan.stop().await;
            let config = ConnectConfig {
                scan_config: ScanConfig {
                    filter_accept_list: &peers,
                    ..scan_config
                },
                connect_params: RequestedConnParams {
                    min_connection_interval: ECHO_INTERVAL,
                    max_connection_interval: ECHO_INTERVAL,
                    max_latency: 0,
                    min_event_length: Duration::from_ticks(0),
                    max_event_length: Duration::from_millis(2),
                    supervision_timeout: Duration::from_millis(720),
                },
            };
            let result = with_timeout(CONNECT_TIMEOUT, central.connect(&config)).await;
            if let Ok(Ok(link)) = result {
                let sequence = self.sequence.get().wrapping_add(1);
                self.sequence.set(sequence);
                if matches!(
                    with_timeout(EXCHANGE_TIMEOUT, ECHO.exchange(stack, &link, sequence)).await,
                    Ok(Ok(()))
                ) {
                    self.completed.set(self.completed.get().saturating_add(1));
                } else {
                    self.failed.set(self.failed.get().saturating_add(1));
                }
                link.disconnect();
                with_timeout(CONNECT_TIMEOUT, disconnected(&link))
                    .await
                    .map_err(|_| GattRunError::Host(Error::Timeout.into()))?;
            } else {
                self.failed.set(self.failed.get().saturating_add(1));
            }
            Timer::after(RECONNECT_DELAY).await;
        }
    }
}

async fn disconnected(link: &Connection<'_, HostPacketPool>) {
    while !matches!(link.next().await, ConnectionEvent::Disconnected { .. }) {}
}
