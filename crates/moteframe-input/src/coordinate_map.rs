// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0
// See LICENSE and NOTICE for license and source attribution.

use crate::{InputError, Point};

/// Clockwise rotation from the sensor's coordinate space.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rotation {
    /// Keep the sensor axes.
    Deg0,
    /// Rotate clockwise by 90 degrees.
    Deg90,
    /// Rotate clockwise by 180 degrees.
    Deg180,
    /// Rotate clockwise by 270 degrees.
    Deg270,
}

/// Explicit mapping from zero-based sensor coordinates to display pixels.
///
/// Rotation is applied first, then optional horizontal mirroring in the
/// rotated space, then endpoint-preserving scaling to the display dimensions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CoordinateMap {
    sensor: (u16, u16),
    display: (u16, u16),
    rotation: Rotation,
    mirror_x: bool,
}

impl CoordinateMap {
    /// Construct a transform. Dimensions are specified as (width, height).
    ///
    /// # Errors
    /// Rejects any zero dimension.
    pub const fn new(
        sensor: (u16, u16),
        display: (u16, u16),
        rotation: Rotation,
        mirror_x: bool,
    ) -> Result<Self, InputError> {
        if sensor.0 == 0 || sensor.1 == 0 || display.0 == 0 || display.1 == 0 {
            return Err(InputError::InvalidConfig);
        }
        Ok(Self {
            sensor,
            display,
            rotation,
            mirror_x,
        })
    }

    /// Map one complete point. Fractional pixels round down. An axis with
    /// one source or display position maps to the first display pixel.
    ///
    /// # Errors
    /// Rejects points outside the sensor dimensions.
    pub fn map(self, raw: Point) -> Result<Point, InputError> {
        let (width, height) = self.sensor;
        if raw.x >= width || raw.y >= height {
            return Err(InputError::OutOfBounds);
        }
        let (mut x, y, horizontal, vertical) = match self.rotation {
            Rotation::Deg0 => (raw.x, raw.y, width, height),
            Rotation::Deg90 => (height - 1 - raw.y, raw.x, height, width),
            Rotation::Deg180 => (width - 1 - raw.x, height - 1 - raw.y, width, height),
            Rotation::Deg270 => (raw.y, width - 1 - raw.x, height, width),
        };
        if self.mirror_x {
            x = horizontal - 1 - x;
        }
        Ok(Point {
            x: scale(x, horizontal, self.display.0),
            y: scale(y, vertical, self.display.1),
        })
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "position is below source, so the result is below destination"
)]
fn scale(position: u16, source: u16, destination: u16) -> u16 {
    if source == 1 {
        return 0;
    }
    (u32::from(position) * u32::from(destination - 1) / u32::from(source - 1)) as u16
}
