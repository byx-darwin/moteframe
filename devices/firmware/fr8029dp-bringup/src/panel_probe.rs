//! Incremental RGB565 qualification for a board-owned display.

use core::{convert::Infallible, num::NonZeroU16};
use moteframe_core::{Dimensions, Display, Rect};
use moteframe_display::Rgb565;
pub use moteframe_display::{GuardedSpiError, GuardedSpiPanelBus};

mod backlit;
#[cfg(feature = "psram-display")]
mod psram_assets;
#[cfg(any(feature = "psram", feature = "psram-display"))]
mod psram_source;
pub use backlit::{
    BacklitPanel, IdleError, IdlePanel, IdleStep, OwnedPanelTransition, PanelError,
    PanelPowerState, PanelTransition, PanelWork,
};
#[cfg(feature = "psram-display")]
pub use psram_assets::{AssetLayout, PsramAssets};
#[cfg(any(feature = "psram", feature = "psram-display"))]
pub use psram_source::PsramSource;

/// Upper bound on pixel data in one step, one DCS pixel burst of 64 bytes.
pub const MAX_PIXELS_PER_STEP: u16 = 32;

const RED: Rgb565 = Rgb565::new(31, 0, 0);
const YELLOW: Rgb565 = Rgb565::new(31, 63, 0);
const CYAN: Rgb565 = Rgb565::new(0, 63, 31);
const MAGENTA: Rgb565 = Rgb565::new(31, 0, 31);
const BLACK: Rgb565 = Rgb565::new(0, 0, 0);
const WHITE: Rgb565 = Rgb565::new(31, 63, 31);
const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];
const BANDS: [Rgb565; 8] = [
    RED,
    Rgb565::new(0, 63, 0),
    Rgb565::new(0, 0, 31),
    Rgb565::new(31, 63, 31),
    Rgb565::new(0, 0, 0),
    YELLOW,
    CYAN,
    MAGENTA,
];

/// Invalid test geometry, rejected before calling the display.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupError {
    /// The color bars and direction markers require at least 8 × 3 pixels.
    PatternSize,
    /// The requested patch was empty, overflowed, or fell outside the panel.
    Region,
    /// The test glyph requires a decimal digit between zero and nine.
    Digit,
}

/// Result of one successful step.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    /// One row segment was written.
    Written(Rect),
    /// All segments were written. No display call was made.
    Complete,
}

/// Local or original display failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DrawError<E, S = Infallible> {
    /// An active job needs at least one pixel of caller-owned scratch.
    EmptyScratch,
    /// The product frame needs a caller-supplied renderer.
    FrameRequired,
    /// The renderer could not fill this segment. Its scratch is discarded.
    Frame(S),
    /// The display failed to write a row segment. A partial write is possible.
    Display(E),
    /// The job stopped after a display failure. Recover and start a new job.
    RecoveryRequired,
}

#[derive(Debug)]
enum Pattern {
    Bars,
    ProductPixels,
    Solid(Rgb565),
    Digit { digit: u8, scale: NonZeroU16 },
}

/// A fill or orientation pattern borrowing one initialized display.
///
/// The board supplies the initialized RGB565 display and flash/RAM ownership.
/// Keep this job in the owning loop or task. One step sends a bounded segment;
/// the caller can service BLE, delay, or yield between steps.
#[derive(Debug)]
pub struct Job<'a, D> {
    display: &'a mut D,
    cursor: Cursor,
}

#[derive(Debug)]
struct Cursor {
    area: Rect,
    pattern: Pattern,
    x: u16,
    y: u16,
    failed: bool,
}

impl<'a, D: Display<Color = Rgb565>> Job<'a, D> {
    /// Start a full-screen eight-band pattern with four distinct corner marks.
    ///
    /// # Errors
    /// A display smaller than 8 × 3 cannot show the complete test pattern.
    pub fn bars(display: &'a mut D) -> Result<Self, SetupError> {
        let cursor = Cursor::bars(display.dimensions())?;
        Ok(Self { display, cursor })
    }

    /// Start a solid patch for a local-refresh test.
    ///
    /// # Errors
    /// The complete region must fit inside the panel and be nonempty.
    pub fn fill(display: &'a mut D, area: Rect, color: Rgb565) -> Result<Self, SetupError> {
        let cursor = Cursor::fill(display.dimensions(), area, color)?;
        Ok(Self { display, cursor })
    }

    /// Write at most one segment and retain the cursor for the next call.
    /// Shorter scratch reduces the transfer size. A completed job is inert.
    ///
    /// # Errors
    /// Empty scratch leaves the cursor unchanged. A failed display write stops
    /// the current job because the panel may have accepted some data. Reset
    /// the transport and reinitialize the panel before starting a full repaint.
    pub fn step(&mut self, scratch: &mut [Rgb565]) -> Result<Step, DrawError<D::Error>> {
        self.cursor
            .step(self.display, scratch, |_, _| Err(DrawError::FrameRequired))
    }
}

impl Cursor {
    fn bars(dimensions: Dimensions) -> Result<Self, SetupError> {
        if dimensions.width < 8 || dimensions.height < 3 {
            return Err(SetupError::PatternSize);
        }
        Ok(Self::new(
            Rect::new(0, 0, dimensions.width, dimensions.height),
            Pattern::Bars,
        ))
    }

    fn product_frame(dimensions: Dimensions) -> Result<Self, SetupError> {
        let area = Rect::new(0, 0, dimensions.width, dimensions.height);
        Self::product_patch(dimensions, area)
    }

    fn product_patch(dimensions: Dimensions, area: Rect) -> Result<Self, SetupError> {
        if !area.fits(dimensions) {
            return Err(SetupError::Region);
        }
        Ok(Self::new(area, Pattern::ProductPixels))
    }

    fn fill(dimensions: Dimensions, area: Rect, color: Rgb565) -> Result<Self, SetupError> {
        if !area.fits(dimensions) {
            return Err(SetupError::Region);
        }
        Ok(Self::new(area, Pattern::Solid(color)))
    }

    fn digit(
        dimensions: Dimensions,
        (x, y): (u16, u16),
        digit: u8,
        scale: NonZeroU16,
    ) -> Result<Self, SetupError> {
        if usize::from(digit) >= DIGITS.len() {
            return Err(SetupError::Digit);
        }
        let width = 3_u16.checked_mul(scale.get()).ok_or(SetupError::Region)?;
        let height = 5_u16.checked_mul(scale.get()).ok_or(SetupError::Region)?;
        let area = Rect::new(x, y, width, height);
        if !area.fits(dimensions) {
            return Err(SetupError::Region);
        }
        Ok(Self::new(area, Pattern::Digit { digit, scale }))
    }

    fn new(area: Rect, pattern: Pattern) -> Self {
        Self {
            area,
            pattern,
            x: area.x,
            y: area.y,
            failed: false,
        }
    }

    fn is_complete(&self) -> bool {
        self.y == self.area.y + self.area.height
    }

    fn has_written(&self) -> bool {
        self.x != self.area.x || self.y != self.area.y
    }

    fn step<D: Display<Color = Rgb565>, S>(
        &mut self,
        display: &mut D,
        scratch: &mut [Rgb565],
        render: impl FnOnce(Rect, &mut [Rgb565]) -> Result<(), DrawError<D::Error, S>>,
    ) -> Result<Step, DrawError<D::Error, S>> {
        if self.failed {
            return Err(DrawError::RecoveryRequired);
        }
        if self.is_complete() {
            return Ok(Step::Complete);
        }
        if scratch.is_empty() {
            return Err(DrawError::EmptyScratch);
        }
        let right = self.area.x + self.area.width;
        let capacity = u16::try_from(scratch.len()).unwrap_or(u16::MAX);
        let width = (right - self.x).min(capacity).min(MAX_PIXELS_PER_STEP);
        let next_x = self.x + width;
        let rectangle = Rect::new(self.x, self.y, width, 1);
        let pixels = &mut scratch[..usize::from(width)];
        match self.pattern {
            Pattern::ProductPixels => render(rectangle, pixels)?,
            Pattern::Solid(color) => pixels.fill(color),
            Pattern::Digit { digit, scale } => {
                let row = (self.y - self.area.y) / scale;
                let bits = DIGITS[usize::from(digit)][usize::from(row)];
                for (pixel, x) in pixels.iter_mut().zip(self.x..next_x) {
                    let column = (x - self.area.x) / scale;
                    *pixel = if bits & (4 >> column) == 0 {
                        BLACK
                    } else {
                        WHITE
                    };
                }
            }
            Pattern::Bars => {
                for (pixel, x) in pixels.iter_mut().zip(self.x..next_x) {
                    *pixel = bars_at(x, self.y, self.area.width, self.area.height);
                }
            }
        }
        if let Err(error) = display.write(rectangle, pixels) {
            self.failed = true;
            return Err(DrawError::Display(error));
        }
        self.x = next_x;
        if self.x == right {
            self.x = self.area.x;
            self.y += 1;
        }
        Ok(Step::Written(rectangle))
    }
}

fn bars_at(x: u16, y: u16, width: u16, height: u16) -> Rgb565 {
    let right = width - 1;
    let bottom = height - 1;
    match (x, y) {
        (0, 0) => RED,
        (r, 0) if r == right => YELLOW,
        (0, b) if b == bottom => CYAN,
        (r, b) if r == right && b == bottom => MAGENTA,
        _ => {
            let band = u32::from(x) * 8 / u32::from(width);
            BANDS[band as usize]
        }
    }
}
