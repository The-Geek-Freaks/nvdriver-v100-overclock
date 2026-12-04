//! GV100 CLK_PROG wire helpers. Emits only staticly evidenced fields.
use crate::gpu::gv100_pmu_clk_prog::{
    ClockProgEntry, ClockProgKind, ClockProgSource, ClockProgTable, VfeRoots,
};

pub const CLK_UNIT: u8 = 0x0d;
pub const CLK_PROG_CLASS: u8 = 2;
pub const CLK_PROG_SURFACE: u32 = 0x7f3f0;
pub const CLK_PROG_HEADER_BYTES: usize = 0x30;
pub const CLK_PROG_ENTRY_BYTES: usize = 0xb0;
pub const CLK_VF_POINT_CLASS: u8 = 5;
pub const CLK_VF_POINT_SURFACE: u32 = 0x8a370;
pub const CLK_VF_POINT_HEADER_BYTES: usize = 0x110;
pub const CLK_VF_POINT_ENTRY_BYTES: usize = 0x20;

pub fn write_clk_prog_header(
    out: &mut [u8; CLK_PROG_HEADER_BYTES],
    object_mask: &[u8; 32],
    object_count: u8,
    fll_count: u8,
    rail_count: u8,
    vf_rail_count: u8,
) -> bool {
    if object_count == 0
        || object_mask.iter().map(|b| b.count_ones()).sum::<u32>() != u32::from(object_count)
        || fll_count > 6
        || rail_count > 4
        || vf_rail_count > 2
    {
        return false;
    }
    out.fill(0);
    // E255: type 2, capacity selector 3, slots, count and explicit mask.
    out[0] = 2;
    out[1] = 3;
    out[2] = object_count;
    out[4..8].copy_from_slice(&u32::from(object_count).to_le_bytes());
    out[8..0x28].copy_from_slice(object_mask);
    out[0x28] = fll_count;
    out[0x29] = rail_count;
    out[0x2a] = vf_rail_count;
    true
}

/// Input from a verified serializer or separately decoded B3 source. Minimum
/// frequency is mandatory to prevent invented first V/F points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClkProgWireEntry {
    pub index: u16,
    pub wire_type: u8,
    pub source: ClockProgSource,
    pub min_frequency_mhz: u16,
    pub max_frequency_mhz: u16,
}

fn source_wire_value(source: ClockProgSource) -> u16 {
    match source {
        ClockProgSource::Pll => 0,
        ClockProgSource::OneSource => 1,
        ClockProgSource::Fll => 2,
    }
}

/// Cross-checks the real BIOS record before emitting the common FW prefix.
/// Captured firmware accepts only types 1, 3 and 4; type-specific tails stay
/// unassigned until their B3 encoding is independently established.
pub fn write_clk_prog_common_prefix(
    out: &mut [u8; CLK_PROG_ENTRY_BYTES],
    bios: &ClockProgEntry,
    input: ClkProgWireEntry,
) -> bool {
    if input.index != u16::from(bios.index)
        || input.source != bios.source
        || input.max_frequency_mhz != bios.max_frequency_mhz
        || input.min_frequency_mhz == 0
        || input.min_frequency_mhz > input.max_frequency_mhz
        || !matches!(input.wire_type, 1 | 3 | 4)
    {
        return false;
    }
    out.fill(0);
    out[0] = input.wire_type;
    out[2..4].copy_from_slice(&input.index.to_le_bytes());
    out[6..8].copy_from_slice(&source_wire_value(input.source).to_le_bytes());
    out[8..10].copy_from_slice(&input.min_frequency_mhz.to_le_bytes());
    out[10..12].copy_from_slice(&input.max_frequency_mhz.to_le_bytes());
    true
}

/// Exact type-specific byte ranges used by the current firmware constructors.
/// These fields are supplied as raw, source-verified records because their
/// BIOS semantics differ by program source and must not be guessed.
pub enum ClkProgMasterTail<'a> {
    Type3 {
        selector: u8,
        field_28: u32,
        field_2c: u32,
        field_50: u32,
        field_54: u32,
        field_58: u32,
        per_rail_six: &'a [u8],
        per_rail_four: &'a [u8],
        per_fll_two: &'a [u8],
    },
    Type4 {
        selector: u8,
        field_28: u32,
        field_2c: u32,
        field_50: u32,
        field_54: u32,
        field_58: u32,
        per_rail_six: &'a [u8],
        per_rail_four: &'a [u8],
        per_fll_four: &'a [u8],
    },
}

/// Writes the fully bounded type 3 or type 4 tail. The range sizes come from
/// the class-2 firmware header limits and are never filled with sentinels.
pub fn write_clk_prog_master_tail(
    out: &mut [u8; CLK_PROG_ENTRY_BYTES],
    wire_type: u8,
    rail_count: u8,
    fll_count: u8,
    tail: ClkProgMasterTail<'_>,
) -> bool {
    if rail_count > 4 || fll_count > 6 {
        return false;
    }
    let (expected_type, selector, f28, f2c, f50, f54, f58, six, four, final_bytes, final_off) =
        match tail {
            ClkProgMasterTail::Type3 {
                selector,
                field_28,
                field_2c,
                field_50,
                field_54,
                field_58,
                per_rail_six,
                per_rail_four,
                per_fll_two,
            } => (
                3,
                selector,
                field_28,
                field_2c,
                field_50,
                field_54,
                field_58,
                per_rail_six,
                per_rail_four,
                per_fll_two,
                0x5d,
            ),
            ClkProgMasterTail::Type4 {
                selector,
                field_28,
                field_2c,
                field_50,
                field_54,
                field_58,
                per_rail_six,
                per_rail_four,
                per_fll_four,
            } => (
                4,
                selector,
                field_28,
                field_2c,
                field_50,
                field_54,
                field_58,
                per_rail_six,
                per_rail_four,
                per_fll_four,
                0x5e,
            ),
        };
    if wire_type != expected_type
        || six.len() != usize::from(rail_count) * 6
        || four.len() != usize::from(rail_count) * 4
        || final_bytes.len() != usize::from(fll_count) * if expected_type == 3 { 2 } else { 4 }
        || final_off + final_bytes.len() > out.len()
    {
        return false;
    }
    out[0x0d] = selector;
    out[0x28..0x2c].copy_from_slice(&f28.to_le_bytes());
    out[0x2c..0x30].copy_from_slice(&f2c.to_le_bytes());
    out[0x50..0x54].copy_from_slice(&f50.to_le_bytes());
    out[0x54..0x58].copy_from_slice(&f54.to_le_bytes());
    out[0x58..0x5c].copy_from_slice(&f58.to_le_bytes());
    out[0x0e..0x0e + six.len()].copy_from_slice(six);
    out[0x30..0x30 + four.len()].copy_from_slice(four);
    out[final_off..final_off + final_bytes.len()].copy_from_slice(final_bytes);
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClkVfPoint {
    Type2 {
        index: u16,
        vfe_equ_idx: u8,
        volt_rail_idx: u8,
        freq_mhz: u16,
        volt_delta_uv: u32,
    },
    Type3 {
        index: u16,
        vfe_equ_idx: u8,
        volt_rail_idx: u8,
        source_voltage_uv: u32,
        freq_delta_type: u32,
        freq_delta_value: u32,
    },
}

/// Serializes a complete, caller-provided type 2 or 3 V/F point. The fields
/// are deliberately explicit: LUT voltage alone is insufficient to invent a
/// source-specific frequency point.
pub fn write_clk_vf_point(out: &mut [u8; CLK_VF_POINT_ENTRY_BYTES], point: ClkVfPoint) {
    out.fill(0);
    match point {
        ClkVfPoint::Type2 {
            index,
            vfe_equ_idx,
            volt_rail_idx,
            freq_mhz,
            volt_delta_uv,
        } => {
            out[0] = 2;
            out[2..4].copy_from_slice(&index.to_le_bytes());
            out[4] = vfe_equ_idx;
            out[5] = volt_rail_idx;
            out[6..8].copy_from_slice(&freq_mhz.to_le_bytes());
            out[8..12].copy_from_slice(&volt_delta_uv.to_le_bytes());
        }
        ClkVfPoint::Type3 {
            index,
            vfe_equ_idx,
            volt_rail_idx,
            source_voltage_uv,
            freq_delta_type,
            freq_delta_value,
        } => {
            out[0] = 3;
            out[2..4].copy_from_slice(&index.to_le_bytes());
            out[4] = vfe_equ_idx;
            out[5] = volt_rail_idx;
            out[8..12].copy_from_slice(&source_voltage_uv.to_le_bytes());
            out[12..16].copy_from_slice(&freq_delta_type.to_le_bytes());
            out[16..20].copy_from_slice(&freq_delta_value.to_le_bytes());
        }
    }
}

/// A LUT grid must be proved by the original driver or current firmware before
/// it can generate voltage values. No legacy default is embedded here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConfirmedFllLutGrid {
    pub entries: u16,
    pub step_uv: u32,
    pub min_voltage_uv: u32,
}

/// B3 read-only stock-driver result, qualified for the recorded GPU only.
pub const B3_FLL_LUT_GRID: ConfirmedFllLutGrid = ConfirmedFllLutGrid {
    entries: 128,
    step_uv: 6_250,
    min_voltage_uv: 450_000,
};

/// Accepted raw values from the original-580 decoder for the recorded B3
/// sample. Runtime must read both values for each GPU and call this predicate;
/// the B3 result is intentionally not a global V100 default.
pub fn validate_b3_fll_grid_readback(
    fuse_0x2162c: u32,
    setting_0x136e90: u32,
) -> Option<ConfirmedFllLutGrid> {
    (fuse_0x2162c == 2 && setting_0x136e90 == 0x0060_0002).then_some(B3_FLL_LUT_GRID)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct B3FllVfRange {
    pub vfe_equ_idx: u8,
    pub gain_vfe_equ_idx: u8,
    pub first: u16,
    pub last: u16,
}

impl B3FllVfRange {
    pub fn encode(self) -> [u8; 6] {
        let mut out = [0u8; 6];
        out[0] = self.vfe_equ_idx;
        out[1] = self.gain_vfe_equ_idx;
        out[2..4].copy_from_slice(&self.first.to_le_bytes());
        out[4..6].copy_from_slice(&self.last.to_le_bytes());
        out
    }
}

/// Builds all B3 FLL primary-voltage points from the stock-driver qualified
/// grid. The BIOS master supplies both VFE references. Point IDs are caller
/// supplied so a runtime cannot silently collide with another flattened range.
pub fn build_b3_fll_vf_points(
    program: &ClockProgEntry,
    first_index: u16,
) -> Option<([ClkVfPoint; 128], B3FllVfRange)> {
    if program.source != ClockProgSource::Fll
        || !matches!(
            program.kind,
            ClockProgKind::MasterRatio | ClockProgKind::MasterTable
        )
        || program.vf_equation == u8::MAX
        || program.fll_gain_equation == u8::MAX
    {
        return None;
    }
    let last = first_index.checked_add(B3_FLL_LUT_GRID.entries - 1)?;
    if last >= 512 {
        return None;
    }
    let mut points = [ClkVfPoint::Type3 {
        index: 0,
        vfe_equ_idx: 0,
        volt_rail_idx: 0,
        source_voltage_uv: 0,
        freq_delta_type: 0,
        freq_delta_value: 0,
    }; 128];
    for (offset, point) in points.iter_mut().enumerate() {
        let offset = u16::try_from(offset).ok()?;
        let source_voltage_uv = B3_FLL_LUT_GRID
            .step_uv
            .checked_mul(u32::from(offset))
            .and_then(|delta| B3_FLL_LUT_GRID.min_voltage_uv.checked_add(delta))?;
        *point = ClkVfPoint::Type3 {
            index: first_index.checked_add(offset)?,
            vfe_equ_idx: program.vf_equation,
            volt_rail_idx: 0,
            source_voltage_uv,
            freq_delta_type: 0,
            freq_delta_value: 0,
        };
    }
    Some((
        points,
        B3FllVfRange {
            vfe_equ_idx: program.vf_equation,
            gain_vfe_equ_idx: program.fll_gain_equation,
            first: first_index,
            last,
        },
    ))
}

pub fn for_each_confirmed_fll_lut_voltage(
    grid: ConfirmedFllLutGrid,
    mut emit: impl FnMut(u16, u32) -> bool,
) -> bool {
    if grid.entries == 0 || grid.step_uv == 0 || grid.min_voltage_uv == 0 {
        return false;
    }
    for index in 0..grid.entries {
        let Some(voltage_uv) = grid
            .step_uv
            .checked_mul(u32::from(index))
            .and_then(|delta| grid.min_voltage_uv.checked_add(delta))
        else {
            return false;
        };
        if !emit(index, voltage_uv) {
            return false;
        }
    }
    true
}

/// Uses a caller-supplied actual VFE graph predicate. No source/FLL semantics
/// are inferred from merely seeing a raw BIOS root number.
pub fn validated_vfe_roots(
    table: &ClockProgTable<'_>,
    programs: &[u8],
    mut supported: impl FnMut(u16) -> bool,
) -> Option<VfeRoots> {
    let roots = table.roots(programs)?;
    roots
        .as_slice()
        .iter()
        .all(|&root| supported(root))
        .then_some(roots)
}

/// V/F group header only. Payload construction for types 2/3 is deferred until
/// the FLL LUT min/step/count and generated values are proven.
pub fn write_clk_vf_point_header(
    out: &mut [u8; CLK_VF_POINT_HEADER_BYTES],
    object_mask: &[u8; 64],
    object_count: u16,
) -> bool {
    if object_count == 0
        || object_count > 512
        || object_mask.iter().map(|b| b.count_ones()).sum::<u32>() != u32::from(object_count)
    {
        return false;
    }
    out.fill(0);
    out[0] = 3;
    out[1] = 5;
    out[2..4].copy_from_slice(&512u16.to_le_bytes());
    out[4..6].copy_from_slice(&object_count.to_le_bytes());
    out[8..72].copy_from_slice(object_mask);
    true
}

#[cfg(test)]
mod tests {
    extern crate alloc;
    use super::*;
    use alloc::vec;
    #[test]
    fn clk_prog_headers_require_exact_selected_objects() {
        let mut h = [0u8; CLK_PROG_HEADER_BYTES];
        let mut mask = [0u8; 32];
        mask[0] = 0x11;
        assert!(write_clk_prog_header(&mut h, &mask, 2, 1, 1, 1));
        assert_eq!(&h[..8], &[2, 3, 2, 0, 2, 0, 0, 0]);
        assert_eq!(h[0x28..0x2b], [1, 1, 1]);
        assert!(!write_clk_prog_header(&mut h, &mask, 1, 0, 0, 0));
    }
    #[test]
    fn vf_header_has_no_synthetic_sentinels() {
        let mut h = [0u8; CLK_VF_POINT_HEADER_BYTES];
        let mut mask = [0u8; 64];
        mask[0] = 0x03;
        assert!(write_clk_vf_point_header(&mut h, &mask, 2));
        assert_eq!(&h[..6], &[3, 5, 0, 2, 2, 0]);
        assert!(!write_clk_vf_point_header(&mut h, &mask, 1));
    }
    #[test]
    fn source_encoding_is_explicit() {
        assert_eq!(source_wire_value(ClockProgSource::Pll), 0);
        assert_eq!(source_wire_value(ClockProgSource::OneSource), 1);
        assert_eq!(source_wire_value(ClockProgSource::Fll), 2);
        assert_eq!(vec![1u8].len(), 1);
    }
    #[test]
    fn complete_tails_and_vf_points_have_only_provided_values() {
        let mut program = [0u8; CLK_PROG_ENTRY_BYTES];
        let tail = ClkProgMasterTail::Type3 {
            selector: 7,
            field_28: 1,
            field_2c: 2,
            field_50: 3,
            field_54: 4,
            field_58: 5,
            per_rail_six: &[1, 2, 3, 4, 5, 6],
            per_rail_four: &[7, 8, 9, 10],
            per_fll_two: &[11, 12],
        };
        assert!(write_clk_prog_master_tail(&mut program, 3, 1, 1, tail));
        assert_eq!(program[0x0d], 7);
        assert_eq!(&program[0x0e..0x14], &[1, 2, 3, 4, 5, 6]);
        assert_eq!(&program[0x30..0x34], &[7, 8, 9, 10]);
        assert_eq!(&program[0x5d..0x5f], &[11, 12]);

        let mut vf = [0u8; CLK_VF_POINT_ENTRY_BYTES];
        write_clk_vf_point(
            &mut vf,
            ClkVfPoint::Type3 {
                index: 2,
                vfe_equ_idx: 9,
                volt_rail_idx: 0,
                source_voltage_uv: 3,
                freq_delta_type: 4,
                freq_delta_value: 5,
            },
        );
        assert_eq!(vf[0], 3);
        assert_eq!(u16::from_le_bytes(vf[2..4].try_into().unwrap()), 2);
        assert_eq!(vf[4..6], [9, 0]);
        assert_eq!(u32::from_le_bytes(vf[16..20].try_into().unwrap()), 5);

        let mut values = [0u32; 3];
        let mut used = 0usize;
        assert!(for_each_confirmed_fll_lut_voltage(
            ConfirmedFllLutGrid {
                entries: 3,
                step_uv: 10,
                min_voltage_uv: 450
            },
            |index, uv| {
                values[index as usize] = uv;
                used += 1;
                true
            },
        ));
        assert_eq!((used, values), (3, [450, 460, 470]));
    }

    #[test]
    fn qualified_b3_fll_plan_has_full_u16_range_and_exact_grid() {
        assert_eq!(
            validate_b3_fll_grid_readback(2, 0x0060_0002),
            Some(B3_FLL_LUT_GRID)
        );
        assert_eq!(validate_b3_fll_grid_readback(2, 0x0060_0003), None);
        let program = ClockProgEntry {
            index: 4,
            kind: ClockProgKind::MasterRatio,
            source: ClockProgSource::Fll,
            max_frequency_mhz: 1912,
            parameter0: 0,
            parameter1: 0,
            vf_equation: 9,
            fll_gain_equation: 40,
        };
        let (points, range) = build_b3_fll_vf_points(&program, 32).unwrap();
        assert_eq!(
            range,
            B3FllVfRange {
                vfe_equ_idx: 9,
                gain_vfe_equ_idx: 40,
                first: 32,
                last: 159
            }
        );
        assert_eq!(range.encode(), [9, 40, 32, 0, 159, 0]);
        match points[0] {
            ClkVfPoint::Type3 {
                index,
                vfe_equ_idx,
                source_voltage_uv,
                ..
            } => {
                assert_eq!((index, vfe_equ_idx, source_voltage_uv), (32, 9, 450_000));
            }
            _ => panic!(),
        }
        match points[127] {
            ClkVfPoint::Type3 {
                index,
                source_voltage_uv,
                ..
            } => {
                assert_eq!((index, source_voltage_uv), (159, 1_243_750));
            }
            _ => panic!(),
        }
    }
}
