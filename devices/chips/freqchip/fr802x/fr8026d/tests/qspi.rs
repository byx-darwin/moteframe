#![cfg(feature = "qspi")]
use fr8026d_chip::qspi::{Error, Partition};

#[test]
fn writable_partition_excludes_every_reserved_byte_and_whole_erase_units() {
    let reserved = [0..0x2800, 0x5000..0x6200];
    let area = Partition::new(0x3000..0x5000, &reserved).unwrap();
    assert_eq!(area.range(), 0x3000..0x5000);
    for bad in [
        0x2800..0x4000,
        0x2000..0x4000,
        0x4000..0x6000,
        0x3000..0x3000,
        0x3000..0x4fff,
        0x100000..0x101000,
    ] {
        assert_eq!(Partition::new(bad, &reserved), Err(Error::Bounds));
    }
    assert_eq!(
        Partition::new(0x3000..0x5000, &[0x100000..0x100001, 0..1]),
        Err(Error::Bounds)
    );
    assert!(area.check_read(0x4fff, 1).is_ok());
    for (offset, len) in [
        (0x4fff, 2),
        (0x2fff, 1),
        (u32::MAX, 2),
        (0x3000, usize::MAX),
    ] {
        assert_eq!(area.check_read(offset, len), Err(Error::Bounds));
    }
    assert_eq!(area.check_erase(0x4fff), Err(Error::Bounds));
    assert_eq!(area.check_erase(0x5000), Err(Error::Bounds));
    assert!(area.check_erase(0x4000).is_ok());
    for (offset, len) in [(0x30ff, 2), (0x4fff, 2), (0x4000, 0), (0x4000, 257)] {
        assert_eq!(area.check_program(offset, len), Err(Error::Bounds));
    }
    assert!(area.check_program(0x4f00, 256).is_ok());
}

#[test]
fn mapped_reads_never_escape_the_borrowed_nor_partition() {
    let p = Partition::new(0x3000..0x5000, &[]).unwrap();
    assert_eq!(p.mapped_range(0x3000, 4096), Ok(0x1000_3000..0x1000_4000));
    assert_eq!(p.mapped_range(0x5000, 0), Ok(0x1000_5000..0x1000_5000));
    assert_eq!(p.mapped_range(0x4fff, 2), Err(Error::Bounds));
    assert_eq!(p.mapped_range(u32::MAX, usize::MAX), Err(Error::Bounds));
}

#[test]
fn first_and_last_pages_reject_one_extra_byte_at_every_alignment() {
    for range in [0..0x100000, 0x3000..0x5000] {
        let area = Partition::new(range.clone(), &[]).unwrap();
        for page in [range.start, range.end - 256] {
            for index in 0..256 {
                let offset = page + index;
                let remaining = (256 - index) as usize;
                assert_eq!(area.check_program(offset, 1), Ok(()));
                assert_eq!(area.check_program(offset, remaining), Ok(()));
                for len in [0, remaining + 1, usize::MAX] {
                    assert_eq!(area.check_program(offset, len), Err(Error::Bounds));
                }
            }
        }
        for sector in [range.start, range.end - 4096] {
            assert_eq!(area.check_erase(sector), Ok(()));
            assert_eq!(area.check_erase(sector + 1), Err(Error::Bounds));
        }
        for offset in [range.start.wrapping_sub(1), range.end, u32::MAX] {
            assert_eq!(area.check_program(offset, 1), Err(Error::Bounds));
            assert_eq!(area.check_read(offset, 1), Err(Error::Bounds));
            assert_eq!(area.check_erase(offset), Err(Error::Bounds));
        }
    }
}
