use moteframe_core::SpiWrite;

use super::{Config, Error};

// FR802x reference manual v1.5, SPI (§8), and SDK v0.3.6 driver_spi.h.
// Hardware select is left unmuxed.
#[derive(Clone, Copy)]
#[repr(usize)]
pub(super) enum Register {
    Control = 0x00,
    Control1 = 0x04,
    Divider = 0x08,
    Data = 0x0c,
    Status = 0x10,
    InterruptMask = 0x14,
    RawInterrupt = 0x18,
    FifoClear = 0x28,
}

const ENABLE: u32 = 1 << 8;
// CTRL1.DMACR and TXMSBMASK affect transfers. FIFO interrupt thresholds
// do not matter with DMA and all four interrupt sources disabled.
const TRANSFER_CONTROL1: u32 = (3 << 24) | (0xff << 16);
const INTERRUPT_ENABLES: u32 = 0xf;
const EIGHT_BITS: u32 = 7;
const BUSY: u32 = 1;
const TX_EMPTY: u32 = 1 << 1;
const TX_SPACE: u32 = 1 << 2;
const RX_READY: u32 = 1 << 3;
const TX_COUNT: u32 = 0x1f << 16;
const RECEIVE_OVERFLOW: u32 = 1;
const FIFO_DEPTH: usize = 16;
const POLL_LIMIT: u32 = 1 << 18;

pub(super) trait Registers {
    fn read(&mut self, register: Register) -> u32;
    fn write(&mut self, register: Register, value: u32);
}

pub(super) struct Engine<R, C> {
    pub(super) io: R,
    pub(super) clock: C,
    timeout_us: u32,
    faulted: bool,
}

impl<R: Registers, C: FnMut() -> u32> Engine<R, C> {
    pub(super) fn start(mut io: R, clock: C, config: Config) -> Result<Self, Error> {
        // TFE resets low while disabled, even with zero bytes queued.
        if io.read(Register::Status) & (BUSY | RX_READY | TX_COUNT) != 0 {
            return Err(Error::NotIdle);
        }
        if io.read(Register::RawInterrupt) & RECEIVE_OVERFLOW != 0 {
            return Err(Error::Receive);
        }
        let control = config.mode as u32 | EIGHT_BITS;
        io.write(Register::InterruptMask, 0);
        Self::stop(&mut io);
        io.write(Register::Control, control);
        io.write(Register::Control1, 0);
        io.write(Register::Divider, u32::from(config.divider));
        // Never start a transfer with a stale DMA or interrupt setup.
        if io.read(Register::Control) != control
            || io.read(Register::Control1) & TRANSFER_CONTROL1 != 0
            || io.read(Register::InterruptMask) & INTERRUPT_ENABLES != 0
            || io.read(Register::Divider) != u32::from(config.divider)
        {
            Self::stop(&mut io);
            return Err(Error::Configuration);
        }
        io.write(Register::Control, control | ENABLE);
        if io.read(Register::Control) != (control | ENABLE) {
            Self::stop(&mut io);
            return Err(Error::Configuration);
        }
        Ok(Self {
            io,
            clock,
            timeout_us: config.timeout_us.get(),
            faulted: false,
        })
    }

    fn stop(io: &mut R) {
        let control = io.read(Register::Control) & !ENABLE;
        io.write(Register::Control, control);
        io.write(Register::FifoClear, 3);
        // Complete the FIFO reset sequence with the SDK's dummy DR read.
        let _ = io.read(Register::Data);
    }

    fn transfer(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let start = (self.clock)();
        if self.io.read(Register::Status) & (BUSY | TX_EMPTY | RX_READY) != TX_EMPTY {
            return Err(Error::NotIdle);
        }
        let (mut sent, mut drained) = (0, 0);
        for _ in 0..POLL_LIMIT {
            if (self.clock)().wrapping_sub(start) >= self.timeout_us {
                return Err(Error::Timeout);
            }
            if self.io.read(Register::RawInterrupt) & RECEIVE_OVERFLOW != 0 {
                return Err(Error::Receive);
            }
            let status = self.io.read(Register::Status);
            if status & RX_READY != 0 {
                if drained == sent {
                    return Err(Error::Receive);
                }
                self.io.read(Register::Data);
                drained += 1;
            }
            if drained == bytes.len() && status & (BUSY | TX_EMPTY) == TX_EMPTY {
                // A preemption may have occurred between the timer and status reads.
                if (self.clock)().wrapping_sub(start) >= self.timeout_us {
                    return Err(Error::Timeout);
                }
                return Ok(());
            }
            if sent - drained < FIFO_DEPTH
                && status & TX_SPACE != 0
                && let Some(&byte) = bytes.get(sent)
            {
                // A preemption during FIFO observation may have used the remaining budget.
                if (self.clock)().wrapping_sub(start) >= self.timeout_us {
                    return Err(Error::Timeout);
                }
                self.io.write(Register::Data, u32::from(byte));
                sent += 1;
            }
        }
        Err(Error::Timeout)
    }
}

impl<R: Registers, C: FnMut() -> u32> SpiWrite for Engine<R, C> {
    type Error = Error;

    fn write(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if self.faulted {
            return Err(Error::RecoveryRequired);
        }
        if bytes.is_empty() {
            return Ok(());
        }
        let result = self.transfer(bytes);
        if result.is_err() {
            self.faulted = true;
            // Keep clock polarity while stopping and discarding queued bytes.
            // The caller still owns select and any partial panel command.
            Self::stop(&mut self.io);
        }
        result
    }
}
