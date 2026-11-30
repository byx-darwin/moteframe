//! Restore the P25Q80 volatile protection baseline after ROM installation.
pub(super) fn ensure<const RECOVER_WEL: bool>(mut command: impl FnMut(u32, u32) -> u32) -> bool {
    const SR1: u32 = 0x0580_0000;
    const SR2: u32 = 0x3580_0000;
    const LOCKED: u32 = 0x7c;

    if command(0x9fa0_0000, 0) & 0xff_ffff != 0x14_6085 || command(SR2, 0) & 255 != 2 {
        return false;
    }
    let mut status = command(SR1, 0) & 255;
    if RECOVER_WEL && status == 2 {
        // A powered reset between WREN and a journal write leaves the
        // unlocked NOR idle with WEL set. Clear and verify that latch first.
        command(0x0400_0000, 0);
        status = command(SR1, 0) & 255;
        if status != 0 {
            return false;
        }
    }
    match status {
        LOCKED => true,
        0 => {
            // Volatile status-write enable followed by a single SR1 byte. Preserve QE in SR2.
            command(0x5000_0000, 0);
            command(0x0100_8000, LOCKED);
            command(SR1, 0) & 255 == LOCKED && command(SR2, 0) & 255 == 2
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::ensure;
    fn check<const RECOVER_WEL: bool>(script: &[(u32, u32, u32)], expected: bool) {
        let mut steps = script.iter().copied();
        let ok = ensure::<RECOVER_WEL>(|op, data| {
            let (want_op, want_data, reply) = steps.next().unwrap();
            assert_eq!((op, data), (want_op, want_data));
            reply
        });
        assert_eq!(ok, expected);
        assert_eq!(steps.next(), None);
    }

    fn run(script: &[(u32, u32, u32)], expected: bool) {
        check::<false>(script, expected);
    }

    const ID: (u32, u32, u32) = (0x9fa0_0000, 0, 0x146085);
    const QE: (u32, u32, u32) = (0x3580_0000, 0, 2);
    const LOCKED: (u32, u32, u32) = (0x0580_0000, 0, 0x7c);
    const OPEN: (u32, u32, u32) = (0x0580_0000, 0, 0);
    const ARM: (u32, u32, u32) = (0x5000_0000, 0, 0);
    const LOCK: (u32, u32, u32) = (0x0100_8000, 0x7c, 0);

    #[test]
    fn accepts_existing_protection_without_writing() {
        run(&[ID, QE, LOCKED], true);
    }

    #[test]
    fn restores_rom_state_and_verifies_both_registers() {
        run(&[ID, QE, OPEN, ARM, LOCK, LOCKED, QE], true);
        run(&[ID, QE, OPEN, ARM, LOCK, OPEN], false);
        run(&[ID, QE, OPEN, ARM, LOCK, LOCKED, (QE.0, 0, 0)], false);
    }

    #[test]
    fn unexpected_device_or_status_never_arms_a_write() {
        run(&[(ID.0, 0, 0)], false);
        run(&[ID, (QE.0, 0, 0)], false);
        for bits in [1, 2, 4, 0x80] {
            run(&[ID, QE, (OPEN.0, 0, bits)], false);
        }
    }

    #[test]
    fn journal_startup_clears_idle_wel_and_refuses_a_failed_clear() {
        let wel = (OPEN.0, 0, 2);
        let wrdi = (0x0400_0000, 0, 0);
        check::<true>(&[ID, QE, wel, wrdi, OPEN, ARM, LOCK, LOCKED, QE], true);
        check::<true>(&[ID, QE, wel, wrdi, wel], false);
        check::<true>(&[ID, QE, (OPEN.0, 0, 3)], false);
        check::<true>(&[ID, (QE.0, 0, 0)], false);
    }
}
