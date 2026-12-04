use super::*;
extern crate std;
use std::vec;
use std::vec::Vec;

fn synthetic_rom() -> Vec<u8> {
    let mut rom = vec![0u8; 0x400];
    // BIT header at 0, one six-byte C v2 token whose data is at 0x40.
    rom[8..11].copy_from_slice(&[12, 6, 1]);
    rom[12..18].copy_from_slice(&[b'C', 2, 0x20, 0, 0x40, 0]);
    rom[0x4c..0x50].copy_from_slice(&0x100u32.to_le_bytes());
    // v1.0, hdr 8, base entry 13, 5 entries, one slave and one VF record.
    rom[0x100..0x108].copy_from_slice(&[0x10, 8, 13, 5, 3, 1, 2, 1]);
    let stride = 18usize;
    let put = |rom: &mut Vec<u8>, index: usize, flags: u8, freq: u16, vf: [u8; 2]| {
        let at = 0x108 + index * stride;
        rom[at] = flags;
        rom[at + 1..at + 3].copy_from_slice(&freq.to_le_bytes());
        rom[at + 13..at + 16].copy_from_slice(&[5, 0x34, 0x12]);
        rom[at + 16..at + 18].copy_from_slice(&vf);
    };
    put(&mut rom, 0, 0x00, 1000, [9, 0xff]);
    put(&mut rom, 1, 0x11, 900, [24, 0xff]);
    put(&mut rom, 2, 0x20, 1912, [9, 40]);
    put(&mut rom, 3, 0x12, 800, [0xff, 0xff]);
    rom
}

#[test]
fn parses_known_entries_and_rejects_zero_tail() {
    let rom = synthetic_rom();
    let table = ClockProgTable::parse(&rom, 0, rom.len() as u32, 0).unwrap();
    assert_eq!(table.entry_count(), 5);
    assert_eq!(table.slave_entry_count(), 1);
    assert_eq!(table.vf_entry_count(), 1);
    assert_eq!(
        table.entry(2),
        Some(ClockProgEntry {
            index: 2,
            kind: ClockProgKind::MasterRatio,
            source: ClockProgSource::Fll,
            max_frequency_mhz: 1912,
            parameter0: 0,
            parameter1: 0,
            vf_equation: 9,
            fll_gain_equation: 40,
        })
    );
    assert_eq!(table.slave(2, 0), Some((5, 0x1234)));
    assert_eq!(table.entry(4), None);
    assert_eq!(table.roots(&[0, 1, 2]).unwrap().as_slice(), &[9, 24, 40]);
    assert_eq!(table.roots(&[4]), None);
}

#[test]
fn refuses_truncated_slot_or_entry_span() {
    let mut slot = synthetic_rom();
    slot[14..16].copy_from_slice(&0x000cu16.to_le_bytes());
    assert!(ClockProgTable::parse(&slot, 0, slot.len() as u32, 0).is_none());
    let mut truncated = synthetic_rom();
    truncated.truncate(0x108 + 4 * 18 + 17);
    assert!(ClockProgTable::parse(&truncated, 0, truncated.len() as u32, 0).is_none());
}

#[test]
fn parses_b3_clk_prog_when_fixture_present() {
    let Ok(path) = std::env::var("NV_RS_B3_VBIOS") else {
        return;
    };
    let rom = std::fs::read(path).unwrap();
    let bit = (0..rom.len() - 4)
        .find(|&i| &rom[i..i + 4] == b"BIT\0")
        .unwrap() as u32
        - 2;
    let table = ClockProgTable::parse(&rom, bit, 0xe400, 0x11c00).unwrap();
    assert_eq!(
        (
            table.entry_count(),
            table.slave_entry_count(),
            table.vf_entry_count()
        ),
        (23, 4, 1)
    );
    let gpc = table.entry(4).unwrap();
    assert_eq!(
        (
            gpc.kind,
            gpc.source,
            gpc.max_frequency_mhz,
            gpc.vf_equation,
            gpc.fll_gain_equation
        ),
        (
            ClockProgKind::MasterRatio,
            ClockProgSource::Fll,
            1912,
            9,
            40
        )
    );
    assert_eq!(table.slave(4, 0), Some((1, 95)));
    assert_eq!(table.slave(4, 1), Some((3, 93)));
    assert_eq!(table.slave(4, 2), Some((5, 90)));
    assert_eq!(table.entry(11), None);
    assert_eq!(
        table.roots(&[0, 1, 2, 3, 4]).unwrap().as_slice(),
        &[24, 28, 32, 41, 9, 40]
    );
}
