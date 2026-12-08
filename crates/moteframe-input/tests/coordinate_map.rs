// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0
// See LICENSE and NOTICE for license and source attribution.

//! Coordinate transforms used before touch recognition.

#![allow(clippy::unwrap_used)]

use moteframe_input::{CoordinateMap, InputError, Point, Rotation};

const fn point(x: u16, y: u16) -> Point {
    Point { x, y }
}

#[test]
fn each_rotation_maps_all_four_corners_on_a_nonsquare_surface() {
    let test = [
        (
            Rotation::Deg0,
            (3, 2),
            [point(0, 0), point(2, 0), point(0, 1), point(2, 1)],
        ),
        (
            Rotation::Deg90,
            (2, 3),
            [point(1, 0), point(1, 2), point(0, 0), point(0, 2)],
        ),
        (
            Rotation::Deg180,
            (3, 2),
            [point(2, 1), point(0, 1), point(2, 0), point(0, 0)],
        ),
        (
            Rotation::Deg270,
            (2, 3),
            [point(0, 2), point(0, 0), point(1, 2), point(1, 0)],
        ),
    ];
    let corners = [point(0, 0), point(2, 0), point(0, 1), point(2, 1)];
    for (rotation, logical, expected) in test {
        let map = CoordinateMap::new((3, 2), logical, rotation, false).unwrap();
        assert_eq!(corners.map(|raw| map.map(raw).unwrap()), expected);
    }
}

#[test]
fn transformation_mirrors_after_rotation_and_scales_endpoints() {
    let map = CoordinateMap::new((3, 5), (17, 9), Rotation::Deg90, true).unwrap();
    assert_eq!(map.map(point(0, 0)), Ok(point(0, 0)));
    assert_eq!(map.map(point(2, 4)), Ok(point(16, 8)));
    assert_eq!(map.map(point(1, 3)), Ok(point(12, 4)));
}

#[test]
fn rejects_invalid_axes_and_avoids_arithmetic_overflow() {
    assert!(matches!(
        CoordinateMap::new((0, 2), (10, 10), Rotation::Deg0, false),
        Err(InputError::InvalidConfig)
    ));
    assert!(matches!(
        CoordinateMap::new((2, 2), (10, 0), Rotation::Deg0, false),
        Err(InputError::InvalidConfig)
    ));
    let map = CoordinateMap::new((u16::MAX, 2), (u16::MAX, 2), Rotation::Deg0, false).unwrap();
    assert_eq!(map.map(point(u16::MAX - 1, 1)), Ok(point(u16::MAX - 1, 1)));
    assert_eq!(map.map(point(u16::MAX, 1)), Err(InputError::OutOfBounds));
    assert_eq!(map.map(point(0, 2)), Err(InputError::OutOfBounds));
    let line = CoordinateMap::new((1, 99), (20, 1), Rotation::Deg0, false).unwrap();
    assert_eq!(line.map(point(0, 98)), Ok(point(0, 0)));
}
