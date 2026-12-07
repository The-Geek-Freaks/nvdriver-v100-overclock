//! GV100 PMU `RM_PMU_UNIT_VOLT` (`0x0e`) Level-3 HS dynamic voltage scaling.
//!
//! All unit IDs, RPC function IDs, super-surface offsets, and packed BOARDOBJGRP layouts
//! are recovered verbatim from proprietary 580.178.04 `nv-kernel.o_binary`:
//! - `RM_PMU_UNIT_VOLT = 0x0e`:
//!   - `BOARDOBJ_GRP_CMD` (`func = 0`, `_nv012207rm` `0x6ab1490`)
//!   - `VOLT_SET_VOLTAGE` (`func = 2`, `_nv060974rm` `0x6b35730`, `rpc_size = 0xd8`)
//!   - `VOLT_LOAD` (`func = 3`, `_nv060702rm` `0x6b46a30`, `rpc_size = 0x10`)
//!   - `VOLT_RAIL_GET_VOLTAGE` (`func = 4`, `_nv060955rm` `0x6b3b340`, `rpc_size = 0x18`)
//!   - `VOLT_SANITY_CHECK` (`func = 5`, `_nv060973rm` `0x6b35870`, `rpc_size = 0xd8`)
//! - Super-surface `CMD_SET` regions (GV100 `0x20_7a00`):
//!   - `VOLT_DEVICE` (`classId = 0x13`, `_nv060941rm` `0x6b3fb50`): `off=0x1e4b50, hdr=0x10, entry=0x40, fb=0x810`
//!   - `VOLT_RAIL` (`classId = 0x12`, `_nv060968rm` `0x6b3a6b0`): `off=0x1e5770, hdr=0x20, entry=0x50, fb=0xa20`
//!   - `VOLT_POLICY` (`classId = 0x14`, `_nv060945rm` `0x6b43c20`): `off=0x1e5360, hdr=0x10, entry=0x20, fb=0x410`
//! - Upload order (`_nv060700rm` `0x6b464a0` -> `_nv060702rm` `0x6b46a30`):
//!   1. `VOLT_DEVICE` (`classId = 0x13`)
//!   2. `VOLT_RAIL` (`classId = 0x12`)
//!   3. `VOLT_POLICY` (`classId = 0x14`)
//!   4. `VOLT_LOAD` (`unit = 0x0e, func = 3`)
use crate::gpu::pmu_pmgr::write_boardobjgrp_e32_header;

/// `RM_PMU_UNIT_VOLT` (`0x0e`).
pub const UNIT_VOLT: u8 = 0x0e;
pub const FUNC_BOARDOBJ_GRP_CMD: u8 = 0x00;
pub const FUNC_VOLT_SET_VOLTAGE: u8 = 0x02;
pub const FUNC_VOLT_LOAD: u8 = 0x03;
pub const FUNC_VOLT_RAIL_GET_VOLTAGE: u8 = 0x04;
pub const FUNC_VOLT_SANITY_CHECK: u8 = 0x05;

/// BOARDOBJGRP class IDs for `RM_PMU_UNIT_VOLT`.
pub const CLASS_VOLT_RAIL: u8 = 0x12;
pub const CLASS_VOLT_DEVICE: u8 = 0x13;
pub const CLASS_VOLT_POLICY: u8 = 0x14;

/// GV100 super-surface offsets & sizes (`CMD_SET`).
pub const SS_OFF_VOLT_DEVICE_SET: u32 = 0x001e_4b50;
pub const SS_SIZE_VOLT_DEVICE_SET: u32 = 0x0810;
pub const VOLT_DEVICE_HDR_BYTES: usize = 0x10;
pub const VOLT_DEVICE_ENTRY_BYTES: usize = 0x40;

pub const SS_OFF_VOLT_POLICY_SET: u32 = 0x001e_5360;
pub const SS_SIZE_VOLT_POLICY_SET: u32 = 0x0410;
pub const VOLT_POLICY_HDR_BYTES: usize = 0x10;
pub const VOLT_POLICY_ENTRY_BYTES: usize = 0x20;

pub const SS_OFF_VOLT_RAIL_SET: u32 = 0x001e_5770;
pub const SS_SIZE_VOLT_RAIL_SET: u32 = 0x0a20;
pub const VOLT_RAIL_HDR_BYTES: usize = 0x20;
pub const VOLT_RAIL_ENTRY_BYTES: usize = 0x50;

/// Firmware status COPYOUT surface for VOLT_RAIL (separate from CMD_SET).
pub const SS_OFF_VOLT_RAIL_STATUS: u32 = 0x001e_6da0;
pub const SS_SIZE_VOLT_RAIL_STATUS: u32 = 0x0c10;
pub const VOLT_RAIL_STATUS_HDR_BYTES: usize = 0x10;
pub const VOLT_RAIL_STATUS_ENTRY_BYTES: usize = 0x60;

/// Exact RPC buffer sizes from 580.178.04.
pub const RPC_SIZE_BOARDOBJGRP_CMD: usize = 0x14;
pub const RPC_SIZE_VOLT_LOAD: usize = 0x10;
pub const RPC_SIZE_VOLT_RAIL_GET_VOLTAGE: usize = 0x18;
pub const RPC_SIZE_VOLT_SET_VOLTAGE: usize = 0xd8;
pub const RPC_SIZE_PERF_VFE_REFRESH: usize = 0x14;
pub const UNIT_PERF: u8 = 0x13;
pub const FUNC_PERF_VFE_REFRESH: u8 = 0x02;

/// Strict silicon voltage safety limits (microvolts) for Tesla V100 (GV100).
pub const MIN_SAFE_VOLT_UV: u32 = 800_000; // 0.80 V
pub const BOOT_VOLT_UV: u32 = 830_000; // 0.83 V (VBIOS VID0_PWM_1 = 0x43)
pub const MAX_SAFE_VOLT_UV: u32 = 1_050_000; // 1.05 V hard compile-time ceiling
pub const MAX_VOLT_STEP_UV: u32 = 25_000; // 25 mV max step per RPC
/// A stock-driver controlled LOGIC rail can legitimately start below the
/// boost-target safety floor. This wider range is accepted only for a measured
/// starting value and for its bounded restoration; it never authorizes a new
/// boost target.
pub const MIN_OBSERVED_LOGIC_RAIL_UV: u32 = 500_000;
pub const MAX_OBSERVED_LOGIC_RAIL_UV: u32 = 1_200_000;

/// Rail 0 is the GV100 LOGIC rail controlled by the P0 V/F sequencer.
pub const LOGIC_RAIL_INDEX: u8 = 0;

/// A LOGIC rail reply is eligible to gate a higher GPC divider only inside the
/// driver's already enforced silicon range. Invalid PMU output must never be
/// silently substituted with a nominal boot voltage.
#[inline]
pub const fn valid_logic_rail_uv(uv: u32) -> bool {
    uv >= MIN_SAFE_VOLT_UV && uv <= MAX_SAFE_VOLT_UV
}

/// Accepts a PMU rail value as an observed initial or restoration point.  It
/// intentionally differs from `valid_logic_rail_uv`: a low stock boot rail is
/// not a legal *new* boost target, but must remain recoverable exactly.
#[inline]
pub const fn plausible_observed_logic_rail_uv(uv: u32) -> bool {
    uv >= MIN_OBSERVED_LOGIC_RAIL_UV && uv <= MAX_OBSERVED_LOGIC_RAIL_UV
}

/// A packed stock-PWM reference is `(period << 16) | duty`, both raw 12-bit
/// PWM fields. It comes from a per-BDF startup-only module parameter captured
/// under the original driver, never from a generic fallback.
#[inline]
pub const fn decode_stock_pwm_reference(packed: u32) -> Option<(u32, u32)> {
    let period = (packed >> 16) & 0x0fff;
    let duty = packed & 0x0fff;
    if period == 0 || duty == 0 || duty > period {
        None
    } else {
        Some((period, duty))
    }
}

/// Existing GV100 PWM-to-control-equivalent formula used by the driver. This
/// establishes a digital-control target; it is not an assertion about analog
/// rail accuracy outside the PMU readback gate.
#[inline]
pub const fn logic_rail_uv_from_pwm(period: u32, duty: u32) -> Option<u32> {
    if period == 0 || duty == 0 || duty > period || period > 0x0fff || duty > 0x0fff {
        return None;
    }
    let uv = 300_000u32.saturating_add((duty.saturating_mul(1_000_000)) / period);
    if valid_logic_rail_uv(uv) {
        Some(uv)
    } else {
        None
    }
}

/// A requested PMU step is accepted only if a fresh rail query returns exactly
/// the commanded safe value. PWM is checked separately for stock-control mode.
#[inline]
pub const fn logic_rail_readback_matches_target(observed_uv: u32, target_uv: u32) -> bool {
    valid_logic_rail_uv(observed_uv) && valid_logic_rail_uv(target_uv) && observed_uv == target_uv
}

/// A transition step may begin below the boost-target range, but each actual
/// PMU readback must still match the exact command. The final boost gate uses
/// the stricter `logic_rail_readback_matches_target` predicate above.
#[inline]
pub const fn logic_rail_readback_matches_step(observed_uv: u32, target_uv: u32) -> bool {
    plausible_observed_logic_rail_uv(observed_uv)
        && plausible_observed_logic_rail_uv(target_uv)
        && observed_uv == target_uv
}

/// Bounded transition from an observed stock rail to a safe boost target. The
/// final target must be in the strict boost range, but a real captured start
/// below that floor still advances in genuine 25 mV steps.
#[inline]
pub const fn next_boost_step_uv(current_uv: u32, target_uv: u32) -> Option<u32> {
    if !plausible_observed_logic_rail_uv(current_uv) || !valid_logic_rail_uv(target_uv) {
        return None;
    }
    if current_uv < target_uv {
        let next = current_uv.saturating_add(MAX_VOLT_STEP_UV);
        Some(if next > target_uv { target_uv } else { next })
    } else if current_uv > target_uv {
        let next = current_uv.saturating_sub(MAX_VOLT_STEP_UV);
        Some(if next < target_uv { target_uv } else { next })
    } else {
        Some(target_uv)
    }
}

/// Bounded restoration step to a previously read stock rail. Unlike a boost,
/// this deliberately does not clamp the measured restore target to 800 mV.
#[inline]
pub const fn next_restore_step_uv(current_uv: u32, restore_uv: u32) -> Option<u32> {
    if !plausible_observed_logic_rail_uv(current_uv)
        || !plausible_observed_logic_rail_uv(restore_uv)
    {
        return None;
    }
    if current_uv < restore_uv {
        let next = current_uv.saturating_add(MAX_VOLT_STEP_UV);
        Some(if next > restore_uv { restore_uv } else { next })
    } else if current_uv > restore_uv {
        let next = current_uv.saturating_sub(MAX_VOLT_STEP_UV);
        Some(if next < restore_uv { restore_uv } else { next })
    } else {
        Some(restore_uv)
    }
}

#[inline]
pub const fn stock_pwm_readback_matches(raw_period: u32, raw_duty: u32, expected: u32) -> bool {
    match decode_stock_pwm_reference(expected) {
        Some((period, duty)) => raw_period == period && raw_duty == duty,
        None => false,
    }
}

/// `NV2080_CTRL_VOLT_VOLT_POLICY_CLIENT_PERF_CORE_VF_SEQ` (`0x01`).
pub const VOLT_CLIENT_PERF_CORE_VF_SEQ: u8 = 0x01;

/// Hard-clamps any requested microvolt target to `[MIN_SAFE_VOLT_UV, MAX_SAFE_VOLT_UV]`.
#[inline]
pub const fn clamp_safe_volt_uv(uv: u32) -> u32 {
    if uv < MIN_SAFE_VOLT_UV {
        MIN_SAFE_VOLT_UV
    } else if uv > MAX_SAFE_VOLT_UV {
        MAX_SAFE_VOLT_UV
    } else {
        uv
    }
}

/// Calibrated GV100 (Tesla V100-SXM2) target LOGIC rail voltage (uV) for a given GPC NDIV.
///
/// - `NDIV <= 172 (1290.0 MHz)` -> `830_000 uV` (0.83 V, verified stable on all 8/8 bins)
/// - `NDIV  = 190 (1425.0 MHz)` -> `950_000 uV` (0.95 V, v0.2.0 default sweet spot)
/// - `NDIV  = 204 (1530.0 MHz)` -> `1_015_000 uV` (1.015 V, V100-SXM2 factory peak boost)
#[inline]
pub const fn target_volt_uv_for_ndiv(ndiv: u16) -> u32 {
    if ndiv <= 172 {
        return BOOT_VOLT_UV;
    }
    if ndiv >= 204 {
        return 1_015_000;
    }
    // Linear ramp from (172 -> 830 mV) to (190 -> 950 mV) to (204 -> 1015 mV).
    let uv = if ndiv <= 190 {
        let d = (ndiv - 172) as u32;
        BOOT_VOLT_UV + (d * 120_000) / 18
    } else {
        let d = (ndiv - 190) as u32;
        950_000 + (d * 65_000) / 14
    };
    // Round to 5,000 uV (5 mV) PWM step resolution matching VBIOS P[20].
    let rounded = ((uv + 2_500) / 5_000) * 5_000;
    clamp_safe_volt_uv(rounded)
}

/// Computes the next safe voltage step from `current_uv` toward `target_uv` (`<= 25 mV` delta).
#[inline]
pub const fn next_volt_step_uv(current_uv: u32, target_uv: u32) -> u32 {
    let clamped_target = clamp_safe_volt_uv(target_uv);
    if current_uv < clamped_target {
        let next = current_uv.saturating_add(MAX_VOLT_STEP_UV);
        if next > clamped_target {
            clamped_target
        } else {
            next
        }
    } else if current_uv > clamped_target {
        let next = current_uv.saturating_sub(MAX_VOLT_STEP_UV);
        if next < clamped_target {
            clamped_target
        } else {
            next
        }
    } else {
        clamped_target
    }
}

/// Parsed VBIOS `BIT 'P'` `P[20]` `VOLT_DEVICE` entry (v1.0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VbiosVoltDevice {
    pub index: u8,
    pub dev_type: u8,
    pub pwm_period_raw: u32,
    pub volt_step_uv: u32,
    pub min_uv: u32,
    pub max_uv: u32,
}

/// Parses active `VOLT_DEVICE` entries from VBIOS `BIT 'P'` `P[20]` (v1.0, `esz = 28`).
pub fn parse_vbios_volt_devices(table: &[u8], out: &mut [VbiosVoltDevice; 4]) -> usize {
    if table.len() < 4 || (table[0] & 0xf0) != 0x10 {
        return 0;
    }
    let hsz = usize::from(table[1]);
    let esz = usize::from(table[2]);
    let ecnt = usize::from(table[3]);
    if esz < 24 || hsz > table.len() {
        return 0;
    }
    let mut n = 0usize;
    for idx in 0..ecnt.min(32) {
        let Some(off) = idx.checked_mul(esz).and_then(|d| hsz.checked_add(d)) else {
            break;
        };
        let Some(end) = off.checked_add(esz) else {
            break;
        };
        let Some(e) = table.get(off..end) else {
            break;
        };
        let dev_type = e[0];
        if dev_type == 0 || dev_type == 0xff {
            continue;
        }
        if n >= out.len() {
            break;
        }
        // On GV100 P[20] (28-byte entry): step_uv is at +24..+26 (`0x1388` = 5,000 uV).
        let step_uv = if esz >= 26 {
            u32::from(u16::from_le_bytes([e[24], e[25]]))
        } else {
            5_000
        };
        out[n] = VbiosVoltDevice {
            index: idx as u8,
            dev_type,
            pwm_period_raw: 0x00a0,
            volt_step_uv: if step_uv == 0 { 5_000 } else { step_uv },
            min_uv: MIN_SAFE_VOLT_UV,
            max_uv: MAX_SAFE_VOLT_UV,
        };
        n += 1;
    }
    n
}

/// Exact supported subset of a BIT P VOLT_DEVICE PWM entry. The BIOS type
/// value two maps to PMU PWM type three; other device types require a distinct
/// firmware serializer and are deliberately rejected here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VbiosPwmDevice {
    pub index: u16,
    pub bios_type: u8,
    pub volt_domain: u8,
    pub switch_delay_us: u16,
    pub frequency_hz: u32,
    pub ext_device_index: u8,
    pub min_uv: u32,
    pub max_uv: u32,
    pub base_uv: i32,
    pub duty_step: u8,
    pub offset_scale_uv: i32,
    pub pwm_source: u32,
}

/// Parses the known GV100 1.x PWM entry shape: header size four, entry size
/// 24. Only the B3 DEFAULT/LOGIC form is accepted, because only it has a
/// demonstrated THERM_VID_PWM_0 firmware source.
pub fn parse_vbios_pwm_device(table: &[u8], wanted_index: usize) -> Option<VbiosPwmDevice> {
    if table.len() < 4 || (table[0] & 0xf0) != 0x10 || table[1] != 4 || table[2] != 24 {
        return None;
    }
    let count = usize::from(table[3]);
    if wanted_index >= count {
        return None;
    }
    let entry = table.get(4 + wanted_index * 24..4 + (wanted_index + 1) * 24)?;
    if entry[0] != 2 || entry[1] != 0 {
        return None;
    }
    let param0 = u32::from_le_bytes(entry[4..8].try_into().ok()?);
    let param1 = u32::from_le_bytes(entry[8..12].try_into().ok()?);
    let param2 = u32::from_le_bytes(entry[12..16].try_into().ok()?);
    let param3 = u32::from_le_bytes(entry[16..20].try_into().ok()?);
    let offset_scale_uv = i32::from_le_bytes(entry[20..24].try_into().ok()?);
    // PSV fields are 24-bit little endian values with flag bytes above them.
    let frequency_hz = param0 & 0x00ff_ffff;
    let ext_device_index = (param0 >> 24) as u8;
    let min_uv = param1 & 0x00ff_ffff;
    let operation_type = (param1 >> 24) as u8;
    let max_uv = param2 & 0x00ff_ffff;
    let max_flags = (param2 >> 24) as u8;
    let base_uv = (param3 & 0x00ff_ffff) as i32;
    let duty_step = (param3 >> 24) as u8;
    if operation_type != 0
        || max_flags != 0
        || ext_device_index != 0xff
        || frequency_hz == 0
        || min_uv == 0
        || min_uv > max_uv
        || base_uv < min_uv as i32
        || base_uv > max_uv as i32
        || duty_step != 1
        || offset_scale_uv == 0
    {
        return None;
    }
    Some(VbiosPwmDevice {
        index: wanted_index as u16,
        bios_type: entry[0],
        volt_domain: entry[1],
        switch_delay_us: u16::from_le_bytes(entry[2..4].try_into().ok()?),
        frequency_hz,
        ext_device_index,
        min_uv,
        max_uv,
        base_uv,
        duty_step,
        offset_scale_uv,
        pwm_source: 4,
    })
}

/// Derives the raw PWM period from the clock that actually feeds the PWM
/// source. This is deliberately not called a GPU crystal clock: the observed
/// B3 period 160 at 675 kHz requires a 108 MHz source, not its 27 MHz crystal.
pub const fn raw_period_from_pwm_source_clock(
    device: &VbiosPwmDevice,
    pwm_source_clock_hz: u32,
) -> Option<u32> {
    if device.frequency_hz == 0
        || pwm_source_clock_hz == 0
        || !pwm_source_clock_hz.is_multiple_of(device.frequency_hz)
    {
        return None;
    }
    let period = pwm_source_clock_hz / device.frequency_hz;
    if period == 0 {
        None
    } else {
        Some(period)
    }
}

/// The only configuration qualified for the current firmware-controlled path.
/// Other legal BIOS variants need their own source selection and curve proof.
pub const fn is_known_b3_pwm_device(device: &VbiosPwmDevice) -> bool {
    device.bios_type == 2
        && device.volt_domain == 0
        && device.switch_delay_us == 128
        && device.frequency_hz == 675_000
        && device.ext_device_index == 0xff
        && device.min_uv == 300_000
        && device.max_uv == 1_300_000
        && device.base_uv == 300_000
        && device.duty_step == 1
        && device.offset_scale_uv == 1_000_000
        && device.pwm_source == 4
}

/// Serializes the minimal GV100 `VOLT_DEVICE` BOARDOBJGRP header (`0x10` bytes) for PWM VID0.
pub fn write_volt_device_grp_hdr(buf: &mut [u8; VOLT_DEVICE_HDR_BYTES], obj_mask: u32) {
    let zero = core::hint::black_box(0u8);
    for b in buf.iter_mut() {
        *b = core::hint::black_box(zero);
    }
    let slots = (32 - obj_mask.leading_zeros()) as u8;
    write_boardobjgrp_e32_header(buf, CLASS_VOLT_DEVICE, slots, obj_mask);
}

/// Serializes the 0x40-byte PWM device entry consumed by the bundled GV100
/// PMU firmware (record 66, SHA256 6c58617a...): common constructor at 0x25d8a,
/// PWM constructor at 0x25e4f, application starts at raw image offset 0x100.
/// The host-side 580 VOLT_DEVICE serializer has a different layout; copying its
/// offsets directly makes firmware compare max voltage with switch delay.
/// Only device index 0 is emitted here, matching this runtime's single-bit mask.
pub fn write_volt_device_pwm_entry(
    buf: &mut [u8; VOLT_DEVICE_ENTRY_BYTES],
    raw_period: u32,
    volt_base_uv: i32,
    volt_offset_scale_uv: i32,
) {
    let zero = core::hint::black_box(0u8);
    for b in buf.iter_mut() {
        *b = core::hint::black_box(zero);
    }
    buf[0x00] = 0x03; // PWM device type; generic firmware reads index at +0x02.
    let step_uv = volt_offset_scale_uv
        .unsigned_abs()
        .checked_div(raw_period)
        .unwrap_or(0);
    let fields = [
        (0x08usize, 128u32), // switch delay, required nonzero by firmware
        (0x0c, 300_000),     // minimum voltage
        (0x10, 1_300_000),   // maximum voltage
        (0x14, step_uv),     // first generated voltage delta for one PWM count
        (0x1c, raw_period),
        (0x20, volt_base_uv as u32),
        (0x24, volt_offset_scale_uv as u32),
        (0x28, 4), // PMGR PWM source THERM_VID_PWM_0
    ];
    for (offset, value) in fields {
        let bytes = value.to_le_bytes();
        for j in 0..4 {
            buf[offset + j] = core::hint::black_box(bytes[j]);
        }
    }
    // Bytes not consumed by these constructors stay zero. In particular +0x18
    // is not assigned a meaning by the available firmware evidence.
}

/// Serializes the native-accepted PMU PWM layout from a checked ROM entry.
/// The existing wrapper above remains frozen for the accepted DEVICE-only
/// canary; the runtime must use this function with its real crystal clock.
pub fn write_volt_device_pwm_entry_from_vbios(
    buf: &mut [u8; VOLT_DEVICE_ENTRY_BYTES],
    device: &VbiosPwmDevice,
    raw_period: u32,
) -> bool {
    if !is_known_b3_pwm_device(device) || raw_period != 160 {
        return false;
    }
    let step_uv = match device
        .offset_scale_uv
        .unsigned_abs()
        .checked_div(raw_period)
    {
        Some(step) if step != 0 => step,
        _ => return false,
    };
    let zero = core::hint::black_box(0u8);
    for b in buf.iter_mut() {
        *b = core::hint::black_box(zero);
    }
    buf[0x00] = 3;
    buf[0x02..0x04].copy_from_slice(&device.index.to_le_bytes());
    buf[0x08..0x0c].copy_from_slice(&u32::from(device.switch_delay_us).to_le_bytes());
    buf[0x0c..0x10].copy_from_slice(&device.min_uv.to_le_bytes());
    buf[0x10..0x14].copy_from_slice(&device.max_uv.to_le_bytes());
    buf[0x14..0x18].copy_from_slice(&step_uv.to_le_bytes());
    buf[0x1c..0x20].copy_from_slice(&raw_period.to_le_bytes());
    buf[0x20..0x24].copy_from_slice(&(device.base_uv as u32).to_le_bytes());
    buf[0x24..0x28].copy_from_slice(&(device.offset_scale_uv as u32).to_le_bytes());
    buf[0x28..0x2c].copy_from_slice(&device.pwm_source.to_le_bytes());
    true
}

/// Serializes the GV100 `VOLT_RAIL` BOARDOBJGRP header (`0x20` bytes, `_nv060777rm` `0x6b3c750`).
pub fn write_volt_rail_grp_hdr(
    buf: &mut [u8; VOLT_RAIL_HDR_BYTES],
    obj_mask: u32,
    volt_domain_hal: u8,
) {
    let zero = core::hint::black_box(0u8);
    for b in buf.iter_mut() {
        *b = core::hint::black_box(zero);
    }
    let slots = (32 - obj_mask.leading_zeros()) as u8;
    write_boardobjgrp_e32_header(buf, CLASS_VOLT_RAIL, slots, obj_mask);
    buf[0x0c] = volt_domain_hal;
    let m = obj_mask.to_le_bytes();
    for j in 0..4 {
        buf[0x10 + j] = core::hint::black_box(m[j]);
    }
}

/// Serializes GV100 `RM_PMU_VOLT_VOLT_RAIL_BOARDOBJ_SET` (`0x50` bytes,
/// `_nv060766rm` + `_nv060764rm`) for rail 0 (`LOGIC`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VbiosVoltRail {
    pub index: u16,
    pub boot_uv: u32,
    pub rel_vfe_idx: u16,
    pub alt_vfe_idx: u16,
    pub ov_vfe_idx: u16,
    pub power_equ_idx: u8,
    pub boot_vfe_idx: u8,
    pub vmin_vfe_idx: u16,
    pub margin_vfe_idx: u16,
    pub scale_power: u8,
    pub leakage_power_equ_idx: u8,
}

/// Parses one active entry from the GV100 BIT P VOLT_RAIL table.
pub fn parse_vbios_volt_rail(table: &[u8], wanted_index: usize) -> Option<VbiosVoltRail> {
    if table.len() < 5 || (table[0] & 0xf0) != 0x10 || table[1] < 5 || table[2] < 13 {
        return None;
    }
    let hsz = usize::from(table[1]);
    let esz = usize::from(table[2]);
    let count = usize::from(table[3]);
    if wanted_index >= count {
        return None;
    }
    let entry = table.get(hsz + wanted_index * esz..hsz + (wanted_index + 1) * esz)?;
    Some(VbiosVoltRail {
        index: wanted_index as u16,
        boot_uv: u32::from_le_bytes(entry[0..4].try_into().ok()?),
        rel_vfe_idx: u16::from(entry[4]),
        alt_vfe_idx: u16::from(entry[5]),
        ov_vfe_idx: u16::from(entry[6]),
        power_equ_idx: entry[7],
        boot_vfe_idx: entry[8],
        vmin_vfe_idx: u16::from(entry[9]),
        margin_vfe_idx: u16::from(entry[10]),
        scale_power: entry[11],
        leakage_power_equ_idx: entry[12],
    })
}

/// Serializes the firmware rail layout from real VBIOS values.
pub fn write_volt_rail_entry_from_vbios(
    buf: &mut [u8; VOLT_RAIL_ENTRY_BYTES],
    rail: &VbiosVoltRail,
    default_device_idx: u8,
) -> bool {
    let zero = core::hint::black_box(0u8);
    for b in buf.iter_mut() {
        *b = core::hint::black_box(zero);
    }
    if default_device_idx >= 32 {
        return false;
    }
    buf[0x00] = 0x02;
    buf[0x02..0x04].copy_from_slice(&rail.index.to_le_bytes());
    buf[0x06..0x08].copy_from_slice(&rail.rel_vfe_idx.to_le_bytes());
    buf[0x08..0x0a].copy_from_slice(&rail.alt_vfe_idx.to_le_bytes());
    buf[0x0a..0x0c].copy_from_slice(&rail.ov_vfe_idx.to_le_bytes());
    buf[0x0c..0x0e].copy_from_slice(&rail.vmin_vfe_idx.to_le_bytes());
    buf[0x0e..0x10].copy_from_slice(&rail.margin_vfe_idx.to_le_bytes());
    buf[0x10] = rail.power_equ_idx;
    buf[0x11] = default_device_idx;
    buf[0x12] = 0xff;
    buf[0x13] = rail.scale_power;
    buf[0x18..0x1c].copy_from_slice(&(1u32 << default_device_idx).to_le_bytes());
    // +20..+34 deltas and +38 initial voltage stay zero; VOLT_LOAD derives
    // the initial hardware rail when +38 is zero.
    true
}

/// Compatibility wrapper for current single-rail callers. New runtime code
/// must parse the ROM and call write_volt_rail_entry_from_vbios directly.
pub fn write_volt_rail_logic_entry(buf: &mut [u8; VOLT_RAIL_ENTRY_BYTES], _boot_uv: u32) {
    let rail = VbiosVoltRail {
        index: 0,
        boot_uv: 800_000,
        rel_vfe_idx: 0,
        alt_vfe_idx: 0xff,
        ov_vfe_idx: 2,
        power_equ_idx: 0,
        boot_vfe_idx: 1,
        vmin_vfe_idx: 3,
        margin_vfe_idx: 0xff,
        scale_power: 1,
        leakage_power_equ_idx: 0xff,
    };
    let _ = write_volt_rail_entry_from_vbios(buf, &rail, 0);
}

/// Serializes the GV100 `VOLT_POLICY` BOARDOBJGRP header (`0x10` bytes, `_nv016606rm`).
pub fn write_volt_policy_grp_hdr(
    buf: &mut [u8; VOLT_POLICY_HDR_BYTES],
    obj_mask: u32,
    perf_core_vf_seq_policy_idx: u8,
) {
    let zero = core::hint::black_box(0u8);
    for b in buf.iter_mut() {
        *b = core::hint::black_box(zero);
    }
    let slots = (32 - obj_mask.leading_zeros()) as u8;
    write_boardobjgrp_e32_header(buf, CLASS_VOLT_POLICY, slots, obj_mask);
    buf[0x0c] = perf_core_vf_seq_policy_idx;
}

/// Serializes GV100 `RM_PMU_VOLT_VOLT_POLICY_SINGLE_RAIL_BOARDOBJ_SET` (`0x20` bytes,
/// `_nv060720rm` + `_nv060718rm`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VbiosVoltPolicy {
    pub index: u16,
    pub policy_type: u8,
    pub rail_idx: u8,
    pub inter_switch_delay_us: u16,
    pub up_step_uv: u32,
    pub down_step_uv: u32,
}

pub fn parse_vbios_volt_policy(table: &[u8], wanted_index: usize) -> Option<VbiosVoltPolicy> {
    if table.len() < 5 || (table[0] & 0xf0) != 0x10 || table[1] < 5 || table[2] < 17 {
        return None;
    }
    let hsz = usize::from(table[1]);
    let esz = usize::from(table[2]);
    let count = usize::from(table[3]);
    if wanted_index >= count {
        return None;
    }
    let entry = table.get(hsz + wanted_index * esz..hsz + (wanted_index + 1) * esz)?;
    Some(VbiosVoltPolicy {
        index: wanted_index as u16,
        policy_type: entry[0],
        rail_idx: entry[1],
        inter_switch_delay_us: u16::from_le_bytes(entry[5..7].try_into().ok()?),
        up_step_uv: u32::from_le_bytes(entry[9..13].try_into().ok()?),
        down_step_uv: u32::from_le_bytes(entry[13..17].try_into().ok()?),
    })
}

pub fn write_volt_policy_entry_from_vbios(
    buf: &mut [u8; VOLT_POLICY_ENTRY_BYTES],
    policy: &VbiosVoltPolicy,
) {
    let zero = core::hint::black_box(0u8);
    for b in buf.iter_mut() {
        *b = core::hint::black_box(zero);
    }
    buf[0x00] = policy.policy_type;
    buf[0x02..0x04].copy_from_slice(&policy.index.to_le_bytes());
    buf[0x06] = policy.rail_idx;
    buf[0x08..0x0a].copy_from_slice(&policy.inter_switch_delay_us.to_le_bytes());
    buf[0x0c..0x10].copy_from_slice(&policy.up_step_uv.to_le_bytes());
    buf[0x10..0x14].copy_from_slice(&policy.down_step_uv.to_le_bytes());
}

/// Compatibility wrapper for B3's active type-four policy.
pub fn write_volt_policy_single_rail_entry(buf: &mut [u8; VOLT_POLICY_ENTRY_BYTES], rail_idx: u8) {
    let policy = VbiosVoltPolicy {
        index: 0,
        policy_type: 4,
        rail_idx,
        inter_switch_delay_us: 200,
        up_step_uv: 0,
        down_step_uv: 25_000,
    };
    write_volt_policy_entry_from_vbios(buf, &policy);
}

/// Builds a `RM_PMU_UNIT_VOLT` `BOARDOBJ_GRP_CMD` RPC (`_nv012207rm`, `0x14` bytes).
pub fn build_volt_boardobjgrp_set_rpc(class_id: u8) -> [u8; RPC_SIZE_BOARDOBJGRP_CMD] {
    let mut rpc = [0u8; RPC_SIZE_BOARDOBJGRP_CMD];
    rpc[0] = 0x00;
    rpc[1] = UNIT_VOLT;
    rpc[2] = FUNC_BOARDOBJ_GRP_CMD;
    rpc[0x10] = class_id;
    rpc[0x11] = 0x00; // bCopyOut = false (CMD_SET)
    rpc
}

/// Builds the VOLT_RAIL status COPYOUT command. The caller owns BAR2/DMA
/// transport and must reject a short, unchanged, or sentinel-filled surface.
pub fn build_volt_boardobjgrp_copyout_rpc(class_id: u8) -> [u8; RPC_SIZE_BOARDOBJGRP_CMD] {
    let mut rpc = build_volt_boardobjgrp_set_rpc(class_id);
    rpc[0x11] = 0x01;
    rpc
}

/// A decoded rail status entry from the firmware COPYOUT surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoltRailStatus {
    pub current_uv: u32,
    pub rel_uv: u32,
    pub alt_uv: u32,
    pub ov_uv: u32,
    pub aggregate_cap_uv: u32,
    pub vmin_uv: u32,
    pub margin_uv: u32,
    pub other_requested_uv: u32,
}

/// Parses the documented portion of one 0x60-byte rail status entry. The
/// generic header is deliberately left to the BAR2 transport owner.
pub fn parse_volt_rail_status_entry(entry: &[u8]) -> Option<VoltRailStatus> {
    if entry.len() < 0x30 {
        return None;
    }
    let rd = |offset: usize| -> u32 {
        u32::from_le_bytes(
            entry[offset..offset + 4]
                .try_into()
                .expect("checked entry bounds"),
        )
    };
    Some(VoltRailStatus {
        current_uv: rd(0x10),
        rel_uv: rd(0x14),
        alt_uv: rd(0x18),
        ov_uv: rd(0x1c),
        aggregate_cap_uv: rd(0x20),
        vmin_uv: rd(0x24),
        margin_uv: rd(0x28),
        other_requested_uv: rd(0x2c),
    })
}

/// SET may proceed only after COPYOUT proves every firmware cap can sustain
/// both the observed rail and the requested safe target.
pub const fn volt_rail_status_allows_target(status: &VoltRailStatus, target_uv: u32) -> bool {
    plausible_observed_logic_rail_uv(status.current_uv)
        && valid_logic_rail_uv(target_uv)
        && status.vmin_uv <= status.current_uv
        && status.vmin_uv <= target_uv
        && status.aggregate_cap_uv >= status.current_uv
        && status.aggregate_cap_uv >= target_uv
        && status.aggregate_cap_uv <= 1_300_000
}

/// Builds the observed 0x14-byte PERF function-two VFE refresh request.
pub fn build_perf_vfe_refresh_rpc() -> [u8; RPC_SIZE_PERF_VFE_REFRESH] {
    let mut rpc = [0u8; RPC_SIZE_PERF_VFE_REFRESH];
    rpc[1] = UNIT_PERF;
    rpc[2] = FUNC_PERF_VFE_REFRESH;
    rpc[0x10] = 0x01;
    rpc
}

/// Builds the VOLT LOAD RPC.
pub fn build_volt_load_rpc() -> [u8; RPC_SIZE_VOLT_LOAD] {
    let mut rpc = [0u8; RPC_SIZE_VOLT_LOAD];
    rpc[0] = 0x00;
    rpc[1] = UNIT_VOLT;
    rpc[2] = FUNC_VOLT_LOAD;
    rpc
}

/// Builds a `RM_PMU_RPC_ID_VOLT_VOLT_RAIL_GET_VOLTAGE` RPC (`_nv060955rm` `0x6b3b340`, `0x18` bytes).
pub fn build_volt_rail_get_voltage_rpc(rail_idx: u8) -> [u8; RPC_SIZE_VOLT_RAIL_GET_VOLTAGE] {
    let mut rpc = [0u8; RPC_SIZE_VOLT_RAIL_GET_VOLTAGE];
    rpc[0] = 0x00;
    rpc[1] = UNIT_VOLT;
    rpc[2] = FUNC_VOLT_RAIL_GET_VOLTAGE;
    rpc[0x14] = rail_idx;
    rpc
}

/// Extracts `voltageuV` from a completed `VOLT_RAIL_GET_VOLTAGE` RPC reply (`+0x10`).
pub fn parse_volt_rail_get_voltage_reply(rpc: &[u8; RPC_SIZE_VOLT_RAIL_GET_VOLTAGE]) -> u32 {
    u32::from_le_bytes([rpc[0x10], rpc[0x11], rpc[0x12], rpc[0x13]])
}

/// Initializes a `RM_PMU_RPC_ID_VOLT_VOLT_SET_VOLTAGE` RPC (`_nv060974rm` `0x6b35730`, `0xd8` bytes)
/// targeting a single rail (`rail_idx = 0` for `LOGIC`) with strict safety clamping.
pub fn init_volt_set_voltage_rpc(
    rpc: &mut [u8; RPC_SIZE_VOLT_SET_VOLTAGE],
    client_id: u8,
    rail_idx: u8,
    target_uv: u32,
) {
    let zero = core::hint::black_box(0u8);
    for b in rpc.iter_mut() {
        *b = core::hint::black_box(zero);
    }
    let clamped_uv = clamp_safe_volt_uv(target_uv);
    let uv = clamped_uv.to_le_bytes();
    rpc[1] = UNIT_VOLT;
    rpc[2] = FUNC_VOLT_SET_VOLTAGE;
    rpc[0x10] = client_id;
    rpc[0x14] = 1;
    rpc[0x18] = rail_idx;
    for j in 0..4 {
        rpc[0x1c + j] = core::hint::black_box(uv[j]);
        rpc[0x20 + j] = core::hint::black_box(uv[j]);
    }
}

/// Builds the same exact VOLT_SET_VOLTAGE packet for a bounded observed rail
/// transition. The normal setter deliberately clamps new boost targets; this
/// variant is restricted to a rail already read from hardware and supports
/// bounded steps from or back to a lower stock VBIOS boot state.
pub fn init_volt_observed_transition_voltage_rpc(
    rpc: &mut [u8; RPC_SIZE_VOLT_SET_VOLTAGE],
    client_id: u8,
    rail_idx: u8,
    restore_uv: u32,
) -> bool {
    if !plausible_observed_logic_rail_uv(restore_uv) {
        return false;
    }
    let zero = core::hint::black_box(0u8);
    for byte in rpc.iter_mut() {
        *byte = core::hint::black_box(zero);
    }
    let uv = restore_uv.to_le_bytes();
    rpc[1] = UNIT_VOLT;
    rpc[2] = FUNC_VOLT_SET_VOLTAGE;
    rpc[0x10] = client_id;
    rpc[0x14] = 1;
    rpc[0x18] = rail_idx;
    for j in 0..4 {
        rpc[0x1c + j] = core::hint::black_box(uv[j]);
        rpc[0x20 + j] = core::hint::black_box(uv[j]);
    }
    true
}

/// VBIOS `BIT 'P'` (`0x50`) Performance Table pointers parsed from a GPU's VBIOS ROM
/// (`_nv060700rm` / `_nv016598rm`, `GPU_PREREQ` 6/7 V/F init).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BitPerfTables {
    pub pstate_ptr: u32,
    pub vfe_var_ptr: u32,
    pub vfe_equ_ptr: u32,
    pub volt_rail_ptr: u32,
    pub volt_device_ptr: u32,
    pub volt_policy_ptr: u32,
    pub clk_domain_ptr: u32,
    pub clk_prog_ptr: u32,
    pub clk_vf_point_ptr: u32,
}

impl BitPerfTables {
    /// Parses a VBIOS `BIT 'P'` (`0x50`) token payload (v2, >= 0x64 bytes) to extract
    /// the ROM offsets of the VOLT, VFE, and CLK BOARDOBJGRP tables.
    pub fn parse_bit_p_token(token: &[u8]) -> Option<Self> {
        if token.len() < 0x5c {
            return None;
        }
        let rd32 = |off: usize| -> u32 {
            if off + 4 <= token.len() {
                u32::from_le_bytes([token[off], token[off + 1], token[off + 2], token[off + 3]])
            } else {
                0
            }
        };
        Some(Self {
            pstate_ptr: rd32(0x00),
            vfe_var_ptr: rd32(0x40),
            vfe_equ_ptr: rd32(0x44),
            volt_rail_ptr: rd32(0x68),
            volt_device_ptr: rd32(0x6c),
            volt_policy_ptr: rd32(0x70),
            clk_domain_ptr: rd32(0x28),
            clk_prog_ptr: rd32(0x2c),
            clk_vf_point_ptr: rd32(0x30),
        })
    }
}

/// Ordered PMU `BOARDOBJGRP` + `LOAD` RPC initialization steps matching 580.178.04
/// `_nv060700rm` & `_nv016598rm` (`GPU_PREREQ` 6/7) for safe all-bin GV100 V/F boost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VfInitStep {
    pub unit_id: u8,
    pub func_id: u8,
    pub class_id: u8,
}

/// Exact 580.178.04 PMU V/F BOARDOBJGRP + LOAD sequence (`VFE -> THERM -> VOLT -> CLK -> PERF`).
pub const GV100_VF_INIT_SEQUENCE: [VfInitStep; 10] = [
    VfInitStep {
        unit_id: 0x0b,
        func_id: 0x00,
        class_id: 0x01,
    }, // PERF VFE_VAR
    VfInitStep {
        unit_id: 0x0b,
        func_id: 0x00,
        class_id: 0x02,
    }, // PERF VFE_EQU
    VfInitStep {
        unit_id: 0x08,
        func_id: 0x00,
        class_id: 0x01,
    }, // THERM_DEVICE
    VfInitStep {
        unit_id: UNIT_VOLT,
        func_id: FUNC_BOARDOBJ_GRP_CMD,
        class_id: CLASS_VOLT_DEVICE,
    },
    VfInitStep {
        unit_id: UNIT_VOLT,
        func_id: FUNC_BOARDOBJ_GRP_CMD,
        class_id: CLASS_VOLT_RAIL,
    },
    VfInitStep {
        unit_id: UNIT_VOLT,
        func_id: FUNC_BOARDOBJ_GRP_CMD,
        class_id: CLASS_VOLT_POLICY,
    },
    VfInitStep {
        unit_id: UNIT_VOLT,
        func_id: FUNC_VOLT_LOAD,
        class_id: 0,
    },
    VfInitStep {
        unit_id: 0x0c,
        func_id: 0x00,
        class_id: 0x01,
    }, // CLK_DOMAIN
    VfInitStep {
        unit_id: 0x0c,
        func_id: 0x00,
        class_id: 0x02,
    }, // CLK_PROG
    VfInitStep {
        unit_id: 0x0c,
        func_id: 0x00,
        class_id: 0x03,
    }, // CLK_VF_POINT
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voltage_clamps_and_vf_curve_are_safe() {
        assert_eq!(clamp_safe_volt_uv(500_000), MIN_SAFE_VOLT_UV);
        assert_eq!(clamp_safe_volt_uv(1_500_000), MAX_SAFE_VOLT_UV);
        assert_eq!(target_volt_uv_for_ndiv(172), 830_000);
        assert_eq!(target_volt_uv_for_ndiv(190), 950_000);
        assert_eq!(target_volt_uv_for_ndiv(204), 1_015_000);
        assert!(target_volt_uv_for_ndiv(250) <= MAX_SAFE_VOLT_UV);
    }

    #[test]
    fn voltage_stepping_respects_25mv_cap() {
        let mut cur = 830_000;
        let target = 950_000;
        let mut steps = 0;
        while cur != target {
            let next = next_volt_step_uv(cur, target);
            assert!(next - cur <= MAX_VOLT_STEP_UV);
            cur = next;
            steps += 1;
        }
        assert_eq!(steps, 5); // 830 -> 855 -> 880 -> 905 -> 930 -> 950
    }

    #[test]
    fn stock_pwm_reference_is_bounded_and_exact() {
        let reference = (160u32 << 16) | 92;
        assert_eq!(decode_stock_pwm_reference(reference), Some((160, 92)));
        assert_eq!(logic_rail_uv_from_pwm(160, 92), Some(875_000));
        assert!(stock_pwm_readback_matches(160, 92, reference));
        assert!(!stock_pwm_readback_matches(160, 91, reference));
        assert_eq!(decode_stock_pwm_reference((160u32 << 16) | 161), None);
        assert_eq!(logic_rail_uv_from_pwm(0, 1), None);
    }

    #[test]
    fn fresh_rail_readback_must_match_the_commanded_step() {
        assert!(logic_rail_readback_matches_target(875_000, 875_000));
        assert!(!logic_rail_readback_matches_target(870_000, 875_000));
        assert!(!logic_rail_readback_matches_target(1_100_000, 1_100_000));
    }

    #[test]
    fn observed_low_boot_rail_transitions_and_restores_exactly() {
        let initial = 718_750;
        let target = 875_000;
        assert!(plausible_observed_logic_rail_uv(initial));
        assert!(!valid_logic_rail_uv(initial));
        assert_eq!(next_boost_step_uv(initial, target), Some(743_750));

        let expected_up = [
            718_750, 743_750, 768_750, 793_750, 818_750, 843_750, 868_750, 875_000,
        ];
        let mut up = initial;
        for &expected in &expected_up[1..] {
            let next = next_boost_step_uv(up, target).unwrap();
            let mut wire = [0u8; RPC_SIZE_VOLT_SET_VOLTAGE];
            assert!(init_volt_observed_transition_voltage_rpc(
                &mut wire,
                VOLT_CLIENT_PERF_CORE_VF_SEQ,
                LOGIC_RAIL_INDEX,
                next,
            ));
            let commanded = u32::from_le_bytes(wire[0x1c..0x20].try_into().unwrap());
            assert_eq!(commanded, expected);
            assert_eq!(
                u32::from_le_bytes(wire[0x20..0x24].try_into().unwrap()),
                commanded
            );
            assert!(commanded - up <= MAX_VOLT_STEP_UV);
            assert!(logic_rail_readback_matches_step(commanded, next));
            up = commanded;
        }
        assert!(logic_rail_readback_matches_target(up, target));

        let mut rpc = [0u8; RPC_SIZE_VOLT_SET_VOLTAGE];
        assert!(init_volt_observed_transition_voltage_rpc(
            &mut rpc,
            VOLT_CLIENT_PERF_CORE_VF_SEQ,
            LOGIC_RAIL_INDEX,
            743_750,
        ));
        assert_eq!(
            u32::from_le_bytes(rpc[0x1c..0x20].try_into().unwrap()),
            743_750
        );

        let mut down = target;
        while down != initial {
            let next = next_restore_step_uv(down, initial).unwrap();
            let mut wire = [0u8; RPC_SIZE_VOLT_SET_VOLTAGE];
            assert!(init_volt_observed_transition_voltage_rpc(
                &mut wire,
                VOLT_CLIENT_PERF_CORE_VF_SEQ,
                LOGIC_RAIL_INDEX,
                next,
            ));
            let commanded = u32::from_le_bytes(wire[0x1c..0x20].try_into().unwrap());
            assert!(down - commanded <= MAX_VOLT_STEP_UV);
            assert!(logic_rail_readback_matches_step(commanded, next));
            down = commanded;
        }
        assert_eq!(down, initial);
        assert!(next_restore_step_uv(target, 1_200_001).is_none());
    }

    // These loads/branches are the faulting GV100 firmware prefix at
    // app 0x25d8a (record66 SHA6c58617a...); they are independent of the writer.
    fn gv100_firmware_device_range_status(wire: &[u8; VOLT_DEVICE_ENTRY_BYTES]) -> u8 {
        let rd = |at| u32::from_le_bytes(wire[at..at + 4].try_into().unwrap());
        let min = rd(0x0c);
        let max = rd(0x10);
        if min == 0 || max == 0 || min > max || rd(0x08) == 0 {
            2
        } else {
            0
        }
    }

    #[test]
    fn gv100_firmware_rejects_old_host_layout_and_accepts_device_payload() {
        let mut old = [0u8; VOLT_DEVICE_ENTRY_BYTES];
        old[0] = 3;
        old[0x08..0x0c].copy_from_slice(&300_000u32.to_le_bytes());
        old[0x0c..0x10].copy_from_slice(&1_300_000u32.to_le_bytes());
        old[0x10..0x14].copy_from_slice(&128u32.to_le_bytes());
        assert_eq!(gv100_firmware_device_range_status(&old), 2);
        let mut wire = [0u8; VOLT_DEVICE_ENTRY_BYTES];
        write_volt_device_pwm_entry(&mut wire, 160, 300_000, 1_000_000);
        assert_eq!(gv100_firmware_device_range_status(&wire), 0);
        assert_eq!(u16::from_le_bytes(wire[2..4].try_into().unwrap()), 0);
        assert_eq!(
            u32::from_le_bytes(wire[0x14..0x18].try_into().unwrap()),
            6_250
        );
        assert_eq!(
            u32::from_le_bytes(wire[0x1c..0x20].try_into().unwrap()),
            160
        );
        assert_eq!(
            u32::from_le_bytes(wire[0x20..0x24].try_into().unwrap()),
            300_000
        );
        assert_eq!(
            u32::from_le_bytes(wire[0x24..0x28].try_into().unwrap()),
            1_000_000
        );
        assert_eq!(u32::from_le_bytes(wire[0x28..0x2c].try_into().unwrap()), 4);
        // Step is a generated voltage difference, not the BIOS duty-count step.
        write_volt_device_pwm_entry(&mut wire, 40, 300_000, 1_000_000);
        assert_eq!(
            u32::from_le_bytes(wire[0x14..0x18].try_into().unwrap()),
            25_000
        );
    }

    #[test]
    fn parses_live_v100_sxm2_volt_device_fixture() {
        // Exact header + 2 active entries from 0000:1a:00.0 PROM 0x348a8 (BIT P[20]).
        let mut tbl = [0u8; 10 + 4 * 28];
        tbl[..10].copy_from_slice(&[0x10, 0x0a, 0x1c, 0x04, 0xff, 0xff, 0x01, 0xe0, 0x01, 0x00]);
        let e0 = 10;
        tbl[e0] = 0x01;
        tbl[e0 + 24..e0 + 26].copy_from_slice(&5_000u16.to_le_bytes());
        let e1 = 10 + 28;
        tbl[e1] = 0x01;
        tbl[e1 + 24..e1 + 26].copy_from_slice(&5_000u16.to_le_bytes());

        let mut out = [VbiosVoltDevice {
            index: 0,
            dev_type: 0,
            pwm_period_raw: 0,
            volt_step_uv: 0,
            min_uv: 0,
            max_uv: 0,
        }; 4];
        let n = parse_vbios_volt_devices(&tbl, &mut out);
        assert_eq!(n, 2);
        assert_eq!(out[0].volt_step_uv, 5_000);
        assert_eq!(out[1].index, 1);
    }

    #[test]
    fn parses_and_serializes_exact_b3_pwm_device() {
        let table = [
            0x10, 0x04, 0x18, 0x08, 0x02, 0x00, 0x80, 0x00, 0xb8, 0x4c, 0x0a, 0xff, 0xe0, 0x93,
            0x04, 0x00, 0x20, 0xd6, 0x13, 0x00, 0xe0, 0x93, 0x04, 0x01, 0x40, 0x42, 0x0f, 0x00,
        ];
        let device = parse_vbios_pwm_device(&table, 0).unwrap();
        assert_eq!(device.switch_delay_us, 128);
        assert_eq!(device.frequency_hz, 675_000);
        assert_eq!(device.ext_device_index, 0xff);
        assert_eq!(
            (device.min_uv, device.max_uv, device.base_uv),
            (300_000, 1_300_000, 300_000)
        );
        assert_eq!(
            (device.duty_step, device.offset_scale_uv, device.pwm_source),
            (1, 1_000_000, 4)
        );
        assert_eq!(
            raw_period_from_pwm_source_clock(&device, 108_000_000),
            Some(160)
        );
        assert_eq!(
            raw_period_from_pwm_source_clock(&device, 27_000_000),
            Some(40)
        );
        assert!(is_known_b3_pwm_device(&device));
        let mut wire = [0u8; VOLT_DEVICE_ENTRY_BYTES];
        assert!(write_volt_device_pwm_entry_from_vbios(
            &mut wire, &device, 160
        ));
        assert_eq!(gv100_firmware_device_range_status(&wire), 0);
        assert_eq!(u32::from_le_bytes(wire[8..12].try_into().unwrap()), 128);
        assert_eq!(
            u32::from_le_bytes(wire[12..16].try_into().unwrap()),
            300_000
        );
        assert_eq!(
            u32::from_le_bytes(wire[16..20].try_into().unwrap()),
            1_300_000
        );
        assert_eq!(u32::from_le_bytes(wire[20..24].try_into().unwrap()), 6_250);
        assert_eq!(u32::from_le_bytes(wire[28..32].try_into().unwrap()), 160);

        let mut unsupported = table;
        unsupported[15] = 1;
        assert!(parse_vbios_pwm_device(&unsupported, 0).is_none());
        unsupported = table;
        unsupported[11] = 0;
        assert!(parse_vbios_pwm_device(&unsupported, 0).is_none());
    }

    #[test]
    fn parses_active_volt_devices_past_disabled_leading_slots() {
        // 8 slots: slots 0..4 disabled (0x00/0xff), slots 4 and 6 active.
        let mut tbl = [0u8; 10 + 8 * 28];
        tbl[..10].copy_from_slice(&[0x10, 0x0a, 0x1c, 0x08, 0xff, 0xff, 0x01, 0xe0, 0x01, 0x00]);
        for i in 0..4 {
            tbl[10 + i * 28] = if i % 2 == 0 { 0x00 } else { 0xff };
        }
        let e4 = 10 + 4 * 28;
        tbl[e4] = 0x03;
        tbl[e4 + 24..e4 + 26].copy_from_slice(&6_250u16.to_le_bytes());
        let e6 = 10 + 6 * 28;
        tbl[e6] = 0x01;
        tbl[e6 + 24..e6 + 26].copy_from_slice(&5_000u16.to_le_bytes());

        let mut out = [VbiosVoltDevice {
            index: 0,
            dev_type: 0,
            pwm_period_raw: 0,
            volt_step_uv: 0,
            min_uv: 0,
            max_uv: 0,
        }; 4];
        let n = parse_vbios_volt_devices(&tbl, &mut out);
        assert_eq!(n, 2);
        assert_eq!(out[0].index, 4);
        assert_eq!(out[0].dev_type, 0x03);
        assert_eq!(out[0].volt_step_uv, 6_250);
        assert_eq!(out[1].index, 6);
        assert_eq!(out[1].dev_type, 0x01);
    }

    #[test]
    fn volt_set_voltage_rpc_matches_580_178_04_layout() {
        let mut rpc = [0u8; RPC_SIZE_VOLT_SET_VOLTAGE];
        init_volt_set_voltage_rpc(&mut rpc, VOLT_CLIENT_PERF_CORE_VF_SEQ, 0, 950_000);
        assert_eq!(rpc[1], UNIT_VOLT);
        assert_eq!(rpc[2], FUNC_VOLT_SET_VOLTAGE);
        assert_eq!(rpc[0x10], VOLT_CLIENT_PERF_CORE_VF_SEQ);
        assert_eq!(u32::from_le_bytes(rpc[0x14..0x18].try_into().unwrap()), 1);
        assert_eq!(rpc[0x18], 0);
        assert_eq!(
            u32::from_le_bytes(rpc[0x1c..0x20].try_into().unwrap()),
            950_000
        );
        // Verify overvolt request is hard-clamped to 1.05 V.
        init_volt_set_voltage_rpc(&mut rpc, VOLT_CLIENT_PERF_CORE_VF_SEQ, 0, 1_400_000);
        assert_eq!(
            u32::from_le_bytes(rpc[0x1c..0x20].try_into().unwrap()),
            MAX_SAFE_VOLT_UV
        );

        assert!(init_volt_observed_transition_voltage_rpc(
            &mut rpc,
            VOLT_CLIENT_PERF_CORE_VF_SEQ,
            LOGIC_RAIL_INDEX,
            718_750,
        ));
        assert_eq!(
            u32::from_le_bytes(rpc[0x1c..0x20].try_into().unwrap()),
            718_750
        );
        assert!(!init_volt_observed_transition_voltage_rpc(
            &mut rpc,
            VOLT_CLIENT_PERF_CORE_VF_SEQ,
            LOGIC_RAIL_INDEX,
            1_200_001,
        ));
    }

    #[test]
    fn bit_p_perf_table_parser_and_vf_init_sequence_match_580_rea() {
        let mut token = [0u8; 0x74];
        token[0x28..0x2c].copy_from_slice(&0x1000u32.to_le_bytes());
        token[0x40..0x44].copy_from_slice(&0x2000u32.to_le_bytes());
        token[0x68..0x6c].copy_from_slice(&0x3000u32.to_le_bytes());
        token[0x6c..0x70].copy_from_slice(&0x3100u32.to_le_bytes());
        token[0x70..0x74].copy_from_slice(&0x3200u32.to_le_bytes());
        let parsed = BitPerfTables::parse_bit_p_token(&token).unwrap();
        assert_eq!(parsed.clk_domain_ptr, 0x1000);
        assert_eq!(parsed.vfe_var_ptr, 0x2000);
        assert_eq!(parsed.volt_rail_ptr, 0x3000);
        assert_eq!(parsed.volt_device_ptr, 0x3100);
        assert_eq!(parsed.volt_policy_ptr, 0x3200);
        assert_eq!(GV100_VF_INIT_SEQUENCE.len(), 10);
        assert_eq!(GV100_VF_INIT_SEQUENCE[6].func_id, FUNC_VOLT_LOAD);
    }

    #[test]
    fn gv100_b3_rail_and_policy_rom_layouts_are_preserved_on_wire() {
        // Exact B3 ROM records at P[26]/P[28], including their headers.
        let rail_table = [
            0x10, 0x05, 0x0d, 0x01, 0x00, 0x00, 0x35, 0x0c, 0x00, 0x00, 0xff, 0x02, 0x00, 0x01,
            0x03, 0xff, 0x01, 0xff,
        ];
        let rail = parse_vbios_volt_rail(&rail_table, 0).unwrap();
        assert_eq!(rail.boot_uv, 800_000);
        assert_eq!(
            (rail.rel_vfe_idx, rail.alt_vfe_idx, rail.ov_vfe_idx),
            (0, 0xff, 2)
        );
        assert_eq!((rail.vmin_vfe_idx, rail.margin_vfe_idx), (3, 0xff));
        let mut rail_wire = [0u8; VOLT_RAIL_ENTRY_BYTES];
        assert!(write_volt_rail_entry_from_vbios(&mut rail_wire, &rail, 0));
        assert_eq!(rail_wire[0], 2);
        assert_eq!(u16::from_le_bytes(rail_wire[6..8].try_into().unwrap()), 0);
        assert_eq!(
            u16::from_le_bytes(rail_wire[8..10].try_into().unwrap()),
            0xff
        );
        assert_eq!(u16::from_le_bytes(rail_wire[10..12].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(rail_wire[12..14].try_into().unwrap()), 3);
        assert_eq!(
            u32::from_le_bytes(rail_wire[0x18..0x1c].try_into().unwrap()),
            1
        );
        assert_eq!(
            u32::from_le_bytes(rail_wire[0x38..0x3c].try_into().unwrap()),
            0
        );
        assert!(!write_volt_rail_entry_from_vbios(&mut rail_wire, &rail, 32));

        let policy_table = [
            0x10, 0x05, 0x11, 0x01, 0x00, 0x04, 0x00, 0x00, 0xff, 0xff, 0xc8, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0xa8, 0x61, 0x00, 0x00,
        ];
        let policy = parse_vbios_volt_policy(&policy_table, 0).unwrap();
        assert_eq!(policy.policy_type, 4);
        assert_eq!(policy.rail_idx, 0);
        assert_eq!(
            (
                policy.inter_switch_delay_us,
                policy.up_step_uv,
                policy.down_step_uv
            ),
            (200, 0, 25_000)
        );
        let mut policy_wire = [0u8; VOLT_POLICY_ENTRY_BYTES];
        write_volt_policy_entry_from_vbios(&mut policy_wire, &policy);
        assert_eq!(policy_wire[0], 4);
        assert_eq!(policy_wire[6], 0);
        assert_eq!(
            u16::from_le_bytes(policy_wire[8..10].try_into().unwrap()),
            200
        );
        assert_eq!(
            u32::from_le_bytes(policy_wire[12..16].try_into().unwrap()),
            0
        );
        assert_eq!(
            u32::from_le_bytes(policy_wire[16..20].try_into().unwrap()),
            25_000
        );
    }

    #[test]
    fn bit_p_rejects_old_short_slot_layout() {
        let mut old = [0u8; 0x5c];
        old[0x4c..0x50].copy_from_slice(&0x3000u32.to_le_bytes());
        let parsed_old = BitPerfTables::parse_bit_p_token(&old).unwrap();
        assert_eq!(parsed_old.volt_rail_ptr, 0);
        let mut new = [0u8; 0x74];
        new[0x68..0x6c].copy_from_slice(&0x4f67u32.to_le_bytes());
        new[0x6c..0x70].copy_from_slice(&0x4ea3u32.to_le_bytes());
        new[0x70..0x74].copy_from_slice(&0x4f79u32.to_le_bytes());
        let parsed = BitPerfTables::parse_bit_p_token(&new).unwrap();
        assert_eq!(
            (
                parsed.volt_rail_ptr,
                parsed.volt_device_ptr,
                parsed.volt_policy_ptr
            ),
            (0x4f67, 0x4ea3, 0x4f79)
        );
    }

    #[test]
    fn rail_status_and_refresh_packets_gate_set() {
        let mut entry = [0u8; VOLT_RAIL_STATUS_ENTRY_BYTES];
        entry[0x10..0x14].copy_from_slice(&830_000u32.to_le_bytes());
        entry[0x20..0x24].copy_from_slice(&1_300_000u32.to_le_bytes());
        entry[0x24..0x28].copy_from_slice(&800_000u32.to_le_bytes());
        let status = parse_volt_rail_status_entry(&entry).unwrap();
        assert!(volt_rail_status_allows_target(&status, 1_015_000));
        entry[0x20..0x24].copy_from_slice(&900_000u32.to_le_bytes());
        assert!(!volt_rail_status_allows_target(
            &parse_volt_rail_status_entry(&entry).unwrap(),
            1_015_000
        ));
        assert!(parse_volt_rail_status_entry(&entry[..0x2f]).is_none());

        let copyout = build_volt_boardobjgrp_copyout_rpc(CLASS_VOLT_RAIL);
        assert_eq!(
            (copyout[1], copyout[2], copyout[0x10], copyout[0x11]),
            (UNIT_VOLT, 0, CLASS_VOLT_RAIL, 1)
        );
        let refresh = build_perf_vfe_refresh_rpc();
        assert_eq!(
            (refresh[1], refresh[2], refresh[0x10]),
            (UNIT_PERF, FUNC_PERF_VFE_REFRESH, 1)
        );
    }
}
