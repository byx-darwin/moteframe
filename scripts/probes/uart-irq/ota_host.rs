//! Stream a previously validated target ELF load image through the public API.
mod ota;
mod ota_port;

use moteframe_ota::{durable::Error, manifest};
use ota::{Case, exercise};
use std::io::Read;

fn main() {
    let origin = std::env::args().nth(1).unwrap().parse::<u32>().unwrap();
    let mut raw = Vec::new();
    std::io::stdin()
        .take(131_073)
        .read_to_end(&mut raw)
        .unwrap();
    assert!((32_769..=131_072).contains(&raw.len()));
    for (case, error) in [
        (Case::WrongRelease, Error::Identity),
        (Case::Cut, Error::Uncertain),
        (Case::Corrupt, Error::Verify),
    ] {
        assert_eq!(exercise::<139_264>(origin, &raw, case), Err(error));
    }
    let (commands, steps) = exercise::<139_264>(origin, &raw, Case::Normal).unwrap();
    let original = manifest(&raw).unwrap();
    let size = raw.len();
    // Exercise the last page against the actual RAM NOR geometry as well.
    raw.resize(131_072, 0x3c);
    assert!(exercise::<139_264>(origin, &raw, Case::Normal).is_ok());
    for b in &original[8..] {
        print!("{b:02x}");
    }
    println!(" {size} {commands} {steps}");
}
