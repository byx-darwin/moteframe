//! Synthetic adapter. Only phase 2 Image issues simulated erase/program
//! operations. It remains alive across all receiver and loader resets.
use super::fixture::{APP, END, SIZE, SLOT};
use core::{ops::Range, task::Poll};
use mh1902t_chip::peripherals::qspi::{
    BASE, Geometry, Identification, Model, Probe, Profile,
    offline::{Budget, Edge, Error, Fault as Injection, Image, Request, Uart, Window},
};
use moteframe_ota::durable::{Backend, Fault, Mutation, PAGE, SECTOR};

fn identify() -> Identification<'static> {
    let profile = Profile {
        jedec: [0xef, 0x40, 0x13],
        geometry: Geometry {
            capacity: 524_288,
            page: PAGE,
            sector: SECTOR,
        },
        status: [4, 2],
        protected: &[BASE + SECTOR..BASE + APP, BASE + END..BASE + 524_288],
    };
    let mut p = Probe::new(
        Model::new(profile.jedec, profile.status, 2),
        profile,
        0,
        64,
        64,
    )
    .unwrap();
    for tick in 0..=64 {
        if let Some(id) = p.step(tick).unwrap() {
            return id;
        }
    }
    panic!()
}

fn window() -> Window {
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
            baud: 115200,
            free: 16,
        }; 2],
        edges: [Edge::Live {
            spacing_us: 2000,
            pending: false,
        }; 2],
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Receive,
    Loader,
    RefuseSecond,
    CutFirst,
}

pub struct Nor {
    base: u32,
    sectors: Vec<Image<4096>>,
    id: Identification<'static>,
    ticket: Option<u32>,
    busy: bool,
    pub mode: Mode,
    pub erased: Vec<u32>,
}

impl Nor {
    pub fn fresh(base: u32) -> Self {
        let id = identify();
        let mut sectors = Vec::with_capacity(SIZE / 4096);
        for a in (BASE + APP..BASE + END).step_by(4096) {
            let mut image = Image::new(a, a..a + SECTOR);
            {
                let mut p = image.begin(id, Request::Erase(a..a + SECTOR)).unwrap();
                p.step(&mut window(), Injection::None).unwrap();
                assert!(p.complete());
            }
            sectors.push(image);
        }
        Self {
            base,
            sectors,
            id,
            busy: false,
            ticket: None,
            mode: Mode::Loader,
            erased: Vec::new(),
        }
    }

    fn locate(&self, at: u32) -> (usize, u32) {
        let relative = at - self.base;
        (((relative - APP) / SECTOR) as usize, BASE + relative)
    }

    pub fn seed(&mut self, at: u32, raw: &[u8]) {
        assert_eq!(at % SECTOR, 0);
        for (i, bytes) in raw.chunks(4096).enumerate() {
            let (index, address) = self.locate(at + i as u32 * SECTOR);
            let mut plan = self.sectors[index]
                .begin(self.id, Request::Program(address, bytes))
                .unwrap();
            while !plan.complete() {
                plan.step(&mut window(), Injection::None).unwrap();
            }
        }
    }

    pub fn snapshot(&self) -> Vec<u8> {
        self.sectors
            .iter()
            .flat_map(|s| s.bytes().iter().copied())
            .collect()
    }
    pub fn issued(&self) -> u64 {
        self.sectors.iter().map(Image::issued).sum()
    }
    pub fn still_isolated(&mut self) {
        let (idx, a) = self.locate(self.erased[0]);
        let span = a..a + SECTOR;
        assert!(matches!(
            self.sectors[idx].begin(self.id, Request::Erase(span)),
            Err(Error::Uncertain(..))
        ));
    }
}

fn report(e: Error) -> Fault {
    if matches!(e, Error::Uncertain(..)) {
        Fault::Uncertain
    } else {
        Fault::Refused
    }
}

impl Backend for &mut Nor {
    fn permits(&self, r: Range<u32>) -> bool {
        if r.is_empty() || r.start < self.base || r.end > self.base + END {
            return false;
        }
        let lo = r.start - self.base;
        let hi = r.end - self.base;
        let allowed = if self.mode == Mode::Receive {
            (lo >= APP + SLOT && hi <= APP + 2 * SLOT) || (lo >= 0x70000 && hi <= 0x72000)
        } else {
            (lo >= APP && hi <= APP + SLOT) || (lo >= 0x72000 && hi <= 0x74000)
        };
        allowed && self.id.offset(BASE + lo, hi - lo).is_ok()
    }
    fn read(&mut self, at: u32, out: &mut [u8]) -> Result<Poll<()>, Fault> {
        if self.ticket.is_some() {
            return Err(Fault::Uncertain);
        }
        if !(self.base + APP..self.base + END).contains(&at) || out.len() > 256 {
            return Err(Fault::Refused);
        }
        let (idx, a) = self.locate(at);
        let offset = (a % SECTOR) as usize;
        let raw = self.sectors[idx]
            .bytes()
            .get(offset..offset + out.len())
            .ok_or(Fault::Refused)?;
        out.copy_from_slice(raw);
        Ok(Poll::Ready(()))
    }
    fn submit(&mut self, t: u32, at: u32, cmd: Mutation<'_>) -> Result<Poll<()>, Fault> {
        if self.ticket.is_some() {
            return Err(Fault::Uncertain);
        }
        let n = match cmd {
            Mutation::Erase => SECTOR,
            Mutation::Program(data) if data.len() <= (PAGE - at % PAGE) as usize => {
                data.len() as u32
            }
            _ => return Err(Fault::Refused),
        };
        if !self.permits(at..at.checked_add(n).ok_or(Fault::Refused)?) {
            return Err(Fault::Refused);
        }
        let (idx, a) = self.locate(at);
        let request = match cmd {
            Mutation::Erase => {
                if self.mode == Mode::RefuseSecond
                    && !self.erased.is_empty()
                    && at < self.base + APP + SLOT
                {
                    return Err(Fault::Refused);
                }
                if at < self.base + APP + SLOT {
                    self.erased.push(at);
                }
                Request::Erase(a..a + SECTOR)
            }
            Mutation::Program(data) => Request::Program(a, data),
        };
        let fault = if self.mode == Mode::CutFirst && at < self.base + APP + SLOT {
            Injection::PowerCut(17)
        } else {
            Injection::None
        };
        let mut plan = self.sectors[idx].begin(self.id, request).map_err(report)?;
        plan.step(&mut window(), fault).map_err(report)?;
        assert!(plan.complete());
        self.ticket = Some(t);
        self.busy = true;
        Ok(Poll::Ready(()))
    }
    fn complete(&mut self) -> Result<Poll<u32>, Fault> {
        if core::mem::take(&mut self.busy) {
            return Ok(Poll::Pending);
        }
        self.ticket.take().map(Poll::Ready).ok_or(Fault::Uncertain)
    }
}
