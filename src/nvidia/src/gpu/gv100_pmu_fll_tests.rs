use super::*;
extern crate std;
use std::vec;
use std::vec::Vec;

fn synthetic_rom() -> Vec<u8> {
    let mut rom = vec![0u8; 0x400];
    rom[8..11].copy_from_slice(&[12, 6, 1]);
    rom[12..18].copy_from_slice(&[b'C', 2, 0x20, 0, 0x40, 0]);
    rom[0x50..0x54].copy_from_slice(&0x100u32.to_le_bytes());
    rom[0x54..0x58].copy_from_slice(&0x140u32.to_le_bytes());
    rom[0x100..0x106].copy_from_slice(&[0x10, 6, 15, 2, 0, 0]);
    rom[0x106..0x115]
        .copy_from_slice(&[1, 0, 3, 0x28, 0, 0, 0xff, 0x1b, 0, 6, 0, 0x95, 1, 0x95, 1]);
    rom[0x140..0x149].copy_from_slice(&[0x10, 9, 3, 1, 0x11, 0, 0, 0, 0]);
    rom[0x149..0x14c].copy_from_slice(&[2, 0, 3]);
    rom
}

#[test]
fn parses_fll_vin_and_validates_links() {
    let rom = synthetic_rom();
    let tables = FllVinTables::parse(&rom, 0, rom.len() as u32, 0).unwrap();
    assert_eq!(tables.fll_count(), 2);
    assert_eq!(tables.vin_count(), 1);
    assert_eq!(tables.vin_calibration().v20_gain_offset(), Some((0, 0)));
    assert_eq!(
        tables.fll(0),
        Some(FllEntry {
            index: 0,
            device_type: 1,
            clock_domain: 0,
            device_id: 3,
            lut_vselect: 0,
            hysteresis_threshold: 10,
            vin_logic: 0,
            vin_sram: 0xff,
            mdiv: 27,
            skip_pldiv_below_dvco_min: false,
            min_frequency_vfe: 6,
            frequency_controller: 0,
            reference_frequency_mhz: 405,
            ffr_cutoff_frequency_mhz: 405
        })
    );
    assert_eq!(
        tables.vin(0),
        Some(VinEntry {
            index: 0,
            device_type: 2,
            voltage_domain: 0,
            device_id: 3
        })
    );
    assert_eq!(tables.validate_links(), Some(()));
}

#[test]
fn refuses_truncated_or_unresolved_vin_reference() {
    let mut short = synthetic_rom();
    short.truncate(0x106 + 15);
    assert!(FllVinTables::parse(&short, 0, short.len() as u32, 0).is_none());
    let mut unresolved = synthetic_rom();
    unresolved[0x106 + 5] = 1;
    let tables = FllVinTables::parse(&unresolved, 0, unresolved.len() as u32, 0).unwrap();
    assert_eq!(tables.validate_links(), None);
}

#[test]
fn parses_b3_fll_and_vin_when_fixture_present() {
    let Ok(path) = std::env::var("NV_RS_B3_VBIOS") else {
        return;
    };
    let rom = std::fs::read(path).unwrap();
    let bit = (0..rom.len() - 4)
        .find(|&i| &rom[i..i + 4] == b"BIT\0")
        .unwrap() as u32
        - 2;
    let tables = FllVinTables::parse(&rom, bit, 0xe400, 0x11c00).unwrap();
    assert_eq!(
        (
            tables.fll_count(),
            tables.vin_count(),
            tables.max_min_frequency_mhz()
        ),
        (10, 9, 0)
    );
    assert_eq!(
        tables.vin_calibration(),
        VinCalibration {
            revision: 1,
            calibration_type: 1,
            disable_allowed: false,
            raw: 0
        }
    );
    assert_eq!(tables.vin_calibration().v20_gain_offset(), Some((0, 0)));
    let gpc0 = tables.fll(0).unwrap();
    assert_eq!(
        (
            gpc0.clock_domain,
            gpc0.device_id,
            gpc0.vin_logic,
            gpc0.vin_sram,
            gpc0.mdiv,
            gpc0.min_frequency_vfe
        ),
        (0, 3, 0, 0xff, 27, 6)
    );
    assert_eq!(
        tables
            .fll(8)
            .map(|f| (f.clock_domain, f.device_id, f.vin_logic)),
        Some((5, 10, 6))
    );
    assert_eq!(tables.fll(9), None);
    assert_eq!(
        tables.vin(6),
        Some(VinEntry {
            index: 6,
            device_type: 2,
            voltage_domain: 0,
            device_id: 0
        })
    );
    assert_eq!(tables.vin(7), None);
    assert_eq!(tables.validate_links(), Some(()));
    assert_eq!(
        LEGACY_NVGPU_LUT_GRID,
        LegacyLutGrid {
            entries: 100,
            step_uv: 10_000,
            min_voltage_uv: 450_000
        }
    );
}
