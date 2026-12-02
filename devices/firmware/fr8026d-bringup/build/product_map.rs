//! Host-side parser shared by the supervisor, packer and maintenance image linker.
use std::{collections::BTreeMap, ops::Range};

#[derive(Debug)]
pub struct Map {
    pub slots: [Range<u32>; 2],
    pub journal: [Range<u32>; 2],
    pub maintenance: Range<u32>,
    pub manifest: Range<u32>,
    pub reserved: Vec<Range<u32>>,
    pub powered_sram: Range<u32>,
    pub stack: Range<u32>,
    pub erase_us: u32,
    pub program_us: u32,
    pub scan_us: u32,
    pub journal_us: u32,
}

fn number(s: &str) -> Result<u32, String> {
    let s = s.trim();
    match s.strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => s.parse(),
    }
    .map_err(|_| "invalid unsigned 32-bit number".into())
}
fn range(s: &str) -> Result<Range<u32>, String> {
    let (start, end) = s.split_once("..").ok_or("expected start..end")?;
    let r = number(start)?..number(end)?;
    if r.is_empty() {
        return Err("empty range".into());
    }
    Ok(r)
}

/// Parse one explicit board map. Only range metadata and timing budgets belong here.
pub fn parse(text: &str) -> Result<Map, String> {
    let mut fields = BTreeMap::new();
    for line in text
        .lines()
        .map(|s| s.split_once('#').map_or(s, |(line, _)| line).trim())
        .filter(|s| !s.is_empty())
    {
        let (k, v) = line.split_once('=').ok_or("expected field=value")?;
        if fields.insert(k.trim(), v.trim()).is_some() {
            return Err("duplicate board field".into());
        }
    }
    let mut take = |key| {
        fields
            .remove(key)
            .ok_or_else(|| format!("missing board field {key}"))
    };
    let slots = [range(take("slot_a")?)?, range(take("slot_b")?)?];
    let journal = [range(take("journal_a")?)?, range(take("journal_b")?)?];
    let maintenance = range(take("maintenance")?)?;
    let manifest = range(take("manifest")?)?;
    let reserved = match take("reserved")? {
        "none" => Vec::new(),
        values => values
            .split(',')
            .map(range)
            .collect::<Result<Vec<_>, _>>()?,
    };
    let powered_sram = range(take("powered_sram")?)?;
    let stack = range(take("stack")?)?;
    let erase_us = number(take("erase_us")?)?;
    let program_us = number(take("program_us")?)?;
    let scan_us = number(take("scan_us")?)?;
    let journal_us = number(take("journal_us")?)?;
    if !fields.is_empty() {
        return Err("unknown board field".into());
    }
    let base = [
        &slots[0],
        &slots[1],
        &journal[0],
        &journal[1],
        &maintenance,
        &manifest,
    ];
    if base
        .iter()
        .any(|r| !r.start.is_multiple_of(4096) || !r.end.is_multiple_of(4096))
        || journal.iter().any(|r| r.end - r.start != 4096)
        || manifest.end - manifest.start != 4096
    {
        return Err("invalid NOR partition alignment or sector size".into());
    }
    let all: Vec<_> = base.into_iter().chain(reserved.iter()).collect();
    for (i, r) in all.iter().enumerate() {
        if r.end > 0x10_0000 || all[..i].iter().any(|o| o.start < r.end && r.start < o.end) {
            return Err("overlapping or out-of-range NOR reservation".into());
        }
    }
    // boot-link.x places the complete supervisor in the upper 24 KiB of SRAM0.
    if powered_sram.start > 0x2000_2000 || powered_sram.end < 0x2000_8000 {
        return Err("powered SRAM must cover the SRAM0 supervisor".into());
    }
    if powered_sram.start < 0x2000_0000
        || powered_sram.end > 0x2001_8000
        || stack.start < powered_sram.start
        || stack.end > powered_sram.end
        || !stack.start.is_multiple_of(8)
        || !stack.end.is_multiple_of(8)
    {
        return Err("invalid powered SRAM / application stack".into());
    }
    if [erase_us, program_us, scan_us, journal_us].contains(&0) {
        return Err("board timing budgets must be nonzero".into());
    }
    Ok(Map {
        slots,
        journal,
        maintenance,
        manifest,
        reserved,
        powered_sram,
        stack,
        erase_us,
        program_us,
        scan_us,
        journal_us,
    })
}

#[cfg(test)]
#[path = "map_tests.rs"]
mod tests;
