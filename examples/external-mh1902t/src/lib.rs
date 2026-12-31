//! Synthetic, offline consumer of the public chip API. No register access.
#![no_std]
#![forbid(unsafe_code)]

use mh1902t_chip::{Conflict, PinPlan, Route};

/// Reserve the debug port and the selected serial routes together.
///
/// # Errors
/// Returns the first conflicting pad without publishing a partial plan.
pub fn serial_plan() -> Result<PinPlan, Conflict> {
    let mut pins = PinPlan::default();
    pins.reserve(Route::Uart0)?;
    #[cfg(feature = "uart1")]
    pins.reserve(Route::Uart1)?;
    #[cfg(feature = "uart2")]
    pins.reserve_uart2_pc10()?;
    Ok(pins)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mh1902t_chip::Pad;

    #[test]
    fn selected_routes_only() -> Result<(), Conflict> {
        let mut pins = serial_plan()?;
        assert_eq!(pins.reserve(Route::Uart0), Err(Conflict::Pad(Pad::Pa0)));
        for (pad, used) in [
            (Pad::Pd4, cfg!(feature = "uart1")),
            (Pad::Pd5, cfg!(feature = "uart1")),
            #[cfg(feature = "uart2")]
            (Pad::Pc10, true),
            (Pad::Pc15, cfg!(feature = "uart2")),
            (Pad::Pc13, false),
        ] {
            let expected = if used {
                Err(Conflict::Pad(pad))
            } else {
                Ok(())
            };
            assert_eq!(pins.reserve_pad(pad), expected);
        }
        Ok(())
    }

    #[cfg(any(feature = "uart1", feature = "uart2"))]
    use mh1902t_chip::peripherals::uart::{Error, Instance, Uart};

    #[cfg(any(feature = "uart1", feature = "uart2"))]
    fn check_inactive_read<P: Instance>(mut port: Uart<P, 16, 16>, sentinel: u8) {
        let mut data = [sentinel];
        assert_eq!(port.read(&mut data), Err(Error::NotRunning));
        assert_eq!(data, [sentinel]);
    }

    #[cfg(feature = "uart1")]
    #[test]
    fn inactive_uart1_rejects_reads() {
        use mh1902t_chip::peripherals::uart1::{IRQ, Uart1};
        assert_eq!(IRQ, 6);
        check_inactive_read(Uart1::new(), 0x55);
    }

    #[cfg(feature = "uart2")]
    #[test]
    fn inactive_uart2_rejects_reads() {
        use mh1902t_chip::peripherals::uart2::{IRQ, Uart2};
        assert_eq!(IRQ, 29);
        check_inactive_read(Uart2::new(), 0xaa);
    }
}
