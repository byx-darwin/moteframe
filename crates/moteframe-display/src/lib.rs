// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0
// See LICENSE and NOTICE for license and source attribution.

//! Streaming RGB565 driver for panels supporting the configured DCS commands.
//! Initialization and offsets belong to a verified panel profile, not a filename.
#![no_std]
#![forbid(unsafe_code)]

pub use embedded_graphics_core::pixelcolor::Rgb565;
use embedded_graphics_core::prelude::IntoStorage;
use moteframe_core::{DelayMs, Dimensions, Display, DisplayBus, Rect};

mod sequence;
pub use sequence::{CommandSequence, OwnedCommandSequence, SequenceError, SequenceProgress};

/// One operation in a caller-verified panel command sequence.
#[derive(Clone, Copy, Debug)]
pub enum InitStep<'a> {
    /// Command and parameters, sent synchronously.
    Command(u8, &'a [u8]),
    /// Panel settling time.
    DelayMs(u16),
}

/// Validation or transport error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<E> {
    /// Initialization has not succeeded, or a previous I/O operation failed.
    NotInitialized,
    /// Empty, out of bounds or physically overflowing rectangle.
    InvalidRectangle,
    /// Pixel count does not equal rectangle area.
    PixelCount,
    /// Underlying bus failure. Reinitialize before writing again.
    Bus(E),
}

/// DCS address-window driver with a 64-byte streaming buffer.
///
/// Use only with panels accepting 0x2A/0x2B/0x2C, RGB565 MSB first, and
/// continued RAM writes across the transport's chunk boundaries.
/// The driver requires exclusive control of the panel command state. Unchanged
/// axes are cached; call `initialize` again after any external reset or command.
#[derive(Debug)]
pub struct DcsDisplay<B> {
    bus: B,
    dimensions: Dimensions,
    offset: (u16, u16),
    initialized: bool,
    window: Option<Rect>,
}
impl<B: DisplayBus> DcsDisplay<B> {
    /// Constructs an uninitialized driver. Board code must power/reset the panel.
    #[must_use]
    pub const fn new(bus: B, dimensions: Dimensions, offset: (u16, u16)) -> Self {
        Self {
            bus,
            dimensions,
            offset,
            initialized: false,
            window: None,
        }
    }
    /// Logical panel geometry, available before initialization or during sleep.
    #[must_use]
    pub const fn logical_dimensions(&self) -> Dimensions {
        self.dimensions
    }
    /// Executes the complete caller-supplied initialization sequence.
    /// An empty sequence means the caller already initialized the panel.
    /// # Errors
    /// Propagates bus failures and keeps the driver unavailable on failure.
    pub fn initialize<D: DelayMs>(
        &mut self,
        sequence: &[InitStep<'_>],
        delay: &mut D,
    ) -> Result<(), Error<B::Error>> {
        self.invalidate();
        self.run_sequence(sequence, delay)?;
        self.initialized = true;
        Ok(())
    }

    /// Executes a caller-supplied panel sleep sequence and disables drawing.
    ///
    /// Wake with [`Self::initialize`] using the panel's wake or initialization
    /// sequence. The caller supplies the commands, settling times and any
    /// board-specific backlight or power control.
    ///
    /// # Errors
    /// Rejects an unavailable panel and propagates bus errors. A failed sleep
    /// sequence also leaves drawing disabled until initialization succeeds.
    pub fn suspend<D: DelayMs>(
        &mut self,
        sequence: &[InitStep<'_>],
        delay: &mut D,
    ) -> Result<(), Error<B::Error>> {
        if !self.initialized {
            return Err(Error::NotInitialized);
        }
        self.invalidate();
        self.run_sequence(sequence, delay)
    }

    /// Begin an incremental initialization or wake using a verified sequence.
    ///
    /// Poll the returned operation from the owning task. Dropping it before
    /// completion leaves drawing unavailable. The first successful completion
    /// enables drawing and starts with an empty address-window cache.
    pub fn begin_initialize<'display, 'steps>(
        &'display mut self,
        sequence: &'steps [InitStep<'steps>],
    ) -> CommandSequence<'display, 'steps, B> {
        CommandSequence::new(self, sequence, true)
    }

    /// Disable drawing and begin an incremental sleep sequence.
    ///
    /// # Errors
    /// Rejects a display that has not been initialized or has failed.
    pub fn begin_suspend<'display, 'steps>(
        &'display mut self,
        sequence: &'steps [InitStep<'steps>],
    ) -> Result<CommandSequence<'display, 'steps, B>, Error<B::Error>> {
        if !self.initialized {
            return Err(Error::NotInitialized);
        }
        Ok(CommandSequence::new(self, sequence, false))
    }

    /// Move the display into a wake sequence that can be retained between polls.
    pub fn into_initialize<'steps>(
        self,
        sequence: &'steps [InitStep<'steps>],
    ) -> OwnedCommandSequence<'steps, B> {
        OwnedCommandSequence::new(self, sequence, true)
    }

    /// Move the display into a sleep sequence that can be retained between polls.
    /// # Errors
    /// Returns the original display if initialization has not succeeded.
    pub fn into_suspend<'steps>(
        self,
        sequence: &'steps [InitStep<'steps>],
    ) -> Result<OwnedCommandSequence<'steps, B>, (Self, Error<B::Error>)> {
        if !self.initialized {
            return Err((self, Error::NotInitialized));
        }
        Ok(OwnedCommandSequence::new(self, sequence, false))
    }

    fn invalidate(&mut self) {
        self.initialized = false;
        self.window = None;
    }

    fn run_sequence<D: DelayMs>(
        &mut self,
        sequence: &[InitStep<'_>],
        delay: &mut D,
    ) -> Result<(), Error<B::Error>> {
        for step in sequence {
            match step {
                InitStep::Command(command, data) => {
                    self.bus.command(*command, data).map_err(Error::Bus)?;
                }
                InitStep::DelayMs(milliseconds) => delay.delay_ms(*milliseconds),
            }
        }
        Ok(())
    }
    /// Releases the bus for board-specific power/reset or recovery.
    #[must_use]
    pub fn into_bus(self) -> B {
        self.bus
    }

    fn send(&mut self, rectangle: Rect, pixels: &[Rgb565]) -> Result<(), B::Error> {
        let left = rectangle.x + self.offset.0;
        let top = rectangle.y + self.offset.1;
        let right = left + (rectangle.width - 1);
        let bottom = top + (rectangle.height - 1);
        let [x0, x1] = left.to_be_bytes();
        let [x2, x3] = right.to_be_bytes();
        let [y0, y1] = top.to_be_bytes();
        let [y2, y3] = bottom.to_be_bytes();
        if self
            .window
            .is_none_or(|w| w.x != rectangle.x || w.width != rectangle.width)
        {
            self.bus.command(0x2a, &[x0, x1, x2, x3])?;
        }
        if self
            .window
            .is_none_or(|w| w.y != rectangle.y || w.height != rectangle.height)
        {
            self.bus.command(0x2b, &[y0, y1, y2, y3])?;
        }
        self.bus.command(0x2c, &[])?;
        let mut buffer = [[0; 2]; 32];
        for chunk in pixels.chunks(buffer.len()) {
            for (destination, pixel) in buffer.iter_mut().zip(chunk) {
                *destination = pixel.into_storage().to_be_bytes();
            }
            self.bus.pixels(buffer[..chunk.len()].as_flattened())?;
        }
        self.window = Some(rectangle);
        Ok(())
    }
}
impl<B: DisplayBus> Display for DcsDisplay<B> {
    type Color = Rgb565;
    type Error = Error<B::Error>;
    fn dimensions(&self) -> Dimensions {
        self.logical_dimensions()
    }
    fn write(&mut self, rectangle: Rect, pixels: &[Rgb565]) -> Result<(), Self::Error> {
        if !self.initialized {
            return Err(Error::NotInitialized);
        }
        if !rectangle.fits(self.dimensions)
            || rectangle
                .x
                .checked_add(self.offset.0)
                .and_then(|n| n.checked_add(rectangle.width - 1))
                .is_none()
            || rectangle
                .y
                .checked_add(self.offset.1)
                .and_then(|n| n.checked_add(rectangle.height - 1))
                .is_none()
        {
            return Err(Error::InvalidRectangle);
        }
        if u32::try_from(pixels.len()).ok() != Some(rectangle.area()) {
            return Err(Error::PixelCount);
        }
        match self.send(rectangle, pixels) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.invalidate();
                Err(Error::Bus(error))
            }
        }
    }
}

mod spi;
pub use spi::{GuardedSpiError, GuardedSpiPanelBus, SpiError, SpiPanelBus};

mod shared;
pub use shared::SharedPanelBus;
