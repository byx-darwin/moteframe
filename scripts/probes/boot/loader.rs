//! Offline loader. Only the MPS2 build can access the simulator's SRAM.
//! The target-linked ELF retains the same decision engine but cannot jump.
#![no_std]
#![no_main]
mod fixture;
use core::{
    arch::{asm, global_asm},
    ops::Range,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
    task::Poll,
};
use fixture::*;
use moteframe_ota::{
    durable::{Backend, Error, Fault, Mutation, Storage, boot::*},
    release::Runtime,
};
use p256::ecdsa::VerifyingKey;

// SAFETY: the model exclusively owns this table, RAM initialization and
// the masked reset entry. No third-party ISR or RTOS is linked in the loader.
global_asm!(
    mh1902t_rt::startup!(""),
    entry = sym boot,timer0 = const 0,uart1 = const 0,uart2 = const 0,
);

static DATA: AtomicU32 = AtomicU32::new(0x5a);
static BSS: AtomicU32 = AtomicU32::new(0);

fn stop() -> ! {
    report(c"STOP loader\n")
}

fn report(message: &'static core::ffi::CStr) -> ! {
    #[cfg(not(feature = "mps2"))]
    let _ = message;
    // SAFETY: no peripheral access. Only MPS2 uses semihosting, and
    // neither configuration can re-enter a partially installed image.
    unsafe {
        #[cfg(feature = "mps2")]
        {
            asm!("bkpt #0xab",inout("r0") 4_u32=>_,inout("r1") message.as_ptr()=>_,options(nostack));
            asm!("bkpt #0xab",in("r0") 0x18_u32,in("r1") 0x20023_u32,options(noreturn));
        }
        #[cfg(not(feature = "mps2"))]
        asm!("b .", options(noreturn));
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    stop()
}

macro_rules! trap {
    ($name:ident,$n:literal)=>{
        // SAFETY: the model owns all exception vectors. No RAM is required.
        #[unsafe(no_mangle)]
        extern "C" fn $name()->!{
            // SAFETY: no return, data access or uninitialized register reads.
            unsafe{asm!("movs r0, {n}",n=const $n,out("r0") _,options(nostack));}
            stop()
        }
    };
}
trap!(Unexpected, 1);
trap!(HardFault, 2);
trap!(Svc, 3);
trap!(PendSv, 4);
trap!(SysTick, 5);

// Strictly an in-memory NOR over a borrowed synthetic span. Address values
// supplied by manifests or callers are never used as machine pointers.
struct Ram<'a> {
    base: u32,
    bytes: &'a mut [u8],
    ticket: Option<u32>,
}
impl Ram<'_> {
    fn span(&self, at: u32, n: usize) -> Result<Range<usize>, Fault> {
        let offset = at.checked_sub(self.base + APP).ok_or(Fault::Refused)? as usize;
        let end = offset.checked_add(n).ok_or(Fault::Refused)?;
        if end > self.bytes.len() {
            return Err(Fault::Refused);
        }
        Ok(offset..end)
    }
}

impl Backend for Ram<'_> {
    fn permits(&self, r: Range<u32>) -> bool {
        !r.is_empty()
            && ((r.start >= self.base + APP && r.end <= self.base + APP + SLOT)
                || (r.start >= self.base + 0x72000 && r.end <= self.base + 0x74000))
    }
    fn read(&mut self, at: u32, out: &mut [u8]) -> Result<Poll<()>, Fault> {
        if self.ticket.is_some() {
            return Err(Fault::Uncertain);
        }
        out.copy_from_slice(&self.bytes[self.span(at, out.len())?]);
        Ok(Poll::Ready(()))
    }
    fn submit(&mut self, t: u32, at: u32, cmd: Mutation<'_>) -> Result<Poll<()>, Fault> {
        if self.ticket.is_some() {
            return Err(Fault::Uncertain);
        }
        let n = match cmd {
            Mutation::Erase if at.is_multiple_of(4096) => 4096,
            Mutation::Program(data) if data.len() <= (256 - at % 256) as usize => data.len(),
            _ => return Err(Fault::Refused),
        };
        let span = self.span(at, n)?;
        if !self.permits(at..at + n as u32) {
            return Err(Fault::Refused);
        }
        match cmd {
            Mutation::Erase => self.bytes[span].fill(0xff),
            Mutation::Program(d) => {
                if self.bytes[span.clone()]
                    .iter()
                    .zip(d)
                    .any(|(a, b)| a & b != *b)
                {
                    return Err(Fault::Refused);
                }
                self.bytes[span].copy_from_slice(d);
            }
        }
        self.ticket = Some(t);
        Ok(Poll::Ready(()))
    }
    fn complete(&mut self) -> Result<Poll<u32>, Fault> {
        self.ticket.take().map(Poll::Ready).ok_or(Fault::Uncertain)
    }
}

// Trusted metadata is injected separately from the NOR snapshot. Production
// equivalents belong in an independently provisioned trust store.
fn decide(control: &[u8; 147], bytes: &mut [u8]) -> Result<Entry, Error> {
    let base = if cfg!(feature = "mps2") {
        0x0010_0000
    } else {
        0x0100_0000
    };
    if bytes.len() != SIZE {
        return Err(Error::Layout);
    }
    let m = map(base);
    let p = policy(
        match control[1] {
            1 => Runtime::BareMetal,
            2 => Runtime::FreeRtos,
            _ => return Err(Error::Identity),
        },
        base,
    );
    let key = VerifyingKey::from_sec1_bytes(&control[2..67]).map_err(|_| Error::Identity)?;
    let prior = Identity::from_manifest(&metadata(&p, 0, control[67..107].try_into().unwrap()));
    let next = Identity::from_manifest(&metadata(&p, 1, control[107..147].try_into().unwrap()));
    let mut owner = Storage::new(Ram {
        base,
        bytes,
        ticket: None,
    });
    let trust = Trust {
        policy: &p,
        confirmed: prior,
        approved: Some(next),
        key: &key,
        prerequisites: PRE,
    };
    // Replay the old anchor before atomic advancement and the new one
    // afterwards. Do not infer either grant from boot records.
    let activation = match control[0] {
        0 | 2 => drive(&mut owner, &m, trust, Request::Install(1))?,
        1 | 3 => drive(&mut owner, &m, trust, Request::PowerOn)?,
        4 => return trusted_power_on(&mut owner, &m, trust, next),
        _ => return Err(Error::Order),
    };
    match (control[0], activation) {
        (0, Outcome::Trial { trial, entry }) if trial.candidate() == next => Ok(entry),
        (
            1,
            Outcome::Ready {
                confirmed, entry, ..
            },
        ) if confirmed == prior => Ok(entry),
        (2, Outcome::Trial { trial, .. }) => {
            // Synthetic local health event only. No elapsed time implies health.
            if !matches!(drive(&mut owner,&m,trust,Request::Confirm(trial))?,
                Outcome::Advance{confirmed,..} if confirmed==next)
            {
                return Err(Error::Order);
            }
            trusted_power_on(&mut owner, &m, trust, next)
        }
        (3, Outcome::Advance { confirmed, .. }) if confirmed == next => {
            trusted_power_on(&mut owner, &m, trust, next)
        }
        _ => Err(Error::Order),
    }
}

fn trusted_power_on(
    owner: &mut Storage<Ram<'_>>,
    m: &Map<'_>,
    prior: Trust<'_>,
    next: Identity,
) -> Result<Entry, Error> {
    let mut policy = prior.policy.clone();
    policy.current_sequence = next.sequence();
    policy.inactive_slot = prior.confirmed.slot();
    let advanced = Trust {
        policy: &policy,
        confirmed: next,
        approved: None,
        ..prior
    };
    match drive(owner, m, advanced, Request::PowerOn)? {
        Outcome::Ready {
            entry, confirmed, ..
        } if confirmed == next => Ok(entry),
        _ => Err(Error::Order),
    }
}

extern "C" fn boot() -> ! {
    if DATA.swap(0, Relaxed) != 0x5a || BSS.swap(1, Relaxed) != 0 {
        stop();
    }
    #[cfg(not(feature = "mps2"))]
    {
        // Retain all decision and verification paths in the link budget,
        // but provide no media provider or handoff on a physical target.
        core::hint::black_box(decide as fn(&[u8; 147], &mut [u8]) -> Result<Entry, Error>);
        stop();
    }
    #[cfg(feature = "mps2")]
    {
        // SAFETY: MPS2 SSRAM is loaded by the offline probe. Metadata and
        // medium are disjoint, outside the loader and the stack. This is the
        // sole entry with masked interrupts, no DMA and no outstanding leases.
        let result = unsafe {
            decide(
                &*(0x0018_0000 as *const [u8; 147]),
                core::slice::from_raw_parts_mut(0x0011_0000 as *mut u8, SIZE),
            )
        };
        let entry = match result {
            Ok(entry) => entry,
            Err(Error::Identity) => report(c"STOP identity\n"),
            Err(Error::Verify) => report(c"STOP digest\n"),
            Err(Error::Dirty) => report(c"STOP journal\n"),
            Err(Error::Vectors) => report(c"STOP vectors\n"),
            _ => stop(),
        };
        if entry.vtor != 0x0011_0000 || entry.msp != 0x2001_0000 {
            stop();
        }
        // SAFETY: all borrows ended. The authenticated APP has its own Reset
        // with VTOR setup and RAM init. No return or stack use after MSR.
        unsafe {
            asm!("cpsid i","dsb","isb","msr msp, {stack}","bx {reset}",
                 stack=in(reg)entry.msp,reset=in(reg)entry.reset,options(noreturn));
        }
    }
}
