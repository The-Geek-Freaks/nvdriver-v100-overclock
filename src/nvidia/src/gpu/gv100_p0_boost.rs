//! Live GV100 (Tesla V100) dynamic P0 voltage & NAFLL auto-boost with thermal guard.
//!
//! Raises GV100 core voltage (`NV_THERM_VID0_PWM_0/1` `0x20340`/`0x20344`) and smoothly
//! ramps the four GV100 AVFS NAFLL clock domains (`XBAR`, `NVD`, `SYS`, `GPC`) from
//! VBIOS boot clocks (`NDIV = 74`, `555.0 MHz`) to P0 boost frequencies
//! (`XBAR 1320.0 MHz`, `NVD 1237.5 MHz`, `SYS 1282.5 MHz`, `GPC 1530.0 MHz` default).
//!
//! Includes a 1 Hz on-die thermal guard (`NV_THERM_TEMPENC_TEMP_FIXED_POINT` `0x20400`)
//! with hysteresis that smoothly steps GPC clock & voltage down at `>= 75 C` (`1380 MHz`)
//! and `>= 81 C` (`1200 MHz`), and cleanly restores boot clocks/voltage on teardown.
use crate::gpu::registers::RegisterIo;

/// `NV_PMC_BOOT_0` chip-ID canary (`0x000000`).
pub const PMC_BOOT_0: u32 = 0x0000_0000;
/// Expected `NV_PMC_BOOT_0` value on GV100 (`Tesla V100`).
pub const BOOT0_GV100: u32 = 0x1400_00a1;

/// `NV_THERM_VID0_PWM_0` (period in `[11:0]`) and `NV_THERM_VID0_PWM_1` (duty in `[11:0]`, bit 31 = trigger).
pub const VID0_PWM_0: u32 = 0x0002_0340;
pub const VID0_PWM_1: u32 = 0x0002_0344;
pub const VID_PWM_TRIGGER: u32 = 0x8000_0000;
pub const P0_VID_PERIOD: u32 = 0x0000_00a0; // 160 (exact stock 580.178.04 P0 period)

/// `NV_THERM_TEMPENC_TEMP_FIXED_POINT` (`0x020400`): bits `[8:0]` = on-die temp in deg C.
pub const THERM_TEMP_C: u32 = 0x0002_0400;

/// Derived SYS/HUB clock dividers (`0x1371d0` / `0x1371d8`) set to div-2.0 for P0.
pub const LDIV_0: u32 = 0x0013_71d0;
pub const LDIV_1: u32 = 0x0013_71d8;
pub const P0_LDIV_VAL: u32 = 0x8710_0202;

/// The four active GV100 AVFS NAFLL register bases (verified via 580.178.04 REA + live MMIO).
pub const NAFLL_XBAR: u32 = 0x0013_6400;
pub const NAFLL_NVD: u32 = 0x0013_6600;
pub const NAFLL_SYS: u32 = 0x0013_6e00;
pub const NAFLL_GPC: u32 = 0x0013_2a00;

pub const NAFLL_OFF_CTRL: u32 = 0x00;
pub const NAFLL_OFF_DEBUG2: u32 = 0x50;
pub const NAFLL_OFF_SW_FREQ_REQ: u32 = 0x58;
pub const NAFLL_LOCKED_MASK: u32 = 0x0001_0001;
pub const NAFLL_SW_OVERRIDE_NDIV: u32 = 0x0000_000c; // bits [3:2] = 0b11
pub const NAFLL_NDIV_MASK: u32 = 0x0000_1ff0; // bits [12:4]

/// Target P0 NDIVs (`MHz = ndiv * 7.5`): XBAR=1380.0, NVD=1350.0, SYS=1410.0, GPC=1425.0 MHz.
pub const P0_XBAR_NDIV: u16 = 184; // 1380.0 MHz (matches 1107 MHz HBM2 + NVLink)
pub const P0_NVD_NDIV: u16 = 180; // 1350.0 MHz
pub const P0_SYS_NDIV: u16 = 188; // 1410.0 MHz (FE/SKED/CWD command processor)
pub const DEFAULT_P0_GPC_NDIV: u16 = 190; // 1425.0 MHz (all-load V100-SXM2 sweet spot)
pub const WARM_GPC_NDIV: u16 = 180; // 1350.0 MHz (thermal step 1)
pub const HOT_GPC_NDIV: u16 = 160; // 1200.0 MHz (thermal step 2)
pub const MIN_SAFE_GPC_NDIV: u16 = 74; // 555.0 MHz (boot)
pub const MAX_SAFE_GPC_NDIV: u16 = 204; // 1530.0 MHz (V100-SXM2 factory max boost)

/// Thermal guard thresholds (deg C) with 4-5 C hysteresis (V100 TjMax throttle = 83 C).
pub const TEMP_WARM_ENTER_C: u32 = 75;
pub const TEMP_WARM_EXIT_C: u32 = 71;
pub const TEMP_HOT_ENTER_C: u32 = 81;
pub const TEMP_HOT_EXIT_C: u32 = 76;

const RAMP_STEP_NDIV: u16 = 16;
const RAMP_DELAY_US: u32 = 500;
const VR_SETTLE_US: u32 = 2_000;
const VID_POLL_LIMIT: u32 = 1_000;

#[inline]
pub const fn ndiv_to_khz(ndiv: u16) -> u32 {
    (ndiv as u32) * 7_500
}

/// Calibrated GV100 VID0 PWM duty for a given GPC NDIV (period = 160).
///
/// Derived from live stock 580.178.04 VF points on Tesla V100-SXM2-32GB:
/// - `NDIV 173 (1297.5 MHz)` -> `duty 68 (0x44)`
/// - `NDIV 179 (1342.5 MHz)` -> `duty 72 (0x48)`
/// - Extrapolated slope `+2/3` duty per NDIV + 1-step margin:
///   - `NDIV 160 (1200.0 MHz)` -> `duty 62 (0x3e)`
///   - `NDIV 184 (1380.0 MHz)` -> `duty 76 (0x4c)`
///   - `NDIV 204 (1530.0 MHz)` -> `duty 90 (0x5a)`
#[inline]
pub const fn vid_duty_for_ndiv(ndiv: u16) -> u32 {
    if ndiv <= 160 {
        return 62;
    }
    let delta = (ndiv as u32) - 160;
    let duty = 62 + (delta * 2 + 1) / 3 + 1;
    if duty > 96 {
        96
    } else {
        duty
    }
}

#[inline]
const fn is_bus_error(val: u32) -> bool {
    val == u32::MAX || (val & 0xfff0_0000) == 0xbad0_0000
}

#[inline]
fn rd<R: RegisterIo>(regs: &mut R, offset: u32) -> u32 {
    regs.read32(offset).unwrap_or(u32::MAX)
}

#[inline]
fn wr<R: RegisterIo>(regs: &mut R, offset: u32, value: u32) {
    let _ = regs.write32(offset, value);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThermalTier {
    Full = 0,
    Warm = 1,
    Hot = 2,
}

/// Saved boot state + live dynamic boost state for thermal guard & clean teardown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedP0State {
    pub vid_pwm0: u32,
    pub vid_pwm1: u32,
    pub ldiv0: u32,
    pub ldiv1: u32,
    pub orig_ndiv: [u16; 4],
    pub max_gpc_ndiv: u16,
    pub cur_gpc_ndiv: u16,
    pub cur_vid_duty: u32,
    pub tier: ThermalTier,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum P0BoostStatus {
    Boosted {
        saved: SavedP0State,
        gpc_from_khz: u32,
        gpc_to_khz: u32,
        xbar_to_khz: u32,
    },
    Disabled,
    NotGv100(u32),
    NafllNotReady(u32),
    InvalidTarget(u16),
}

const NAFLLS: [u32; 4] = [NAFLL_XBAR, NAFLL_NVD, NAFLL_SYS, NAFLL_GPC];

fn write_vid_pwm<R: RegisterIo, D: FnMut(u32)>(
    regs: &mut R,
    period: u32,
    duty: u32,
    delay_us: &mut D,
) {
    let cur0 = rd(regs, VID0_PWM_0);
    let cur1 = rd(regs, VID0_PWM_1);
    let new0 = (cur0 & 0xffff_f000) | (period & 0x0fff);
    let new1 = (cur1 & 0xffff_f000) | (duty & 0x0fff) | VID_PWM_TRIGGER;
    wr(regs, VID0_PWM_0, new0);
    wr(regs, VID0_PWM_1, new1);
    let mut polls = 0u32;
    while polls < VID_POLL_LIMIT {
        if (rd(regs, VID0_PWM_1) & VID_PWM_TRIGGER) == 0 {
            break;
        }
        delay_us(10);
        polls += 1;
    }
}

fn write_nafll_ndiv<R: RegisterIo>(regs: &mut R, base: u32, ndiv: u16) {
    let cur = rd(regs, base + NAFLL_OFF_SW_FREQ_REQ);
    let next = (cur & !(NAFLL_NDIV_MASK | NAFLL_SW_OVERRIDE_NDIV))
        | (((ndiv as u32) & 0x1ff) << 4)
        | NAFLL_SW_OVERRIDE_NDIV;
    wr(regs, base + NAFLL_OFF_SW_FREQ_REQ, next);
}

fn ramp_naflls<R: RegisterIo, D: FnMut(u32)>(
    regs: &mut R,
    from: [u16; 4],
    to: [u16; 4],
    delay_us: &mut D,
) {
    let mut cur = from;
    loop {
        let mut any_moved = false;
        let mut i = 0usize;
        while i < 4 {
            if cur[i] < to[i] {
                let next = cur[i].saturating_add(RAMP_STEP_NDIV).min(to[i]);
                write_nafll_ndiv(regs, NAFLLS[i], next);
                cur[i] = next;
                any_moved = true;
            } else if cur[i] > to[i] {
                let next = cur[i].saturating_sub(RAMP_STEP_NDIV).max(to[i]);
                write_nafll_ndiv(regs, NAFLLS[i], next);
                cur[i] = next;
                any_moved = true;
            }
            i += 1;
        }
        if !any_moved {
            break;
        }
        delay_us(RAMP_DELAY_US);
    }
}

fn ramp_single_gpc<R: RegisterIo, D: FnMut(u32)>(
    regs: &mut R,
    from: u16,
    to: u16,
    delay_us: &mut D,
) {
    let mut cur = from;
    while cur != to {
        cur = if cur < to {
            cur.saturating_add(RAMP_STEP_NDIV).min(to)
        } else {
            cur.saturating_sub(RAMP_STEP_NDIV).max(to)
        };
        write_nafll_ndiv(regs, NAFLL_GPC, cur);
        delay_us(RAMP_DELAY_US);
    }
}

/// Raises GV100 voltage and smoothly ramps XBAR/NVD/SYS/GPC NAFLLs to P0 boost.
///
/// Pass `target_gpc_ndiv == 0` to leave clocks at VBIOS boot defaults.
#[inline(never)]
pub fn boost_gv100_p0<R: RegisterIo, D: FnMut(u32)>(
    regs: &mut R,
    target_gpc_ndiv: u16,
    mut delay_us: D,
) -> P0BoostStatus {
    if target_gpc_ndiv == 0 {
        return P0BoostStatus::Disabled;
    }
    if !(MIN_SAFE_GPC_NDIV..=MAX_SAFE_GPC_NDIV).contains(&target_gpc_ndiv) {
        return P0BoostStatus::InvalidTarget(target_gpc_ndiv);
    }

    let boot0 = rd(regs, PMC_BOOT_0);
    if boot0 != BOOT0_GV100 {
        return P0BoostStatus::NotGv100(boot0);
    }

    let mut orig_ndiv = [0u16; 4];
    let mut i = 0usize;
    while i < 4 {
        let ctrl = rd(regs, NAFLLS[i] + NAFLL_OFF_CTRL);
        if is_bus_error(ctrl) || (ctrl & NAFLL_LOCKED_MASK) != NAFLL_LOCKED_MASK {
            return P0BoostStatus::NafllNotReady(NAFLLS[i]);
        }
        let req = rd(regs, NAFLLS[i] + NAFLL_OFF_SW_FREQ_REQ);
        if is_bus_error(req) {
            return P0BoostStatus::NafllNotReady(NAFLLS[i]);
        }
        orig_ndiv[i] = ((req >> 4) & 0x1ff) as u16;
        i += 1;
    }

    let duty = vid_duty_for_ndiv(target_gpc_ndiv);
    let saved = SavedP0State {
        vid_pwm0: rd(regs, VID0_PWM_0),
        vid_pwm1: rd(regs, VID0_PWM_1),
        ldiv0: rd(regs, LDIV_0),
        ldiv1: rd(regs, LDIV_1),
        orig_ndiv,
        max_gpc_ndiv: target_gpc_ndiv,
        cur_gpc_ndiv: target_gpc_ndiv,
        cur_vid_duty: duty,
        tier: ThermalTier::Full,
    };

    // Step 1: Raise core voltage rail FIRST and wait for VR settling.
    write_vid_pwm(regs, P0_VID_PERIOD, duty, &mut delay_us);
    delay_us(VR_SETTLE_US);

    // Step 2: Set derived SYS/HUB LDIV to div-2.0 before raising fabric clocks.
    wr(regs, LDIV_0, P0_LDIV_VAL);
    wr(regs, LDIV_1, P0_LDIV_VAL);

    // Step 3: Smoothly ramp XBAR, NVD, SYS, and GPC NAFLLs to P0 targets.
    let targets = [P0_XBAR_NDIV, P0_NVD_NDIV, P0_SYS_NDIV, target_gpc_ndiv];
    ramp_naflls(regs, orig_ndiv, targets, &mut delay_us);

    P0BoostStatus::Boosted {
        saved,
        gpc_from_khz: ndiv_to_khz(orig_ndiv[3]),
        gpc_to_khz: ndiv_to_khz(target_gpc_ndiv),
        xbar_to_khz: ndiv_to_khz(P0_XBAR_NDIV),
    }
}

/// 1 Hz dynamic thermal guard: reads on-die temperature (`0x20400`) and smoothly
/// adjusts GPC NAFLL & VID0 voltage with hysteresis.
///
/// Returns `Some((temp_c, new_gpc_khz))` only when a tier transition occurs.
#[inline(never)]
pub fn thermal_tick_gv100_p0<R: RegisterIo, D: FnMut(u32)>(
    regs: &mut R,
    state: &mut SavedP0State,
    mut delay_us: D,
) -> Option<(u32, u32)> {
    let raw = rd(regs, THERM_TEMP_C);
    if is_bus_error(raw) {
        return None;
    }
    let temp_c = raw & 0x1ff;
    let next_tier = match state.tier {
        ThermalTier::Full => {
            if temp_c >= TEMP_HOT_ENTER_C {
                ThermalTier::Hot
            } else if temp_c >= TEMP_WARM_ENTER_C {
                ThermalTier::Warm
            } else {
                ThermalTier::Full
            }
        }
        ThermalTier::Warm => {
            if temp_c >= TEMP_HOT_ENTER_C {
                ThermalTier::Hot
            } else if temp_c <= TEMP_WARM_EXIT_C {
                ThermalTier::Full
            } else {
                ThermalTier::Warm
            }
        }
        ThermalTier::Hot => {
            if temp_c <= TEMP_WARM_EXIT_C {
                ThermalTier::Full
            } else if temp_c <= TEMP_HOT_EXIT_C {
                ThermalTier::Warm
            } else {
                ThermalTier::Hot
            }
        }
    };
    if next_tier == state.tier {
        return None;
    }
    let next_ndiv = match next_tier {
        ThermalTier::Full => state.max_gpc_ndiv,
        ThermalTier::Warm => state.max_gpc_ndiv.min(WARM_GPC_NDIV),
        ThermalTier::Hot => state.max_gpc_ndiv.min(HOT_GPC_NDIV),
    };
    let next_duty = vid_duty_for_ndiv(next_ndiv);
    if next_ndiv > state.cur_gpc_ndiv {
        // Raising clock: raise voltage FIRST, wait VR settle, then ramp clock UP.
        if next_duty != state.cur_vid_duty {
            write_vid_pwm(regs, P0_VID_PERIOD, next_duty, &mut delay_us);
            delay_us(VR_SETTLE_US);
        }
        ramp_single_gpc(regs, state.cur_gpc_ndiv, next_ndiv, &mut delay_us);
    } else if next_ndiv < state.cur_gpc_ndiv {
        // Lowering clock: ramp clock DOWN first, then lower voltage.
        ramp_single_gpc(regs, state.cur_gpc_ndiv, next_ndiv, &mut delay_us);
        if next_duty != state.cur_vid_duty {
            write_vid_pwm(regs, P0_VID_PERIOD, next_duty, &mut delay_us);
            delay_us(VR_SETTLE_US);
        }
    }
    state.tier = next_tier;
    state.cur_gpc_ndiv = next_ndiv;
    state.cur_vid_duty = next_duty;
    Some((temp_c, ndiv_to_khz(next_ndiv)))
}

/// Restores GV100 NAFLL clocks FIRST, then derived LDIVs, then boot core voltage.
#[inline(never)]
pub fn restore_gv100_p0<R: RegisterIo, D: FnMut(u32)>(
    regs: &mut R,
    saved: SavedP0State,
    mut delay_us: D,
) {
    if rd(regs, PMC_BOOT_0) != BOOT0_GV100 {
        return;
    }
    let mut cur = [0u16; 4];
    let mut i = 0usize;
    while i < 4 {
        let req = rd(regs, NAFLLS[i] + NAFLL_OFF_SW_FREQ_REQ);
        cur[i] = if is_bus_error(req) {
            saved.orig_ndiv[i]
        } else {
            ((req >> 4) & 0x1ff) as u16
        };
        i += 1;
    }

    // Lower clocks FIRST before lowering voltage.
    ramp_naflls(regs, cur, saved.orig_ndiv, &mut delay_us);
    wr(regs, LDIV_0, saved.ldiv0);
    wr(regs, LDIV_1, saved.ldiv1);
    write_vid_pwm(regs, saved.vid_pwm0, saved.vid_pwm1, &mut delay_us);
    delay_us(VR_SETTLE_US);
}

/// Result classification for the independent stock-digital-reference experiment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StockP0Rollback {
    Verified,
    Unsafe,
}

/// This deliberately describes register-control evidence, not analog V/F parity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StockP0Error {
    InvalidReference,
    InvalidTarget(u16),
    NotGv100(u32),
    Read(u32),
    Write(u32),
    PwmTriggerTimeout,
    Pwm0Drift,
    PwmReadbackMismatch,
    NafllNotReady(u32),
    NafllReadbackMismatch(u32),
    SensorFailed,
    Failed { rollback: StockP0Rollback },
}

/// Saved raw controls for the bounded stock-PWM experiment.  `raw_req` retains
/// the original override bits; it is never reconstructed on teardown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StockP0Session {
    raw_pwm0: u32,
    raw_pwm1: u32,
    raw_ldiv0: u32,
    raw_ldiv1: u32,
    raw_req: [u32; 4],
    ref_duty: u32,
    initial_max_gpc: u16,
    cur_gpc: u16,
    tier: ThermalTier,
    sensor_latched: bool,
    firmware_voltage: bool,
}

const STOCK_DUTY_MIN: u32 = 88;
const STOCK_DUTY_MAX: u32 = 92;
const STOCK_PWM_STEP: u32 = 4;

#[inline]
fn stock_read<R: RegisterIo>(regs: &mut R, off: u32) -> Result<u32, StockP0Error> {
    match regs.read32(off) {
        Ok(v) if !is_bus_error(v) => Ok(v),
        _ => Err(StockP0Error::Read(off)),
    }
}

#[inline]
fn stock_write<R: RegisterIo>(regs: &mut R, off: u32, v: u32) -> Result<(), StockP0Error> {
    regs.write32(off, v).map_err(|_| StockP0Error::Write(off))
}

fn stock_locked_req<R: RegisterIo>(regs: &mut R, base: u32) -> Result<u32, StockP0Error> {
    let ctrl = stock_read(regs, base + NAFLL_OFF_CTRL)?;
    if (ctrl & NAFLL_LOCKED_MASK) != NAFLL_LOCKED_MASK {
        return Err(StockP0Error::NafllNotReady(base));
    }
    stock_read(regs, base + NAFLL_OFF_SW_FREQ_REQ)
}

fn stock_set_req<R: RegisterIo>(regs: &mut R, base: u32, raw: u32) -> Result<(), StockP0Error> {
    stock_write(regs, base + NAFLL_OFF_SW_FREQ_REQ, raw)?;
    let got = stock_locked_req(regs, base)?;
    if got != raw {
        Err(StockP0Error::NafllReadbackMismatch(base))
    } else {
        Ok(())
    }
}

fn stock_ramp_one<R: RegisterIo, D: FnMut(u32)>(
    regs: &mut R,
    base: u32,
    to_raw: u32,
    delay_us: &mut D,
) -> Result<(), StockP0Error> {
    let mut cur = stock_locked_req(regs, base)?;
    let target = ((to_raw & NAFLL_NDIV_MASK) >> 4) as u16;
    loop {
        let now = ((cur & NAFLL_NDIV_MASK) >> 4) as u16;
        if now == target {
            break;
        }
        let next = if now < target {
            now.saturating_add(RAMP_STEP_NDIV).min(target)
        } else {
            now.saturating_sub(RAMP_STEP_NDIV).max(target)
        };
        // An intermediate must be an active override too; preserving boot's
        // clear override bit would defer every step to one final jump.
        let next_raw = (cur & !(NAFLL_NDIV_MASK | NAFLL_SW_OVERRIDE_NDIV))
            | ((next as u32) << 4)
            | NAFLL_SW_OVERRIDE_NDIV;
        stock_set_req(regs, base, next_raw)?;
        cur = next_raw;
        delay_us(RAMP_DELAY_US);
    }
    // Restore exact original override/control bits only after reaching its NDIV.
    if cur != to_raw {
        stock_set_req(regs, base, to_raw)?;
    }
    Ok(())
}

fn stock_ramp_all<R: RegisterIo, D: FnMut(u32)>(
    regs: &mut R,
    targets: [u32; 4],
    delay_us: &mut D,
) -> Result<(), StockP0Error> {
    let mut cur = [0; 4];
    for i in 0..4 {
        cur[i] = stock_locked_req(regs, NAFLLS[i])?;
    }
    loop {
        let mut moved = false;
        for i in 0..4 {
            let now = ((cur[i] & NAFLL_NDIV_MASK) >> 4) as u16;
            let target = ((targets[i] & NAFLL_NDIV_MASK) >> 4) as u16;
            if now == target {
                continue;
            }
            let next = if now < target {
                now.saturating_add(RAMP_STEP_NDIV).min(target)
            } else {
                now.saturating_sub(RAMP_STEP_NDIV).max(target)
            };
            let raw = (cur[i] & !(NAFLL_NDIV_MASK | NAFLL_SW_OVERRIDE_NDIV))
                | ((next as u32) << 4)
                | NAFLL_SW_OVERRIDE_NDIV;
            stock_set_req(regs, NAFLLS[i], raw)?;
            cur[i] = raw;
            moved = true;
        }
        if !moved {
            break;
        }
        delay_us(RAMP_DELAY_US);
    }
    // Only after the requested NDIV has been reached may a saved raw request
    // restore its original override bits.
    for i in 0..4 {
        if cur[i] != targets[i] {
            stock_set_req(regs, NAFLLS[i], targets[i])?;
        }
    }
    Ok(())
}

fn stock_pwm_to<R: RegisterIo, D: FnMut(u32)>(
    regs: &mut R,
    target_duty: u32,
    delay_us: &mut D,
) -> Result<(), StockP0Error> {
    let p0 = stock_read(regs, VID0_PWM_0)?;
    // The captured NVIDIA reference has a raw PWM0 of exactly 0x000000a0.
    // High bits are not accepted as an equivalent period representation.
    if p0 != P0_VID_PERIOD {
        return Err(StockP0Error::InvalidReference);
    }
    let mut p1 = stock_read(regs, VID0_PWM_1)?;
    let mut duty = p1 & 0x0fff;
    while duty != target_duty {
        let next = if duty < target_duty {
            duty.saturating_add(STOCK_PWM_STEP).min(target_duty)
        } else {
            duty.saturating_sub(STOCK_PWM_STEP).max(target_duty)
        };
        let requested = (p1 & !(0x0fff | VID_PWM_TRIGGER)) | next | VID_PWM_TRIGGER;
        // REA shows the stock path commits the exact raw period before every
        // duty trigger, even though the period remains unchanged at 0xa0.
        // A failed or altered period command is in-flight/unverified: do not
        // issue a duty trigger or attempt a rollback command after it.
        if stock_write(regs, VID0_PWM_0, p0).is_err() || stock_read(regs, VID0_PWM_0) != Ok(p0) {
            return Err(StockP0Error::Pwm0Drift);
        }
        stock_write(regs, VID0_PWM_1, requested)?;
        let mut cleared = false;
        for _ in 0..VID_POLL_LIMIT {
            p1 = stock_read(regs, VID0_PWM_1)?;
            if (p1 & VID_PWM_TRIGGER) == 0 {
                cleared = true;
                break;
            }
            delay_us(10);
        }
        if !cleared {
            return Err(StockP0Error::PwmTriggerTimeout);
        }
        if stock_read(regs, VID0_PWM_0)? != p0 {
            return Err(StockP0Error::Pwm0Drift);
        }
        if (p1 & 0x0fff) != next
            || (p1 & !(0x0fff | VID_PWM_TRIGGER)) != (requested & !(0x0fff | VID_PWM_TRIGGER))
        {
            return Err(StockP0Error::PwmReadbackMismatch);
        }
        duty = next;
        // Each committed PWM point gets its own bounded VR settle interval.
        delay_us(VR_SETTLE_US);
    }
    Ok(())
}

impl StockP0Session {
    /// Starts from an already BDF-resolved, original-driver reference packed as
    /// `(period << 16) | duty`. It never synthesizes a voltage from an NDIV.
    #[inline(never)]
    pub fn begin<R: RegisterIo, D: FnMut(u32)>(
        regs: &mut R,
        packed_reference: u32,
        target_gpc: u16,
        delay_us: D,
    ) -> Result<Self, StockP0Error> {
        Self::begin_inner(regs, packed_reference, target_gpc, false, delay_us)
    }

    /// Firmware owns the voltage rails before this constructor is called. The
    /// session therefore validates, but never writes, either PWM register.
    #[inline(never)]
    pub fn begin_firmware_voltage<R: RegisterIo, D: FnMut(u32)>(
        regs: &mut R,
        packed_reference: u32,
        target_gpc: u16,
        delay_us: D,
    ) -> Result<Self, StockP0Error> {
        Self::begin_inner(regs, packed_reference, target_gpc, true, delay_us)
    }

    fn begin_inner<R: RegisterIo, D: FnMut(u32)>(
        regs: &mut R,
        packed_reference: u32,
        target_gpc: u16,
        firmware_voltage: bool,
        mut delay_us: D,
    ) -> Result<Self, StockP0Error> {
        let (period, duty) = crate::gpu::pmu_volt::decode_stock_pwm_reference(packed_reference)
            .ok_or(StockP0Error::InvalidReference)?;
        let uv = crate::gpu::pmu_volt::logic_rail_uv_from_pwm(period, duty)
            .ok_or(StockP0Error::InvalidReference)?;
        if period != P0_VID_PERIOD
            || !(STOCK_DUTY_MIN..=STOCK_DUTY_MAX).contains(&duty)
            || !(800_000..=1_050_000).contains(&uv)
        {
            return Err(StockP0Error::InvalidReference);
        }
        if !(MIN_SAFE_GPC_NDIV..=MAX_SAFE_GPC_NDIV).contains(&target_gpc) {
            return Err(StockP0Error::InvalidTarget(target_gpc));
        }
        let boot = stock_read(regs, PMC_BOOT_0)?;
        if boot != BOOT0_GV100 {
            return Err(StockP0Error::NotGv100(boot));
        }
        // Entire raw state is captured before the first write.
        let raw_pwm0 = stock_read(regs, VID0_PWM_0)?;
        let raw_pwm1 = stock_read(regs, VID0_PWM_1)?;
        let current_duty = raw_pwm1 & 0x0fff;
        if raw_pwm0 != P0_VID_PERIOD
            || (raw_pwm1 & VID_PWM_TRIGGER) != 0
            || current_duty == 0
            || current_duty > duty
            || duty > period
        {
            return Err(StockP0Error::InvalidReference);
        }
        if firmware_voltage && current_duty != duty {
            return Err(StockP0Error::InvalidReference);
        }
        let raw_ldiv0 = stock_read(regs, LDIV_0)?;
        let raw_ldiv1 = stock_read(regs, LDIV_1)?;
        let mut raw_req = [0; 4];
        for i in 0..4 {
            raw_req[i] = stock_locked_req(regs, NAFLLS[i])?;
        }
        let start_gpc = ((raw_req[3] & NAFLL_NDIV_MASK) >> 4) as u16;
        if !(MIN_SAFE_GPC_NDIV..=172).contains(&start_gpc) {
            return Err(StockP0Error::InvalidTarget(start_gpc));
        }
        let mut session = Self {
            raw_pwm0,
            raw_pwm1,
            raw_ldiv0,
            raw_ldiv1,
            raw_req,
            ref_duty: duty,
            initial_max_gpc: target_gpc,
            cur_gpc: start_gpc,
            tier: ThermalTier::Full,
            sensor_latched: false,
            firmware_voltage,
        };
        let targets = [P0_XBAR_NDIV, P0_NVD_NDIV, P0_SYS_NDIV, target_gpc];
        let mut target_raw = raw_req;
        for i in 0..4 {
            target_raw[i] = (target_raw[i] & !(NAFLL_NDIV_MASK | NAFLL_SW_OVERRIDE_NDIV))
                | ((targets[i] as u32) << 4)
                | NAFLL_SW_OVERRIDE_NDIV;
        }
        let result = (|| {
            if !firmware_voltage {
                stock_pwm_to(regs, duty, &mut delay_us)?;
                delay_us(VR_SETTLE_US);
            }
            stock_write(regs, LDIV_0, P0_LDIV_VAL)?;
            if stock_read(regs, LDIV_0)? != P0_LDIV_VAL {
                return Err(StockP0Error::Write(LDIV_0));
            }
            stock_write(regs, LDIV_1, P0_LDIV_VAL)?;
            if stock_read(regs, LDIV_1)? != P0_LDIV_VAL {
                return Err(StockP0Error::Write(LDIV_1));
            }
            stock_ramp_all(regs, target_raw, &mut delay_us)?;
            Ok(())
        })();
        if let Err(error) = result {
            // An in-flight PWM command is not safe to supersede or roll back.
            if !firmware_voltage
                && (error == StockP0Error::PwmTriggerTimeout || error == StockP0Error::Pwm0Drift)
            {
                return Err(StockP0Error::Failed {
                    rollback: StockP0Rollback::Unsafe,
                });
            }
            return Err(match session.restore(regs, &mut delay_us) {
                Ok(()) => StockP0Error::Failed {
                    rollback: StockP0Rollback::Verified,
                },
                Err(_) => StockP0Error::Failed {
                    rollback: StockP0Rollback::Unsafe,
                },
            });
        }
        session.cur_gpc = target_gpc;
        Ok(session)
    }

    fn safe_restore_clocks<R: RegisterIo, D: FnMut(u32)>(
        &self,
        regs: &mut R,
        delay_us: &mut D,
    ) -> Result<(), StockP0Error> {
        stock_ramp_all(regs, self.raw_req, delay_us)?;
        stock_write(regs, LDIV_0, self.raw_ldiv0)?;
        if stock_read(regs, LDIV_0)? != self.raw_ldiv0 {
            return Err(StockP0Error::Write(LDIV_0));
        }
        stock_write(regs, LDIV_1, self.raw_ldiv1)?;
        if stock_read(regs, LDIV_1)? != self.raw_ldiv1 {
            return Err(StockP0Error::Write(LDIV_1));
        }
        Ok(())
    }

    /// Sensor failures latch the conservative floor and prohibit later raises.
    #[inline(never)]
    pub fn tick<R: RegisterIo, D: FnMut(u32)>(
        &mut self,
        regs: &mut R,
        mut delay_us: D,
    ) -> Result<Option<(u32, u32)>, StockP0Error> {
        let raw = match stock_read(regs, THERM_TEMP_C) {
            Ok(v) => v,
            Err(_) => {
                self.sensor_latched = true;
                self.force_backoff(regs, 160, &mut delay_us)?;
                return Err(StockP0Error::SensorFailed);
            }
        };
        let temp = raw & 0x1ff;
        let next_tier = match self.tier {
            ThermalTier::Full if temp >= TEMP_HOT_ENTER_C => ThermalTier::Hot,
            ThermalTier::Full if temp >= TEMP_WARM_ENTER_C => ThermalTier::Warm,
            ThermalTier::Warm if temp >= TEMP_HOT_ENTER_C => ThermalTier::Hot,
            ThermalTier::Warm if temp <= TEMP_WARM_EXIT_C => ThermalTier::Full,
            ThermalTier::Hot if temp <= TEMP_WARM_EXIT_C => ThermalTier::Full,
            ThermalTier::Hot if temp <= TEMP_HOT_EXIT_C => ThermalTier::Warm,
            x => x,
        };
        let cap = if self.sensor_latched {
            160
        } else {
            self.initial_max_gpc
        };
        let next = match next_tier {
            ThermalTier::Full => cap,
            ThermalTier::Warm => cap.min(WARM_GPC_NDIV),
            ThermalTier::Hot => cap.min(HOT_GPC_NDIV),
        };
        if next == self.cur_gpc {
            self.tier = next_tier;
            return Ok(None);
        }
        if self.set_gpc(regs, next, &mut delay_us).is_err() {
            self.sensor_latched = true;
            self.initial_max_gpc = self.initial_max_gpc.min(HOT_GPC_NDIV);
            return Err(StockP0Error::Failed {
                rollback: StockP0Rollback::Unsafe,
            });
        }
        self.tier = next_tier;
        Ok(Some((temp, ndiv_to_khz(next))))
    }

    /// Parent ECC/backoff policy can only lower this session; it cannot retune PWM.
    pub fn force_backoff<R: RegisterIo, D: FnMut(u32)>(
        &mut self,
        regs: &mut R,
        cap_gpc: u16,
        delay_us: &mut D,
    ) -> Result<(), StockP0Error> {
        let cap = cap_gpc.min(MAX_SAFE_GPC_NDIV);
        self.initial_max_gpc = self.initial_max_gpc.min(cap);
        if self.cur_gpc > cap {
            self.set_gpc(regs, cap, delay_us)?;
        }
        Ok(())
    }

    #[inline]
    pub const fn cur_gpc_ndiv(&self) -> u16 {
        self.cur_gpc
    }

    #[inline]
    pub const fn max_gpc_ndiv(&self) -> u16 {
        self.initial_max_gpc
    }

    #[inline]
    pub const fn reference_duty(&self) -> u32 {
        self.ref_duty
    }

    #[inline]
    pub const fn control_equivalent_uv(&self) -> u32 {
        300_000 + (self.ref_duty * 1_000_000) / P0_VID_PERIOD
    }

    #[inline]
    pub const fn original_gpc_ndiv(&self) -> u16 {
        ((self.raw_req[3] & NAFLL_NDIV_MASK) >> 4) as u16
    }

    fn set_gpc<R: RegisterIo, D: FnMut(u32)>(
        &mut self,
        regs: &mut R,
        target: u16,
        delay_us: &mut D,
    ) -> Result<(), StockP0Error> {
        let cur = stock_locked_req(regs, NAFLL_GPC)?;
        let raw = (cur & !(NAFLL_NDIV_MASK | NAFLL_SW_OVERRIDE_NDIV))
            | ((target as u32) << 4)
            | NAFLL_SW_OVERRIDE_NDIV;
        stock_ramp_one(regs, NAFLL_GPC, raw, delay_us)?;
        self.cur_gpc = target;
        Ok(())
    }

    /// Clocks and LDIV are restored and verified before PWM is permitted to fall.
    #[inline(never)]
    pub fn restore<R: RegisterIo, D: FnMut(u32)>(
        &self,
        regs: &mut R,
        delay_us: &mut D,
    ) -> Result<(), StockP0Error> {
        self.safe_restore_clocks(regs, delay_us)?;
        // Firmware remains responsible for voltage restoration, and must only
        // lower it after this successful clock/LDIV restore result.
        if self.firmware_voltage {
            return Ok(());
        }
        stock_pwm_to(regs, self.raw_pwm1 & 0x0fff, delay_us)?;
        // The duty reached its saved value by bounded steps; restore remaining
        // raw control bits exactly only after the clock rollback is verified.
        stock_write(regs, VID0_PWM_1, self.raw_pwm1)?;
        if stock_read(regs, VID0_PWM_0)? != self.raw_pwm0
            || stock_read(regs, VID0_PWM_1)? != self.raw_pwm1
        {
            return Err(StockP0Error::PwmReadbackMismatch);
        }
        delay_us(VR_SETTLE_US);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nv_rs_abi::NvStatus;
    extern crate std;
    use std::collections::BTreeMap;

    struct MockGv100 {
        regs: BTreeMap<u32, u32>,
    }

    impl MockGv100 {
        fn new(boot0: u32) -> Self {
            let mut regs = BTreeMap::new();
            regs.insert(PMC_BOOT_0, boot0);
            regs.insert(VID0_PWM_0, 0x0000_0360);
            regs.insert(VID0_PWM_1, 0x0000_0000);
            regs.insert(THERM_TEMP_C, 38);
            regs.insert(LDIV_0, 0x8710_0001);
            regs.insert(LDIV_1, 0x8710_0001);
            for &base in &NAFLLS {
                regs.insert(base + NAFLL_OFF_CTRL, 0x0001_0001);
                regs.insert(base + NAFLL_OFF_DEBUG2, 0x0000_4a20);
                regs.insert(base + NAFLL_OFF_SW_FREQ_REQ, 0x3020_04ac);
            }
            Self { regs }
        }
    }

    impl RegisterIo for MockGv100 {
        fn read32(&mut self, offset: u32) -> Result<u32, NvStatus> {
            Ok(*self.regs.get(&offset).unwrap_or(&0))
        }
        fn write32(&mut self, offset: u32, value: u32) -> Result<(), NvStatus> {
            let stored = if offset == VID0_PWM_1 {
                value & !VID_PWM_TRIGGER
            } else {
                value
            };
            self.regs.insert(offset, stored);
            Ok(())
        }
    }

    #[test]
    fn gv100_p0_boost_thermal_guard_and_restore() {
        let mut gpu = MockGv100::new(BOOT0_GV100);
        let st = boost_gv100_p0(&mut gpu, DEFAULT_P0_GPC_NDIV, |_| {});
        let mut saved = match st {
            P0BoostStatus::Boosted {
                saved,
                gpc_from_khz,
                gpc_to_khz,
                xbar_to_khz,
            } => {
                assert_eq!(gpc_from_khz, 555_000);
                assert_eq!(gpc_to_khz, 1_425_000);
                assert_eq!(xbar_to_khz, 1_380_000);
                saved
            }
            other => panic!("unexpected: {:?}", other),
        };
        assert_eq!(rd(&mut gpu, VID0_PWM_0), P0_VID_PERIOD);
        assert_eq!(rd(&mut gpu, VID0_PWM_1), vid_duty_for_ndiv(190));
        assert_eq!(
            (rd(&mut gpu, NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ) >> 4) & 0x1ff,
            190
        );
        assert_eq!(
            (rd(&mut gpu, NAFLL_XBAR + NAFLL_OFF_SW_FREQ_REQ) >> 4) & 0x1ff,
            184
        );

        // Cool (40 C): no change
        assert_eq!(thermal_tick_gv100_p0(&mut gpu, &mut saved, |_| {}), None);
        // Warm (76 C): step down to 1350 MHz
        gpu.regs.insert(THERM_TEMP_C, 76);
        assert_eq!(
            thermal_tick_gv100_p0(&mut gpu, &mut saved, |_| {}),
            Some((76, 1_350_000))
        );
        assert_eq!(
            (rd(&mut gpu, NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ) >> 4) & 0x1ff,
            180
        );
        // Hot (82 C): step down to 1200 MHz
        gpu.regs.insert(THERM_TEMP_C, 82);
        assert_eq!(
            thermal_tick_gv100_p0(&mut gpu, &mut saved, |_| {}),
            Some((82, 1_200_000))
        );
        assert_eq!(
            (rd(&mut gpu, NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ) >> 4) & 0x1ff,
            160
        );
        // Cooldown (68 C): recover back to 1425 MHz
        gpu.regs.insert(THERM_TEMP_C, 68);
        assert_eq!(
            thermal_tick_gv100_p0(&mut gpu, &mut saved, |_| {}),
            Some((68, 1_425_000))
        );
        assert_eq!(
            (rd(&mut gpu, NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ) >> 4) & 0x1ff,
            190
        );

        restore_gv100_p0(&mut gpu, saved, |_| {});
        assert_eq!(rd(&mut gpu, VID0_PWM_0), 0x0000_0360);
        assert_eq!(rd(&mut gpu, VID0_PWM_1), 0x0000_0000);
        assert_eq!(
            (rd(&mut gpu, NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ) >> 4) & 0x1ff,
            74
        );
    }

    #[test]
    fn non_gv100_and_disabled_are_untouched() {
        let mut other = MockGv100::new(0x1620_00a1);
        assert_eq!(
            boost_gv100_p0(&mut other, DEFAULT_P0_GPC_NDIV, |_| {}),
            P0BoostStatus::NotGv100(0x1620_00a1)
        );
        let mut gv = MockGv100::new(BOOT0_GV100);
        assert_eq!(boost_gv100_p0(&mut gv, 0, |_| {}), P0BoostStatus::Disabled);
        assert_eq!(
            boost_gv100_p0(&mut gv, 250, |_| {}),
            P0BoostStatus::InvalidTarget(250)
        );
    }

    struct StockMock {
        regs: BTreeMap<u32, u32>,
        writes: std::vec::Vec<(u32, u32)>,
        never_clear: bool,
        mismatch_pwm: bool,
        drift_pwm0: bool,
        bad_pwm0_write: bool,
        fail_temp: bool,
        fail_write: Option<u32>,
    }
    impl StockMock {
        fn new(duty: u32) -> Self {
            let mut regs = BTreeMap::new();
            regs.insert(PMC_BOOT_0, BOOT0_GV100);
            regs.insert(VID0_PWM_0, P0_VID_PERIOD);
            regs.insert(VID0_PWM_1, 0x5500_0000 | duty);
            regs.insert(LDIV_0, 0x8710_0001);
            regs.insert(LDIV_1, 0x8710_0001);
            regs.insert(THERM_TEMP_C, 38);
            for &base in &NAFLLS {
                regs.insert(base + NAFLL_OFF_CTRL, NAFLL_LOCKED_MASK);
                regs.insert(base + NAFLL_OFF_SW_FREQ_REQ, 0x3020_04ac);
            }
            Self {
                regs,
                writes: std::vec::Vec::new(),
                never_clear: false,
                mismatch_pwm: false,
                drift_pwm0: false,
                bad_pwm0_write: false,
                fail_temp: false,
                fail_write: None,
            }
        }
    }
    impl RegisterIo for StockMock {
        fn read32(&mut self, off: u32) -> Result<u32, NvStatus> {
            if self.fail_temp && off == THERM_TEMP_C {
                return Err(NvStatus(0xffff));
            }
            Ok(*self.regs.get(&off).unwrap_or(&0))
        }
        fn write32(&mut self, off: u32, v: u32) -> Result<(), NvStatus> {
            self.writes.push((off, v));
            if self.fail_write == Some(off) {
                return Err(NvStatus(0xffff));
            }
            let stored = if off == VID0_PWM_1 && self.never_clear {
                v
            } else if off == VID0_PWM_1 && self.mismatch_pwm {
                (v & !VID_PWM_TRIGGER & !0x0fff) | 1
            } else if off == VID0_PWM_1 {
                v & !VID_PWM_TRIGGER
            } else {
                v
            };
            self.regs.insert(off, stored);
            if off == VID0_PWM_0 && self.bad_pwm0_write {
                self.regs.insert(VID0_PWM_0, P0_VID_PERIOD + 1);
            }
            if off == VID0_PWM_1 && self.drift_pwm0 {
                self.regs.insert(VID0_PWM_0, P0_VID_PERIOD + 1);
            }
            Ok(())
        }
    }

    #[test]
    fn stock_session_ramps_per_reference_and_restores_raw_controls() {
        let mut gpu = StockMock::new(80);
        let raw_req = 0x3020_04ac;
        let raw_pwm = 0x5500_0050;
        let mut s = StockP0Session::begin(&mut gpu, (160 << 16) | 92, 204, |_| {}).unwrap();
        assert_eq!(s.reference_duty(), 92);
        assert_eq!(s.max_gpc_ndiv(), 204);
        assert_eq!(s.control_equivalent_uv(), 875_000);
        let duties: std::vec::Vec<u32> = gpu
            .writes
            .iter()
            .filter(|(o, _)| *o == VID0_PWM_1)
            .map(|(_, v)| v & 0x0fff)
            .collect();
        assert!(duties.windows(2).all(|p| p[1] - p[0] <= STOCK_PWM_STEP));
        gpu.writes.clear();
        gpu.regs.insert(THERM_TEMP_C, 82);
        s.tick(&mut gpu, |_| {}).unwrap();
        assert!(!gpu
            .writes
            .iter()
            .any(|(o, _)| *o == VID0_PWM_0 || *o == VID0_PWM_1));
        s.restore(&mut gpu, &mut |_| {}).unwrap();
        assert_eq!(gpu.regs[&(NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ)], raw_req);
        assert_eq!(gpu.regs[&VID0_PWM_1], raw_pwm);
    }

    #[test]
    fn stock_session_rejects_pwm_failure_before_clock_raise() {
        let mut gpu = StockMock::new(80);
        gpu.never_clear = true;
        assert_eq!(
            StockP0Session::begin(&mut gpu, (160 << 16) | 88, 204, |_| {}),
            Err(StockP0Error::Failed {
                rollback: StockP0Rollback::Unsafe
            })
        );
        assert_eq!(
            gpu.writes.len(),
            2,
            "in-flight PWM receives no rollback write"
        );
        assert_eq!(gpu.writes[0].0, VID0_PWM_0);
        assert_eq!(gpu.writes[1].0, VID0_PWM_1);
        assert_eq!(
            (gpu.regs[&(NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ)] & NAFLL_NDIV_MASK) >> 4,
            74
        );
        let mut mismatch = StockMock::new(80);
        mismatch.mismatch_pwm = true;
        assert!(matches!(
            StockP0Session::begin(&mut mismatch, (160 << 16) | 88, 204, |_| {}),
            Err(StockP0Error::Failed { .. })
        ));
    }

    #[test]
    fn stock_session_pwm0_drift_is_unsafe_without_followup_commands() {
        let mut gpu = StockMock::new(80);
        gpu.drift_pwm0 = true;
        assert_eq!(
            StockP0Session::begin(&mut gpu, (160 << 16) | 88, 204, |_| {}),
            Err(StockP0Error::Failed {
                rollback: StockP0Rollback::Unsafe
            })
        );
        assert_eq!(gpu.writes.len(), 2);
        assert_eq!(gpu.writes[0].0, VID0_PWM_0);
        assert_eq!(gpu.writes[1].0, VID0_PWM_1);
    }

    #[test]
    fn stock_session_period_write_readback_failure_stops_before_duty_trigger() {
        let mut gpu = StockMock::new(80);
        gpu.bad_pwm0_write = true;
        assert_eq!(
            StockP0Session::begin(&mut gpu, (160 << 16) | 88, 204, |_| {}),
            Err(StockP0Error::Failed {
                rollback: StockP0Rollback::Unsafe
            })
        );
        assert_eq!(gpu.writes.len(), 1);
        assert_eq!(gpu.writes[0].0, VID0_PWM_0);
    }

    #[test]
    fn firmware_voltage_mode_never_writes_pwm_on_success_tick_or_restore() {
        let mut gpu = StockMock::new(88);
        let mut s = StockP0Session::begin_firmware_voltage(&mut gpu, (160 << 16) | 88, 204, |_| {})
            .unwrap();
        assert!(!gpu
            .writes
            .iter()
            .any(|(off, _)| *off == VID0_PWM_0 || *off == VID0_PWM_1));
        gpu.writes.clear();
        gpu.regs.insert(THERM_TEMP_C, 82);
        s.tick(&mut gpu, |_| {}).unwrap();
        assert!(!gpu
            .writes
            .iter()
            .any(|(off, _)| *off == VID0_PWM_0 || *off == VID0_PWM_1));
        gpu.writes.clear();
        s.restore(&mut gpu, &mut |_| {}).unwrap();
        assert!(!gpu
            .writes
            .iter()
            .any(|(off, _)| *off == VID0_PWM_0 || *off == VID0_PWM_1));
    }

    #[test]
    fn firmware_voltage_mode_rejects_mismatch_and_never_touches_pwm_on_failure() {
        let mut mismatch = StockMock::new(80);
        assert_eq!(
            StockP0Session::begin_firmware_voltage(&mut mismatch, (160 << 16) | 88, 204, |_| {}),
            Err(StockP0Error::InvalidReference)
        );
        assert!(mismatch.writes.is_empty());
        let mut rollback = StockMock::new(88);
        rollback.fail_write = Some(LDIV_0);
        assert!(matches!(
            StockP0Session::begin_firmware_voltage(&mut rollback, (160 << 16) | 88, 204, |_| {}),
            Err(StockP0Error::Failed { .. })
        ));
        assert!(!rollback
            .writes
            .iter()
            .any(|(off, _)| *off == VID0_PWM_0 || *off == VID0_PWM_1));
    }

    #[test]
    fn stock_session_sensor_fault_latches_conservative_gpc_floor() {
        let mut gpu = StockMock::new(80);
        let mut s = StockP0Session::begin(&mut gpu, (160 << 16) | 88, 204, |_| {}).unwrap();
        gpu.fail_temp = true;
        assert_eq!(s.tick(&mut gpu, |_| {}), Err(StockP0Error::SensorFailed));
        assert_eq!(s.max_gpc_ndiv(), 160);
        assert_eq!(s.cur_gpc_ndiv(), 160);
    }

    #[test]
    fn stock_session_boot_override_clear_uses_bounded_active_intermediate_steps() {
        let mut gpu = StockMock::new(80);
        for &base in &NAFLLS {
            *gpu.regs.get_mut(&(base + NAFLL_OFF_SW_FREQ_REQ)).unwrap() &= !NAFLL_SW_OVERRIDE_NDIV;
        }
        StockP0Session::begin(&mut gpu, (160 << 16) | 88, 204, |_| {}).unwrap();
        for &base in &NAFLLS {
            let mut previous = 74u16;
            for (_, raw) in gpu
                .writes
                .iter()
                .filter(|(off, _)| *off == base + NAFLL_OFF_SW_FREQ_REQ)
            {
                let ndiv = ((raw & NAFLL_NDIV_MASK) >> 4) as u16;
                assert_eq!(raw & NAFLL_SW_OVERRIDE_NDIV, NAFLL_SW_OVERRIDE_NDIV);
                assert!(ndiv.abs_diff(previous) <= RAMP_STEP_NDIV);
                previous = ndiv;
            }
        }
    }

    #[test]
    fn stock_restore_never_lowers_pwm_when_ldiv_rollback_is_unverified() {
        let mut gpu = StockMock::new(80);
        let s = StockP0Session::begin(&mut gpu, (160 << 16) | 88, 204, |_| {}).unwrap();
        gpu.writes.clear();
        gpu.fail_write = Some(LDIV_0);
        assert_eq!(
            s.restore(&mut gpu, &mut |_| {}),
            Err(StockP0Error::Write(LDIV_0))
        );
        assert!(!gpu.writes.iter().any(|(off, _)| *off == VID0_PWM_1));
    }
}
