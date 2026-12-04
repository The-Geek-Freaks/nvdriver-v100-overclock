//! CPU-only BIT 'C' FLL and VIN table parser for GV100 VBIOS.
//!
//! Primary format source: NVIDIA nvgpu commit
//! 302165ad4b9becb6b80e0880afb39e8433cde1a0, `clk_fll.c`, `clk_vin.c`,
//! `include/nvgpu/bios.h`, and `ctrl/ctrlclkavfs.h`.  The parser intentionally
//! does not serialize PMU objects or read fuses/MMIO; VIN fuse calibration and the
//! current firmware wire ABI remain separate prerequisites.

/// Source-compatible legacy nvgpu FLL LUT grid. These constants are not a current-FW
/// wire assertion; callers need the firmware ABI and live VIN/FLL qualification first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LegacyLutGrid {
    pub entries: u16,
    pub step_uv: u32,
    pub min_voltage_uv: u32,
}
pub const LEGACY_NVGPU_LUT_GRID: LegacyLutGrid = LegacyLutGrid {
    entries: 100,
    step_uv: 10_000,
    min_voltage_uv: 450_000,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FllEntry {
    pub index: u8,
    pub device_type: u8,
    pub clock_domain: u8,
    pub device_id: u8,
    pub lut_vselect: u8,
    pub hysteresis_threshold: u8,
    pub vin_logic: u8,
    pub vin_sram: u8,
    pub mdiv: u8,
    pub skip_pldiv_below_dvco_min: bool,
    pub min_frequency_vfe: u8,
    pub frequency_controller: u8,
    pub reference_frequency_mhz: u16,
    pub ffr_cutoff_frequency_mhz: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VinEntry {
    pub index: u8,
    pub device_type: u8,
    pub voltage_domain: u8,
    pub device_id: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VinCalibration {
    pub revision: u8,
    pub calibration_type: u8,
    pub disable_allowed: bool,
    pub raw: u32,
}

impl VinCalibration {
    /// Legacy v2.0 ROM fields before optional per-device fuse replacement.
    pub fn v20_gain_offset(self) -> Option<(u8, u8)> {
        (self.calibration_type == 1)
            .then_some(((self.raw & 0x7f) as u8, ((self.raw >> 7) & 0x1f) as u8))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FllVinTables<'a> {
    fll: &'a [u8],
    fll_header: usize,
    fll_entry: usize,
    fll_count: usize,
    max_min_frequency_mhz: u16,
    vin: &'a [u8],
    vin_header: usize,
    vin_entry: usize,
    vin_count: usize,
    calibration: VinCalibration,
}

impl<'a> FllVinTables<'a> {
    /// Locate BIT-C slots 4 (FLL) and 5 (VIN), normalize legacy/expansion pointers,
    /// and bounds-check the nvgpu v1.0 descriptor layouts.
    pub fn parse(rom: &'a [u8], bit: u32, base: u32, expansion: u32) -> Option<Self> {
        let bit = usize::try_from(bit).ok()?;
        let hs = usize::from(*rom.get(bit + 8)?);
        let ts = usize::from(*rom.get(bit + 9)?);
        let count = usize::from(*rom.get(bit + 10)?);
        if !(6..=8).contains(&ts) {
            return None;
        }
        let mut c = None;
        for i in 0..count {
            let at = bit.checked_add(hs)?.checked_add(ts.checked_mul(i)?)?;
            if *rom.get(at)? == b'C' && *rom.get(at + 1)? == 2 {
                c = Some((
                    usize::from(u16::from_le_bytes([*rom.get(at + 4)?, *rom.get(at + 5)?])),
                    usize::from(u16::from_le_bytes([*rom.get(at + 2)?, *rom.get(at + 3)?])),
                ));
                break;
            }
        }
        let (c, c_len) = c?;
        let table = |slot: usize| -> Option<&'a [u8]> {
            if slot.checked_add(4)? > c_len {
                return None;
            }
            let p = u32::from_le_bytes([
                *rom.get(c + slot)?,
                *rom.get(c + slot + 1)?,
                *rom.get(c + slot + 2)?,
                *rom.get(c + slot + 3)?,
            ]);
            let p = if p <= base {
                p
            } else {
                p.checked_add(expansion)?
            };
            rom.get(usize::try_from(p).ok()?..)
        };
        let fll = table(4 * 4)?;
        let fh = fll.get(..6)?;
        if fh[0] != 0x10 || fh[1] < 6 || fh[2] < 15 {
            return None;
        }
        let (fll_header, fll_entry, fll_count) =
            (usize::from(fh[1]), usize::from(fh[2]), usize::from(fh[3]));
        fll.get(..fll_header.checked_add(fll_entry.checked_mul(fll_count)?)?)?;
        let vin = table(5 * 4)?;
        let vh = vin.get(..9)?;
        if vh[0] != 0x10 || vh[1] < 9 || vh[2] < 3 {
            return None;
        }
        let (vin_header, vin_entry, vin_count) =
            (usize::from(vh[1]), usize::from(vh[2]), usize::from(vh[3]));
        vin.get(..vin_header.checked_add(vin_entry.checked_mul(vin_count)?)?)?;
        let flags = vh[4];
        let cal_type = (flags >> 4) & 0x0f;
        let calibration = VinCalibration {
            revision: flags & 0x07,
            calibration_type: if cal_type == 0 { 0 } else { cal_type },
            disable_allowed: flags & 0x08 != 0,
            raw: u32::from_le_bytes([vh[5], vh[6], vh[7], vh[8]]),
        };
        Some(Self {
            fll,
            fll_header,
            fll_entry,
            fll_count,
            max_min_frequency_mhz: u16::from_le_bytes([fh[4], fh[5]]),
            vin,
            vin_header,
            vin_entry,
            vin_count,
            calibration,
        })
    }

    pub fn fll_count(&self) -> usize {
        self.fll_count
    }
    pub fn vin_count(&self) -> usize {
        self.vin_count
    }
    pub fn max_min_frequency_mhz(&self) -> u16 {
        self.max_min_frequency_mhz
    }
    pub fn vin_calibration(&self) -> VinCalibration {
        self.calibration
    }
    fn fll_raw(&self, index: usize) -> Option<&'a [u8]> {
        if index >= self.fll_count {
            return None;
        }
        let at = self
            .fll_header
            .checked_add(self.fll_entry.checked_mul(index)?)?;
        self.fll.get(at..at.checked_add(self.fll_entry)?)
    }
    pub fn fll(&self, index: usize) -> Option<FllEntry> {
        let e = self.fll_raw(index)?;
        if e[0] == 0 {
            return None;
        }
        let lut = u16::from_le_bytes([e[3], e[4]]);
        let params = u16::from_le_bytes([e[7], e[8]]);
        Some(FllEntry {
            index: u8::try_from(index).ok()?,
            device_type: e[0],
            clock_domain: e[1],
            device_id: e[2],
            lut_vselect: (lut & 0x03) as u8,
            hysteresis_threshold: ((lut >> 2) & 0x0f) as u8,
            vin_logic: e[5],
            vin_sram: e[6],
            mdiv: (params & 0x1f) as u8,
            skip_pldiv_below_dvco_min: params & 0x20 != 0,
            min_frequency_vfe: e[9],
            frequency_controller: e[10],
            reference_frequency_mhz: u16::from_le_bytes([e[11], e[12]]),
            ffr_cutoff_frequency_mhz: u16::from_le_bytes([e[13], e[14]]),
        })
    }
    fn vin_raw(&self, index: usize) -> Option<&'a [u8]> {
        if index >= self.vin_count {
            return None;
        }
        let at = self
            .vin_header
            .checked_add(self.vin_entry.checked_mul(index)?)?;
        self.vin.get(at..at.checked_add(self.vin_entry)?)
    }
    pub fn vin(&self, index: usize) -> Option<VinEntry> {
        let e = self.vin_raw(index)?;
        if e[0] == 0 {
            return None;
        }
        Some(VinEntry {
            index: u8::try_from(index).ok()?,
            device_type: e[0],
            voltage_domain: e[1],
            device_id: e[2],
        })
    }
    /// Ensure every active FLL logic/sRAM VIN reference resolves to an active VIN object.
    pub fn validate_links(&self) -> Option<()> {
        for index in 0..self.fll_count {
            let fll = match self.fll(index) {
                Some(value) => value,
                None => continue,
            };
            self.vin(usize::from(fll.vin_logic))?;
            if fll.vin_sram != u8::MAX {
                self.vin(usize::from(fll.vin_sram))?;
            }
        }
        Some(())
    }
}

#[cfg(test)]
#[path = "gv100_pmu_fll_tests.rs"]
mod tests;
