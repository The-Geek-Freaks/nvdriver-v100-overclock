//! CPU-only parser for BIT 'C' slot 3 (CLK_PROG) VBIOS tables.
//!
//! Format source: NVIDIA nvgpu commit 302165ad,
//! `drivers/gpu/nvgpu/clk/clk_prog.c` and `include/nvgpu/bios.h`.
//! The B3 table at BIT C slot 3 is version 0x10 with 13-byte entries, four
//! three-byte slave records, and one two-byte VF record. This module parses ROM
//! metadata only; the current PMU wire ABI, surface and group order are separate.

pub const MAX_VFE_ROOTS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockProgKind {
    MasterRatio,
    MasterTable,
    Slave,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockProgSource {
    Pll,
    OneSource,
    Fll,
}

/// `0xff` means absent in the raw VBIOS VF fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockProgEntry {
    pub index: u8,
    pub kind: ClockProgKind,
    pub source: ClockProgSource,
    pub max_frequency_mhz: u16,
    pub parameter0: u8,
    pub parameter1: u8,
    pub vf_equation: u8,
    pub fll_gain_equation: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VfeRoots {
    values: [u16; MAX_VFE_ROOTS],
    len: usize,
}

impl VfeRoots {
    pub const fn empty() -> Self {
        Self {
            values: [u16::MAX; MAX_VFE_ROOTS],
            len: 0,
        }
    }
    pub fn as_slice(&self) -> &[u16] {
        &self.values[..self.len]
    }
    fn push_wire_reference(&mut self, reference: u8) -> Option<()> {
        if reference == u8::MAX {
            return Some(());
        }
        let reference = u16::from(reference);
        if self.as_slice().contains(&reference) {
            return Some(());
        }
        *self.values.get_mut(self.len)? = reference;
        self.len += 1;
        Some(())
    }
}

/// A checked view of one supported BIT 'C' CLK_PROG table.
#[derive(Clone, Copy, Debug)]
pub struct ClockProgTable<'a> {
    bytes: &'a [u8],
    header_size: usize,
    entry_size: usize,
    entry_count: usize,
    slave_entry_size: usize,
    slave_entry_count: usize,
    vf_entry_size: usize,
    vf_entry_count: usize,
    stride: usize,
}

impl<'a> ClockProgTable<'a> {
    /// Locate BIT 'C' v2 and parse its slot-3 CLK_PROG table. Pointers past `base`
    /// are normalized into the expansion image exactly as the existing VBIOS readers do.
    pub fn parse(rom: &'a [u8], bit: u32, base: u32, expansion: u32) -> Option<Self> {
        let bit = usize::try_from(bit).ok()?;
        let header_size = usize::from(*rom.get(bit + 8)?);
        let token_size = usize::from(*rom.get(bit + 9)?);
        let tokens = usize::from(*rom.get(bit + 10)?);
        if !(6..=8).contains(&token_size) {
            return None;
        }
        let mut token = None;
        for i in 0..tokens {
            let at = bit
                .checked_add(header_size)?
                .checked_add(token_size.checked_mul(i)?)?;
            if *rom.get(at)? == b'C' && *rom.get(at + 1)? == 2 {
                let length =
                    usize::from(u16::from_le_bytes([*rom.get(at + 2)?, *rom.get(at + 3)?]));
                let data = usize::from(u16::from_le_bytes([*rom.get(at + 4)?, *rom.get(at + 5)?]));
                token = Some((data, length));
                break;
            }
        }
        let (data, length) = token?;
        const CLK_PROG_SLOT: usize = 3 * 4;
        if CLK_PROG_SLOT.checked_add(4)? > length {
            return None;
        }
        let pointer = u32::from_le_bytes([
            *rom.get(data + CLK_PROG_SLOT)?,
            *rom.get(data + CLK_PROG_SLOT + 1)?,
            *rom.get(data + CLK_PROG_SLOT + 2)?,
            *rom.get(data + CLK_PROG_SLOT + 3)?,
        ]);
        let offset = if pointer <= base {
            pointer
        } else {
            pointer.checked_add(expansion)?
        };
        let bytes = rom.get(usize::try_from(offset).ok()?..)?;
        let header = bytes.get(..8)?;
        if header[0] != 0x10 {
            return None;
        }
        let (header_size, entry_size, entry_count) = (
            usize::from(header[1]),
            usize::from(header[2]),
            usize::from(header[3]),
        );
        let (slave_entry_size, slave_entry_count) =
            (usize::from(header[4]), usize::from(header[5]));
        let (vf_entry_size, vf_entry_count) = (usize::from(header[6]), usize::from(header[7]));
        if header_size < 8
            || !(5..=13).contains(&entry_size)
            || slave_entry_size < 3
            || vf_entry_size < 2
            || slave_entry_count > 6
            || vf_entry_count > 4
        {
            return None;
        }
        let stride = entry_size
            .checked_add(slave_entry_size.checked_mul(slave_entry_count)?)?
            .checked_add(vf_entry_size.checked_mul(vf_entry_count)?)?;
        let table_len = header_size.checked_add(stride.checked_mul(entry_count)?)?;
        bytes.get(..table_len)?;
        Some(Self {
            bytes,
            header_size,
            entry_size,
            entry_count,
            slave_entry_size,
            slave_entry_count,
            vf_entry_size,
            vf_entry_count,
            stride,
        })
    }
    pub fn entry_count(&self) -> usize {
        self.entry_count
    }
    pub fn slave_entry_count(&self) -> usize {
        self.slave_entry_count
    }
    pub fn vf_entry_count(&self) -> usize {
        self.vf_entry_count
    }
    fn raw_entry(&self, index: usize) -> Option<&'a [u8]> {
        if index >= self.entry_count {
            return None;
        }
        let at = self
            .header_size
            .checked_add(self.stride.checked_mul(index)?)?;
        self.bytes.get(at..at.checked_add(self.stride)?)
    }
    /// All-zero entries and the B3 unused-tail sentinel (`00 00 00 ff 00`) are
    /// absent, not synthetic type-0 programs.
    pub fn entry(&self, index: usize) -> Option<ClockProgEntry> {
        let raw = self.raw_entry(index)?;
        if raw.iter().all(|&byte| byte == 0) || raw.get(..5) == Some(&[0, 0, 0, u8::MAX, 0]) {
            return None;
        }
        let kind = match raw[0] & 0x0f {
            0 => ClockProgKind::MasterRatio,
            1 => ClockProgKind::MasterTable,
            2 => ClockProgKind::Slave,
            _ => return None,
        };
        let source = match (raw[0] >> 4) & 0x07 {
            0 => ClockProgSource::Pll,
            1 => ClockProgSource::OneSource,
            2 => ClockProgSource::Fll,
            _ => return None,
        };
        let vf_at = self
            .entry_size
            .checked_add(self.slave_entry_size.checked_mul(self.slave_entry_count)?)?;
        let vf = raw.get(vf_at..vf_at.checked_add(self.vf_entry_size)?)?;
        Some(ClockProgEntry {
            index: u8::try_from(index).ok()?,
            kind,
            source,
            max_frequency_mhz: u16::from_le_bytes([raw[1], raw[2]]),
            parameter0: raw[3],
            parameter1: raw[4],
            vf_equation: vf[0],
            fll_gain_equation: if source == ClockProgSource::Fll {
                vf[1]
            } else {
                u8::MAX
            },
        })
    }
    pub fn slave(&self, program: usize, slave: usize) -> Option<(u8, u16)> {
        if slave >= self.slave_entry_count {
            return None;
        }
        self.entry(program)?;
        let raw = self.raw_entry(program)?;
        let at = self
            .entry_size
            .checked_add(self.slave_entry_size.checked_mul(slave)?)?;
        let value = raw.get(at..at.checked_add(self.slave_entry_size)?)?;
        Some((value[0], u16::from_le_bytes([value[1], value[2]])))
    }
    /// Each requested index must be present and have a known type/source.
    pub fn roots(&self, programs: &[u8]) -> Option<VfeRoots> {
        let mut roots = VfeRoots::empty();
        for &program in programs {
            let entry = self.entry(usize::from(program))?;
            roots.push_wire_reference(entry.vf_equation)?;
            if entry.source == ClockProgSource::Fll {
                roots.push_wire_reference(entry.fll_gain_equation)?;
            }
        }
        Some(roots)
    }
}

#[cfg(test)]
#[path = "gv100_pmu_clk_prog_tests.rs"]
mod tests;
