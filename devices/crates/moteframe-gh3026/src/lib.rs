// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0

//! Bounded plaintext PPG FIFO reads for the Goodix GH3026.
//!
//! The caller supplies the target address and establishes a plaintext profile
//! containing only PPG words. The FIFO protocol follows the [Goodix GH3x2x
//! demo driver v4.3.0.0]: `gh_drv.h` and `gh_drv_registers.h` name the FIFO
//! registers, `gh_drv_interface.c` shows the byte order, and
//! `gh_drv_common.h` and `gh_drv_control.c` describe the word layout and count.
//!
//! [Goodix GH3x2x demo driver v4.3.0.0]: https://github.com/coredevices/pebbleos-nonfree/tree/21704cdc72770da95886210719c735798fd03bd6/gh3x2x/demo_code/demo_kernel_code/driver

#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

use embedded_hal::delay::DelayNs;
use moteframe_i2c::NormalAddress7;
use moteframe_i2c::controller::{Controller, ControllerError};

/// Ordinary 7-bit address when both address straps are low.
pub const ADDRESS: u8 = 0x14;

/// Maximum number of FIFO words read per call.
pub const MAX_FIFO_READ_WORDS: usize = 16;

const INTERRUPT_STATUS_REGISTER: u16 = 0x0508;
const INTERRUPT_STATUS_MASK: u16 = 0x7fff;
const FIFO_WATERMARK_INTERRUPT: u16 = 0x0020;
const FIFO_FULL_INTERRUPT: u16 = 0x0040;
const CHIP_RESET_INTERRUPT: u16 = 0x4000;
const SLOT_ENABLE_REGISTER: u16 = 0x0108;
const FIRST_SLOT_REGISTER: u16 = 0x010a;
const SLOT_REGISTER_STRIDE: u16 = 0x001c;
const SLOT_ROUTE_BYTES: usize = 24;
const FIFO_COUNT_REGISTER: u16 = 0x050a;
const FIFO_DATA_REGISTER: u16 = 0xaaaa;
const FIFO_CAPACITY_WORDS: u16 = 800;
const FIFO_WORD_BYTES: usize = 4;
const BUS_FREE_DELAY_US: u32 = 10;

/// One decoded plaintext PPG word.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct FifoWord {
    /// Zero-based slot index, 0 through 7.
    pub slot: u8,
    /// Zero-based ADC index, 0 through 3.
    pub adc: u8,
    /// Three low bits of the header, preserved as reported by the device.
    pub flags: u8,
    /// Unsigned raw ADC code, 0 through `0xFF_FFFF`.
    pub code: u32,
}

impl FifoWord {
    /// Decodes a four-byte word in wire order from a known plaintext PPG profile.
    #[must_use]
    pub const fn from_bytes([header, high, middle, low]: [u8; 4]) -> Self {
        Self {
            slot: header >> 5,
            adc: (header >> 3) & 0x03,
            flags: header & 0x07,
            code: u32::from_be_bytes([0, high, middle, low]),
        }
    }
}

impl fmt::Debug for FifoWord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FifoWord").finish_non_exhaustive()
    }
}

/// Outcome of one bounded FIFO read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FifoRead {
    /// Number of words reported by the count register before the data read.
    pub available: u16,
    /// Number of words written into the output prefix.
    pub read: usize,
    /// The initial count exceeded the number of words read.
    pub more: bool,
}

/// FIFO transport or count failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The first error returned by the controller.
    Bus(ControllerError),
    /// The reported count in words exceeds the FIFO capacity.
    InvalidFifoCount(u16),
}

impl From<ControllerError> for Error {
    fn from(error: ControllerError) -> Self {
        Self::Bus(error)
    }
}

/// Supported interrupt status bits observed in one register read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InterruptStatus(u16);

impl InterruptStatus {
    /// Raw status bits with the reserved bit removed.
    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// The device reported that its FIFO crossed the configured watermark.
    #[must_use]
    pub const fn fifo_watermark(self) -> bool {
        self.0 & FIFO_WATERMARK_INTERRUPT != 0
    }

    /// The device reported a full FIFO. This is not a count of lost samples.
    #[must_use]
    pub const fn fifo_full(self) -> bool {
        self.0 & FIFO_FULL_INTERRUPT != 0
    }

    /// The device reported a reset. Requalify the optical configuration.
    #[must_use]
    pub const fn chip_reset(self) -> bool {
        self.0 & CHIP_RESET_INTERRUPT != 0
    }
}

/// Failure while sampling or acknowledging interrupt status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterruptError {
    /// The controller did not complete the status read.
    Read(ControllerError),
    /// Clearing a complete status read failed or completed with uncertain results.
    Acknowledge {
        /// The flags that were actually observed before acknowledging.
        status: InterruptStatus,
        /// The original controller error.
        error: ControllerError,
    },
}

/// Slot register words used to inspect an existing optical configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotRegisters {
    /// Control word at slot offset `0x00`.
    pub control: u16,
    /// Detector selection word at slot offset `0x02`.
    pub pd_map: u16,
    /// Background drive word at slot offset `0x12`.
    pub background: u16,
    /// LED driver words at slot offsets `0x14` and `0x16`.
    pub drives: [u16; 2],
}

/// Optical routing fields interpreted using the `GH3x2x` family register layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotRouting {
    /// This slot publishes its configured receivers to the FIFO.
    pub fifo_enabled: bool,
    /// Bitmask of enabled receiver indices, including family variants with RX2/RX3.
    pub receivers: u8,
    /// Detector selector bitmaps for RX0 and RX1. Their meaning depends on input mode.
    pub detector_maps: [u8; 2],
    /// Background LED current code.
    pub background_current: u8,
    /// Output selector for each LED driver, relative to that driver's pin group.
    pub led_selectors: [u8; 2],
    /// Main LED current code for each driver.
    pub led_currents: [u8; 2],
}

impl SlotRegisters {
    /// Interpret the slot fields. Confirm the input mode separately before interpreting
    /// detector bitmaps. Register settings should be checked against the circuit.
    #[must_use]
    pub fn routing(self) -> SlotRouting {
        let [control, _] = self.control.to_le_bytes();
        let [background_current, _] = self.background.to_le_bytes();
        let [current0, selector0] = self.drives[0].to_le_bytes();
        let [current1, selector1] = self.drives[1].to_le_bytes();
        SlotRouting {
            fifo_enabled: control & 0x40 != 0,
            receivers: (control >> 2) & 0x0f,
            detector_maps: self.pd_map.to_le_bytes(),
            background_current,
            led_selectors: [selector0 & 7, selector1 & 7],
            led_currents: [current0, current1],
        }
    }
}

/// FIFO access for one GH3026 at a board-supplied ordinary 7-bit address.
pub struct Gh3026 {
    address: NormalAddress7,
}

impl fmt::Debug for Gh3026 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Gh3026").finish_non_exhaustive()
    }
}

impl Gh3026 {
    /// Selects the target without performing any bus operations.
    #[must_use]
    pub const fn new(address: NormalAddress7) -> Self {
        Self { address }
    }

    /// Read the enable mask and the relevant register words of every enabled slot.
    /// The caller owns power state, exclusive bus access and configuration stability
    /// during the read. The register pointer writes leave the stored configuration
    /// untouched. A controller must support a contiguous 24-byte read.
    /// Wait at least 10 µs after the final STOP before any separate transaction.
    ///
    /// # Errors
    /// Returns the first controller failure without exposing a partial snapshot.
    pub fn read_active_slots(
        &self,
        bus: &mut impl Controller,
        delay: &mut impl DelayNs,
    ) -> Result<[Option<SlotRegisters>; 8], ControllerError> {
        let mut enabled = [0; 2];
        self.read_register(bus, delay, SLOT_ENABLE_REGISTER, &mut enabled)?;
        let mut slots = [None; 8];
        for (index, slot) in (0..8_u16).zip(&mut slots) {
            if enabled[1] & (1 << index) == 0 {
                continue;
            }
            let register = FIRST_SLOT_REGISTER + index * SLOT_REGISTER_STRIDE;
            let mut bytes = [0; SLOT_ROUTE_BYTES];
            self.read_register(bus, delay, register, &mut bytes)?;
            let (words, _) = bytes.as_chunks::<2>();
            let read = |index: usize| u16::from_be_bytes(words[index]);
            *slot = Some(SlotRegisters {
                control: read(0),
                pd_map: read(1),
                background: read(9),
                drives: [read(10), read(11)],
            });
        }
        Ok(slots)
    }

    /// Reads the current interrupt flags and leaves them latched.
    /// The caller owns wake and sleep sequencing and exclusive bus access.
    /// Wait at least 10 µs after the final STOP before any separate transaction.
    ///
    /// # Errors
    /// Returns the first controller error and discards any partial read.
    pub fn interrupt_status(
        &self,
        bus: &mut impl Controller,
        delay: &mut impl DelayNs,
    ) -> Result<InterruptStatus, ControllerError> {
        let mut bytes = [0; 2];
        self.read_register(bus, delay, INTERRUPT_STATUS_REGISTER, &mut bytes)?;
        Ok(InterruptStatus(
            u16::from_be_bytes(bytes) & INTERRUPT_STATUS_MASK,
        ))
    }

    /// Reads the current interrupt flags and acknowledges the supported flags
    /// observed by writing them back to the status register. The caller owns
    /// wake and sleep sequencing, exclusive bus access, and FIFO handling.
    /// Wait at least 10 µs after the final STOP before any separate transaction.
    ///
    /// # Errors
    /// A partial status read is never acknowledged. An error on the final write
    /// retains the observed status and can mean flags have already been cleared.
    /// The driver never replays the write. The caller decides how to recover.
    pub fn acknowledge_interrupt(
        &self,
        bus: &mut impl Controller,
        delay: &mut impl DelayNs,
    ) -> Result<InterruptStatus, InterruptError> {
        let status = self
            .interrupt_status(bus, delay)
            .map_err(InterruptError::Read)?;
        if status.bits() != 0 {
            let [register_high, register_low] = INTERRUPT_STATUS_REGISTER.to_be_bytes();
            let [status_high, status_low] = status.bits().to_be_bytes();
            delay.delay_us(BUS_FREE_DELAY_US);
            bus.write(
                self.address,
                &[register_high, register_low, status_high, status_low],
            )
            .map_err(|error| InterruptError::Acknowledge { status, error })?;
        }
        Ok(status)
    }

    /// Reads one bounded batch of records into the prefix of `output`.
    ///
    /// The target must be powered and running a known plaintext, PPG-only FIFO
    /// profile. The caller owns mode setup and overflow handling. Hold exclusive
    /// access to the bus throughout the call to preserve the register pointer and
    /// the minimum 10 µs wait before each START. Any other transaction issued
    /// by the caller must also allow 10 µs from this call's final STOP. The
    /// controller must support two-byte writes and reads of up to four bytes
    /// per requested word.
    ///
    /// The call always reads the count, then issues at most one FIFO data read
    /// of up to [`MAX_FIFO_READ_WORDS`] words. An empty output slice polls the
    /// count without draining data. The output beyond the returned length is
    /// preserved. A clear `more` only describes the initial count. Samples can
    /// arrive after that snapshot.
    ///
    /// # Errors
    ///
    /// Returns the first controller error or a count outside the FIFO capacity.
    /// On failure the output is preserved. A failed data read may already have
    /// consumed FIFO bytes. The caller is responsible for recovery and restoring
    /// a known stream boundary before the next read.
    pub fn read_fifo(
        &self,
        bus: &mut impl Controller,
        delay: &mut impl DelayNs,
        output: &mut [FifoWord],
    ) -> Result<FifoRead, Error> {
        let mut count = [0; 2];
        self.read_register(bus, delay, FIFO_COUNT_REGISTER, &mut count)?;
        let available = u16::from_be_bytes(count);
        if available > FIFO_CAPACITY_WORDS {
            return Err(Error::InvalidFifoCount(available));
        }

        let words = usize::from(available);
        let read = words.min(output.len()).min(MAX_FIFO_READ_WORDS);
        if read > 0 {
            let mut raw = [0; MAX_FIFO_READ_WORDS * FIFO_WORD_BYTES];
            let requested = &mut raw[..read * FIFO_WORD_BYTES];
            self.read_register(bus, delay, FIFO_DATA_REGISTER, requested)?;
            let (records, _) = requested.as_chunks::<FIFO_WORD_BYTES>();
            for (word, record) in output.iter_mut().zip(records) {
                *word = FifoWord::from_bytes(*record);
            }
        }

        Ok(FifoRead {
            available,
            read,
            more: read < words,
        })
    }

    fn read_register(
        &self,
        bus: &mut impl Controller,
        delay: &mut impl DelayNs,
        register: u16,
        data: &mut [u8],
    ) -> Result<(), ControllerError> {
        // Also allow the bus-free interval after a previous owner's STOP.
        delay.delay_us(BUS_FREE_DELAY_US);
        bus.write(self.address, &register.to_be_bytes())?;
        delay.delay_us(BUS_FREE_DELAY_US);
        bus.read(self.address, data)
    }
}
