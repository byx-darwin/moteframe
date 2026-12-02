//! Execute read-only NOR commands inside an SRAM island while the caller uses XIP.
const SRAM_START: u32 = 0x2000_0000;
const SRAM_END: u32 = 0x2001_8000;

fn sram_vectors(table: u32) -> bool {
    table.is_multiple_of(512) && (SRAM_START..=SRAM_END - 67 * 4).contains(&table)
}
fn valid_context(table: u32, command: u32, stall: u32, nmi: u32, hardfault: u32, sp: u32) -> bool {
    let thumb_sram = |ptr| (SRAM_START..SRAM_END).contains(&ptr) && ptr & 1 == 1;
    sram_vectors(table)
        && [command, stall, nmi, hardfault].into_iter().all(thumb_sram)
        && (SRAM_START + 64..=SRAM_END).contains(&sp)
        && sp.is_multiple_of(4)
}

#[cfg(target_arch = "arm")]
mod hardware {
    use super::{SRAM_END, sram_vectors, valid_context};
    use crate::flash::{Error, check_setup};
    use core::arch::{asm, global_asm};
    global_asm!(include_str!("stig.s"), options(raw));
    unsafe extern "C" {
        fn fr26_stig_read(op: u32, addr: u32, out: *mut u32, stall: extern "C" fn() -> !);
        static fr26_stig_end: u8;
    }

    pub(crate) fn command_range() -> core::ops::Range<usize> {
        ((fr26_stig_read as *const () as usize) & !1)..((&raw const fr26_stig_end) as usize)
    }

    pub(crate) struct Reader(extern "C" fn() -> !);

    impl Reader {
        /// # Safety
        /// See the XIP/public entry. The caller owns the complete SRAM execution context.
        pub(crate) unsafe fn open(stall: extern "C" fn() -> !) -> Result<Self, Error> {
            // SAFETY: Cortex-M VTOR is readable by the privileged board owner.
            let table = unsafe { (0xe000_ed08 as *const u32).read_volatile() };
            if !sram_vectors(table) {
                return Err(Error::NotReady);
            }
            let sp: u32;
            // SAFETY: the validated table is in powered SRAM supplied by the caller.
            let (nmi, fault) = unsafe {
                asm!("mov {}, sp",out(reg) sp,options(nomem, nostack, preserves_flags));
                (
                    ((table + 8) as *const u32).read_volatile(),
                    ((table + 12) as *const u32).read_volatile(),
                )
            };
            let cmd = fr26_stig_read as *const () as u32;
            let end = command_range().end as u32;
            if end <= cmd
                || end > SRAM_END
                || !valid_context(table, cmd, stall as usize as u32, nmi, fault, sp)
            {
                return Err(Error::NotReady);
            }
            check_setup(|addr| {
                // SAFETY: validation reads clock/pad state before any controller MMIO.
                unsafe { (addr as *const u32).read_volatile() }
            })?;
            Ok(Self(stall))
        }
        fn read(&self, op: u32, address: u32) -> [u32; 2] {
            let mut words = [0; 2];
            // SAFETY: open validated SRAM code, fault paths and stack. Only these
            // internal single-lane read opcodes are issued while holding the board lease.
            unsafe {
                fr26_stig_read(op, address, words.as_mut_ptr(), self.0);
            }
            words
        }
        pub(crate) fn id(&self) -> Result<[u8; 3], Error> {
            const ID: u32 = 0x9fa0_0000;
            let a = self.read(ID, 0)[0] & 0xff_ffff;
            let b = self.read(ID, 0)[0] & 0xff_ffff;
            let [m, t, d, _] = a.to_le_bytes();
            if a != b || matches!(m, 0 | 0xff) {
                Err(Error::InvalidId)
            } else {
                Ok([m, t, d])
            }
        }
        #[cfg(feature = "radio")]
        pub(crate) fn security_record(&self, offset: u32) -> [u8; 8] {
            let [low, high] = self.read(0x48fa_0080, offset);
            let mut bytes = [0; 8];
            bytes[..4].copy_from_slice(&low.to_le_bytes());
            bytes[4..].copy_from_slice(&high.to_le_bytes());
            bytes
        }
    }
    /// Read two matching NOR identities with an XIP caller.
    ///
    /// # Safety
    /// Use in privileged context with exclusive QSPI0/cache, no concurrent bus
    /// masters and powered SRAM for the command, active stack, vector table,
    /// complete unmaskable exception handlers and nonreturning fault handler.
    /// Keep these resources and normal QSPI clock/pad/Flash settings stable.
    /// A controller timeout transfers control to `stall` with IRQs masked.
    pub unsafe fn read_jedec_id_xip(stall: extern "C" fn() -> !) -> Result<[u8; 3], Error> {
        // SAFETY: the caller owns the XIP/SRAM execution context described above.
        unsafe { Reader::open(stall) }?.id()
    }
}
#[cfg(all(target_arch = "arm", feature = "radio"))]
pub(crate) use hardware::Reader;
#[cfg(all(target_arch = "arm", feature = "qspi"))]
pub(crate) use hardware::command_range;
#[cfg(target_arch = "arm")]
pub use hardware::read_jedec_id_xip;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xip_command_and_fault_handlers_must_all_execute_from_sram() {
        let table = 0x2000_2400;
        let code = 0x2000_2001;
        assert!(valid_context(
            table,
            code,
            code,
            code,
            0x2001_0101,
            0x2001_7ff8
        ));
        for invalid in [0x1000_2001, 0x2001_8001, 0x2000_2000] {
            assert!(!valid_context(
                table,
                invalid,
                code,
                code,
                code,
                0x2000_4008
            ));
            assert!(!valid_context(
                table,
                code,
                invalid,
                code,
                code,
                0x2000_4008
            ));
            assert!(!valid_context(
                table,
                code,
                code,
                invalid,
                code,
                0x2000_4008
            ));
            assert!(!valid_context(
                table,
                code,
                code,
                code,
                invalid,
                0x2000_4008
            ));
        }
        assert!(!valid_context(
            table + 4,
            code,
            code,
            code,
            code,
            0x2000_4008
        ));
        assert!(!valid_context(
            0x1000_0000,
            code,
            code,
            code,
            code,
            0x2000_4008
        ));
        assert!(!valid_context(table, code, code, code, code, 0x2000_0008));
    }
}
