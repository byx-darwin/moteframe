use fr8029dp_bringup::ab_layout::{
    CONFIG, FLASH_BYTES, FLASH_ENV, JOURNAL, LAYOUT_VERSION, MIN_IMAGE_BYTES, ROM, SUPERVISOR,
    Slot, UpdateArea, read_identity, validate_vectors,
};

#[cfg(feature = "ab-ota")]
#[test]
fn blank_nor_cannot_select_a_boot_image() {
    use fr8029dp_bringup::ab_ota::select_boot;
    use moteframe_ota::{Error, Medium};
    struct Blank;
    impl Medium for Blank {
        fn read(&mut self, _: u32, out: &mut [u8]) -> Result<(), Error> {
            out.fill(0xff);
            Ok(())
        }
        fn erase(&mut self, _: u32) -> Result<(), Error> {
            panic!("blank journal must remain read-only");
        }
        fn program(&mut self, _: u32, _: &[u8]) -> Result<(), Error> {
            panic!("blank journal must remain read-only");
        }
    }
    let signing = p256::ecdsa::SigningKey::from_slice(&[7; 32]).expect("test key");
    assert_eq!(
        select_boot(&mut Blank, signing.verifying_key()),
        Err(Error::Invalid)
    );
}

#[test]
fn both_slot_images_and_journal_fit_without_touching_retained_regions() {
    assert_eq!(SUPERVISOR, 0x02000..0x0e000);
    assert_eq!(FLASH_ENV, 0x3c000..0x40000);
    assert_eq!(CONFIG, [0x40000..0x41000, 0x41000..0x42000]);
    assert_eq!(JOURNAL, [0x7c000..0x7d000, 0x7d000..0x7e000]);
    assert_eq!(Slot::A.range(), 0x80000..0xb6000);
    assert_eq!(Slot::B.range(), 0x42000..0x78000);
    assert_eq!(LAYOUT_VERSION, 2);
    let ranges = [
        ROM,
        SUPERVISOR,
        FLASH_ENV,
        CONFIG[0].clone(),
        CONFIG[1].clone(),
        Slot::B.range(),
        JOURNAL[0].clone(),
        JOURNAL[1].clone(),
        Slot::A.range(),
    ];
    for (index, area) in ranges.iter().enumerate() {
        assert!(area.start < area.end && area.end <= FLASH_BYTES);
        assert_eq!(area.start % 4096, 0);
        assert_eq!(area.end % 4096, 0);
        assert!(ranges[..index].iter().all(|other| other.end <= area.start));
    }
    for slot in [Slot::A, Slot::B] {
        assert_eq!(slot.other().other(), slot);
        let capacity = slot.range().len() as u32;
        assert_eq!(capacity, 216 * 1024);
        assert!(slot.fits(capacity));
        assert!(!slot.fits(capacity + 1));
        assert!(slot.fits(MIN_IMAGE_BYTES));
        assert!(!slot.fits(MIN_IMAGE_BYTES - 1));
    }
}

#[test]
fn the_first_vectors_cannot_escape_the_selected_bank_or_sram() {
    let slot = Slot::A;
    let start = slot.xip_start();
    let mut vectors = [0; 8];
    vectors[..4].copy_from_slice(&0x2000_7000_u32.to_le_bytes());
    for address in [
        start + 1,
        start + 511,
        start + 512,
        Slot::B.xip_start() + 513,
    ] {
        vectors[4..].copy_from_slice(&address.to_le_bytes());
        assert!(!validate_vectors(slot, 1024, &vectors));
    }
    vectors[4..].copy_from_slice(&(start + 513).to_le_bytes());
    assert!(validate_vectors(slot, 1024, &vectors));
    assert!(!validate_vectors(Slot::B, 1024, &vectors));
    assert!(!validate_vectors(slot, 512, &vectors));
    vectors[..4].copy_from_slice(&0x2000_2000_u32.to_le_bytes());
    assert!(!validate_vectors(slot, 1024, &vectors));
}

#[test]
fn linked_identity_requires_the_selected_slot_and_a_positive_release_sequence() {
    let mut identity = [0; 32];
    identity[..4].copy_from_slice(b"DPAB");
    identity[4..6].copy_from_slice(&LAYOUT_VERSION.to_le_bytes());
    identity[6] = 2;
    identity[7] = 1;
    identity[8] = 2;
    identity[12..16].copy_from_slice(&17_u32.to_le_bytes());
    identity[16..].copy_from_slice(b"MoteFR8029DP-EV1");
    let decoded = read_identity(Slot::B, &identity).expect("valid linked identity");
    assert_eq!(decoded.release, 17);
    assert_eq!(decoded.role as u8, 1);
    assert_eq!(decoded.runtime as u8, 2);
    assert!(read_identity(Slot::A, &identity).is_none());
    identity[4..6].copy_from_slice(&1_u16.to_le_bytes());
    assert!(read_identity(Slot::B, &identity).is_none());
    identity[4..6].copy_from_slice(&LAYOUT_VERSION.to_le_bytes());
    identity[9] = 1;
    assert!(read_identity(Slot::B, &identity).is_none());
    identity[9] = 0;
    identity[12..16].fill(0);
    assert!(read_identity(Slot::B, &identity).is_none());
}

#[test]
fn an_upgrade_can_mutate_only_complete_sectors_and_pages_of_the_other_slot() {
    for running in [Slot::A, Slot::B] {
        let area = UpdateArea::from_confirmed(running);
        let inactive = running.other().range();
        for address in (0..FLASH_BYTES).step_by(4096) {
            assert_eq!(area.permits_erase(address), inactive.contains(&address));
        }
        assert!(area.permits_program(inactive.start, 256));
        assert!(area.permits_program(inactive.end - 256, 256));
        assert!(area.permits_read(inactive.end - 1, 1));
        assert!(!area.permits_read(inactive.end - 1, 2));
        assert!(!area.permits_read(inactive.start, usize::MAX));
        assert!(!area.permits_erase(inactive.start + 1));
        assert!(!area.permits_program(inactive.start, 255));
        assert!(!area.permits_program(inactive.end - 255, 256));
        assert!(!area.permits_program(running.range().start, 256));
        assert!(!area.permits_program(FLASH_ENV.start, 256));
        assert!(!area.permits_program(CONFIG[0].start, 256));
        assert!(!area.permits_program(JOURNAL[0].start, 256));
    }
}
