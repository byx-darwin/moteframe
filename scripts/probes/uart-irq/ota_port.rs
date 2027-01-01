//! Adapter from the staged OTA port to the existing RAM-only QSPI model.
//! All addresses are synthetic. No commands go to an actual controller.
use core::{ops::Range, task::Poll};
use mh1902t_chip::peripherals::qspi::{
    BASE, Geometry, Identification, Model, Probe, Profile,
    offline::{Budget, Edge, Error, Fault as Injection, Image, Request, Uart, Window},
};
use moteframe_ota::durable::{Backend, Fault, Mutation, PAGE, SECTOR};

pub(super) const STAGE: u32 = BASE + 0x50000;

fn identify() -> Identification<'static> {
    let profile = Profile {
        jedec: [0xef, 0x40, 0x13],
        geometry: Geometry {
            capacity: 524_288,
            page: PAGE,
            sector: SECTOR,
        },
        status: [4, 2],
        protected: &[BASE + SECTOR..STAGE, STAGE + 139_264..BASE + 524_288],
    };
    let model = Model::new(profile.jedec, profile.status, 2);
    let mut probe = Probe::new(model, profile, 0, 64, 64).unwrap();
    for tick in 0..=64 {
        if let Some(id) = probe.step(tick).unwrap() {
            return id;
        }
    }
    panic!()
}

// Each dispatch is a separate synthetic maintenance interval. The busy
// step between commands models servicing both UARTs, edges and the tick.
// These inputs are test values, never a hardware timing guarantee.
fn interval() -> Window {
    Window::new(Budget {
        resident: true,
        independent_clock: true,
        program_us: 25,
        erase_us: 500,
        overhead_us: 10,
        tick_us: 940,
        monitor_us: 5000,
        watchdog_us: 7000,
        uart: [Uart::Receiving {
            baud: 115_200,
            free: 16,
        }; 2],
        edges: [Edge::Live {
            spacing_us: 2000,
            pending: false,
        }; 2],
    })
}

pub(super) struct Port<'a, const N: usize> {
    image: &'a mut Image<N>,
    id: Identification<'static>,
    outstanding: Option<u32>,
    busy: bool,
    cut: bool,
    pub(super) first_sector: u32,
}

impl<'a, const N: usize> Port<'a, N> {
    // The phase 2 image starts with zero bytes. Initialize only the new
    // journal sectors once, never when reconstructing the receiver.
    pub(super) fn fresh(image: &'a mut Image<N>, journals: [u32; 2], cut: bool) -> Self {
        assert_eq!(image.issued(), 0);
        let id = identify();
        for start in journals {
            let mut plan = image
                .begin(id, Request::Erase(start..start + SECTOR))
                .unwrap();
            plan.step(&mut interval(), Injection::None).unwrap();
            assert!(plan.complete());
        }
        Self {
            image,
            id,
            outstanding: None,
            busy: false,
            cut,
            first_sector: 0,
        }
    }

    pub(super) fn issued(&self) -> u64 {
        self.image.issued()
    }
}

fn fault(error: Error) -> Fault {
    if matches!(error, Error::Uncertain(..)) {
        Fault::Uncertain
    } else {
        Fault::Refused
    }
}

impl<const N: usize> Backend for Port<'_, N> {
    fn permits(&self, span: Range<u32>) -> bool {
        !span.is_empty()
            && span.start >= STAGE
            && span.end <= STAGE + N as u32
            && self.id.offset(span.start, span.end - span.start).is_ok()
    }

    fn read(&mut self, address: u32, out: &mut [u8]) -> Result<Poll<()>, Fault> {
        if self.outstanding.is_some()
            || out.len() > PAGE as usize
            || !self.permits(
                address
                    ..address
                        .checked_add(out.len() as u32)
                        .ok_or(Fault::Refused)?,
            )
        {
            return Err(Fault::Refused);
        }
        let at = (address - STAGE) as usize;
        out.copy_from_slice(&self.image.bytes()[at..at + out.len()]);
        Ok(Poll::Ready(()))
    }

    fn submit(&mut self, ticket: u32, address: u32, cmd: Mutation<'_>) -> Result<Poll<()>, Fault> {
        if self.outstanding.is_some() {
            return Err(Fault::Uncertain);
        }
        let (request, injection) = match cmd {
            Mutation::Erase => (
                Request::Erase(address..address.checked_add(SECTOR).ok_or(Fault::Refused)?),
                Injection::None,
            ),
            Mutation::Program(data) => {
                if data.len() > (PAGE - address % PAGE) as usize {
                    return Err(Fault::Refused);
                }
                let inject = if self.cut && address == STAGE {
                    Injection::PowerCut(PAGE)
                } else {
                    Injection::None
                };
                (Request::Program(address, data), inject)
            }
        };
        let mut plan = self.image.begin(self.id, request).map_err(fault)?;
        plan.step(&mut interval(), injection).map_err(fault)?;
        assert!(plan.complete());
        if address < STAGE + SECTOR {
            self.first_sector += 1;
        }
        self.outstanding = Some(ticket);
        self.busy = true;
        Ok(Poll::Ready(()))
    }

    fn complete(&mut self) -> Result<Poll<u32>, Fault> {
        if core::mem::take(&mut self.busy) {
            return Ok(Poll::Pending);
        }
        self.outstanding
            .take()
            .map(Poll::Ready)
            .ok_or(Fault::Uncertain)
    }
}
