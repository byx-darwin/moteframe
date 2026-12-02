use super::parse;
const VALID: &str = "slot_a=0x10000..0x20000\nslot_b=0x30000..0x40000\njournal_a=0x60000..0x61000\njournal_b=0x61000..0x62000\nmaintenance=0x70000..0x90000\nmanifest=0x62000..0x63000\nreserved=0..0x8000,0x90000..0x100000\npowered_sram=0x20000000..0x20018000\nstack=0x20010000..0x20018000\nerase_us=250000\nprogram_us=5000\nscan_us=300\njournal_us=600000\n";
#[test]
fn validates_product_owned_ranges_without_guessing_layout() {
    let cfg = parse(VALID).unwrap();
    assert_eq!(cfg.maintenance, 0x70000..0x90000);
    assert_eq!(cfg.powered_sram, 0x20000000..0x20018000);
    assert_eq!(cfg.stack, 0x20010000..0x20018000);
    for (from, to) in [
        ("0x10000..0x20000", "0x30500..0x40000"),
        ("0x70000..0x90000", "0x2000..0xc000"),
        ("0x62000..0x63000", "0x61000..0x62000"),
        ("0x61000..0x62000", "0x61000..0x64000"),
        ("0x90000..0x100000", "0x90000..0x110000"),
        ("0x20010000..0x20018000", "0x20010000..0x20019000"),
        ("0x20000000..0x20018000", "0x20008000..0x20018000"),
        ("250000", "0"),
        ("scan_us", "scan_unknown"),
    ] {
        assert!(parse(&VALID.replace(from, to)).is_err());
    }
}
