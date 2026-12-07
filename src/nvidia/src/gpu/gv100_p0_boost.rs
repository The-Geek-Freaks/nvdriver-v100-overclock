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
/// Highest GPC NDIV applied while the LOGIC rail is still at its VBIOS boot voltage.
/// This cap is nvdriver policy (all-silicon-bin stability without PMU VOLT scaling),
/// not a stock 580.178.04 value.
pub const BOOT_VOLT_MAX_GPC_NDIV: u16 = 172; // 1290.0 MHz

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

/// Applies the boot-voltage GPC cap to a requested P0 GPC NDIV.
///
/// Returns `(effective_ndiv, was_clamped)`. A request above
/// [`BOOT_VOLT_MAX_GPC_NDIV`] is honoured only when the LOGIC rail was raised
/// (`volt_raised`); otherwise it is lowered to the cap and `was_clamped` is set so the
/// caller can tell the operator (#367). `0` (leave the boot clock) passes through.
#[inline]
pub const fn clamp_p0_gpc_ndiv_for_volt(requested: u16, volt_raised: bool) -> (u16, bool) {
    if requested > BOOT_VOLT_MAX_GPC_NDIV && !volt_raised {
        (BOOT_VOLT_MAX_GPC_NDIV, true)
    } else {
        (requested, false)
    }
}

/// Outcome of one [`P0GpcClampNotice::retune`] pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct P0GpcRetune {
    /// NDIV the request maps to after the boot-voltage cap.
    pub target: u16,
    /// NDIV in effect after this pass (unchanged when no write ran or the write failed).
    pub applied: u16,
    /// The clock write ran and succeeded.
    pub retuned: bool,
    /// The cap lowered the request, the capped clock is in effect, and this request has
    /// not been reported yet: log it now.
    pub report_clamp: bool,
}

impl P0GpcRetune {
    /// NDIV to name as "applied" in the capped-request notice.
    ///
    /// After a successful write that is the NDIV just written. When the write was
    /// skipped, the thermal guard, idle governor or power cap may have lowered the clock
    /// below the retune target without changing the retune baseline, so the notice
    /// names the live clock (`live_ndiv`, `SavedP0State::cur_gpc_ndiv`) instead. The
    /// live value is for the report only; it never feeds the write decision, which
    /// would raise the clock back to the cap during a hot tick.
    #[inline]
    pub const fn notice_ndiv(&self, live_ndiv: Option<u16>) -> u16 {
        if self.retuned {
            return self.applied;
        }
        match live_ndiv {
            Some(live) => live,
            None => self.applied,
        }
    }
}

/// Decides, for the bring-up path and for the governor tick (which re-reads the sysfs
/// parameter every pass), whether the GPC clock must be rewritten and whether a capped
/// request should be reported (#367).
///
/// A capped request is reported only once the capped clock is really in effect: either
/// this pass wrote it successfully, or an earlier boost is active and already sits at
/// the cap. A failed write is never reported as applied and is not remembered, so the
/// retry that succeeds reports it. Each capped request is reported once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct P0GpcClampNotice {
    /// Last capped request already reported; `0` = none.
    reported: u16,
}

impl P0GpcClampNotice {
    pub const fn new() -> Self {
        Self { reported: 0 }
    }

    /// `applied` is the NDIV currently in effect (`0` before the first boost) and
    /// `boost_active` says whether an earlier boost took effect on this GPU. `write`
    /// performs the clock change to the given NDIV and returns whether it succeeded; it
    /// is called only when the target is non-zero and differs from `applied`.
    pub fn retune<F: FnOnce(u16) -> bool>(
        &mut self,
        requested: u16,
        volt_raised: bool,
        applied: u16,
        boost_active: bool,
        write: F,
    ) -> P0GpcRetune {
        let (target, clamped) = clamp_p0_gpc_ndiv_for_volt(requested, volt_raised);
        let retuned = target != applied && target > 0 && write(target);
        let applied = if retuned { target } else { applied };
        if !clamped {
            self.reported = 0;
        }
        let in_effect = applied == target && (retuned || boost_active);
        let report_clamp = clamped && in_effect && self.reported != requested;
        if report_clamp {
            self.reported = requested;
        }
        P0GpcRetune {
            target,
            applied,
            retuned,
            report_clamp,
        }
    }
}

impl Default for P0GpcClampNotice {
    fn default() -> Self {
        Self::new()
    }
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
const VID_DUTY_UNKNOWN: u32 = u32::MAX;

#[derive(Clone, Copy, PartialEq, Eq)]
enum VidWriteResult {
    Applied,
    PreWriteFailed,
    PostWriteAmbiguous,
}

fn write_vid_pwm<R: RegisterIo, D: FnMut(u32)>(
    regs: &mut R,
    period: u32,
    duty: u32,
    delay_us: &mut D,
) -> VidWriteResult {
    let cur0 = rd(regs, VID0_PWM_0);
    let cur1 = rd(regs, VID0_PWM_1);
    if is_bus_error(cur0) || is_bus_error(cur1) {
        return VidWriteResult::PreWriteFailed;
    }
    let new0 = (cur0 & 0xffff_f000) | (period & 0x0fff);
    let new1 = (cur1 & 0xffff_f000) | (duty & 0x0fff) | VID_PWM_TRIGGER;
    wr(regs, VID0_PWM_0, new0);
    wr(regs, VID0_PWM_1, new1);
    let mut polls = 0u32;
    while polls < VID_POLL_LIMIT {
        let v = rd(regs, VID0_PWM_1);
        if is_bus_error(v) {
            return VidWriteResult::PostWriteAmbiguous;
        }
        if (v & VID_PWM_TRIGGER) == 0 {
            return VidWriteResult::Applied;
        }
        delay_us(10);
        polls += 1;
    }
    VidWriteResult::PostWriteAmbiguous
}

fn write_nafll_ndiv<R: RegisterIo>(regs: &mut R, base: u32, ndiv: u16) -> bool {
    let cur = rd(regs, base + NAFLL_OFF_SW_FREQ_REQ);
    if is_bus_error(cur) {
        return false;
    }
    let next = (cur & !(NAFLL_NDIV_MASK | NAFLL_SW_OVERRIDE_NDIV))
        | (((ndiv as u32) & 0x1ff) << 4)
        | NAFLL_SW_OVERRIDE_NDIV;
    wr(regs, base + NAFLL_OFF_SW_FREQ_REQ, next);
    true
}

fn ramp_naflls<R: RegisterIo, D: FnMut(u32)>(
    regs: &mut R,
    from: [u16; 4],
    to: [u16; 4],
    delay_us: &mut D,
) -> bool {
    let mut cur = from;
    loop {
        let mut any_moved = false;
        let mut i = 0usize;
        while i < 4 {
            if cur[i] < to[i] {
                let next = cur[i].saturating_add(RAMP_STEP_NDIV).min(to[i]);
                if !write_nafll_ndiv(regs, NAFLLS[i], next) {
                    return false;
                }
                cur[i] = next;
                any_moved = true;
            } else if cur[i] > to[i] {
                let next = cur[i].saturating_sub(RAMP_STEP_NDIV).max(to[i]);
                if !write_nafll_ndiv(regs, NAFLLS[i], next) {
                    return false;
                }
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
    true
}

fn ramp_single_gpc<R: RegisterIo, D: FnMut(u32)>(
    regs: &mut R,
    from: u16,
    to: u16,
    delay_us: &mut D,
) -> (u16, bool) {
    let mut cur = from;
    while cur != to {
        let next = if cur < to {
            cur.saturating_add(RAMP_STEP_NDIV).min(to)
        } else {
            cur.saturating_sub(RAMP_STEP_NDIV).max(to)
        };
        if !write_nafll_ndiv(regs, NAFLL_GPC, next) {
            return (cur, false);
        }
        cur = next;
        delay_us(RAMP_DELAY_US);
    }
    (cur, true)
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

    let vid_pwm0 = rd(regs, VID0_PWM_0);
    let vid_pwm1 = rd(regs, VID0_PWM_1);
    let ldiv0 = rd(regs, LDIV_0);
    let ldiv1 = rd(regs, LDIV_1);
    if is_bus_error(vid_pwm0) {
        return P0BoostStatus::NafllNotReady(VID0_PWM_0);
    }
    if is_bus_error(vid_pwm1) {
        return P0BoostStatus::NafllNotReady(VID0_PWM_1);
    }
    if is_bus_error(ldiv0) {
        return P0BoostStatus::NafllNotReady(LDIV_0);
    }
    if is_bus_error(ldiv1) {
        return P0BoostStatus::NafllNotReady(LDIV_1);
    }

    let duty = vid_duty_for_ndiv(target_gpc_ndiv);
    let saved = SavedP0State {
        vid_pwm0,
        vid_pwm1,
        ldiv0,
        ldiv1,
        orig_ndiv,
        max_gpc_ndiv: target_gpc_ndiv,
        cur_gpc_ndiv: target_gpc_ndiv,
        cur_vid_duty: duty,
        tier: ThermalTier::Full,
    };

    // Step 1: Raise core voltage rail FIRST and wait for VR settling.
    match write_vid_pwm(regs, P0_VID_PERIOD, duty, &mut delay_us) {
        VidWriteResult::Applied => {}
        VidWriteResult::PreWriteFailed => return P0BoostStatus::NafllNotReady(VID0_PWM_1),
        VidWriteResult::PostWriteAmbiguous => {
            // Best-effort rollback of VID0_PWM if the trigger poll timed out after writes.
            let _ = write_vid_pwm(regs, vid_pwm0, vid_pwm1, &mut delay_us);
            return P0BoostStatus::NafllNotReady(VID0_PWM_1);
        }
    }
    delay_us(VR_SETTLE_US);

    // Step 2: Set derived SYS/HUB LDIV to div-2.0 before raising fabric clocks.
    wr(regs, LDIV_0, P0_LDIV_VAL);
    wr(regs, LDIV_1, P0_LDIV_VAL);

    // Step 3: Smoothly ramp XBAR, NVD, SYS, and GPC NAFLLs to P0 targets.
    let targets = [P0_XBAR_NDIV, P0_NVD_NDIV, P0_SYS_NDIV, target_gpc_ndiv];
    if !ramp_naflls(regs, orig_ndiv, targets, &mut delay_us) {
        restore_gv100_p0(regs, saved, &mut delay_us);
        return P0BoostStatus::NafllNotReady(NAFLL_GPC);
    }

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
    let next_ndiv = match next_tier {
        ThermalTier::Full => state.max_gpc_ndiv,
        ThermalTier::Warm => state.max_gpc_ndiv.min(WARM_GPC_NDIV),
        ThermalTier::Hot => state.max_gpc_ndiv.min(HOT_GPC_NDIV),
    };
    let next_duty = vid_duty_for_ndiv(next_ndiv);
    let volt_synced = state.cur_vid_duty != VID_DUTY_UNKNOWN && state.cur_vid_duty == next_duty;
    if next_tier == state.tier && state.cur_gpc_ndiv == next_ndiv && volt_synced {
        return None;
    }
    if next_ndiv > state.cur_gpc_ndiv {
        // Raising clock: raise voltage FIRST (and always reprogram when voltage is unknown),
        // wait VR settle, then ramp clock UP.
        if !volt_synced {
            match write_vid_pwm(regs, P0_VID_PERIOD, next_duty, &mut delay_us) {
                VidWriteResult::Applied => {
                    delay_us(VR_SETTLE_US);
                    state.cur_vid_duty = next_duty;
                }
                VidWriteResult::PreWriteFailed => return None,
                VidWriteResult::PostWriteAmbiguous => {
                    state.cur_vid_duty = VID_DUTY_UNKNOWN;
                    return None;
                }
            }
        }
        let (reached, ok) = ramp_single_gpc(regs, state.cur_gpc_ndiv, next_ndiv, &mut delay_us);
        state.cur_gpc_ndiv = reached;
        if !ok {
            return None;
        }
    } else if next_ndiv < state.cur_gpc_ndiv {
        // Lowering clock: ramp clock DOWN first; only lower voltage once the
        // clock ramp completed cleanly so GPC is never undervolted.
        let (reached, ok) = ramp_single_gpc(regs, state.cur_gpc_ndiv, next_ndiv, &mut delay_us);
        state.cur_gpc_ndiv = reached;
        if !ok {
            return None;
        }
        if !volt_synced {
            match write_vid_pwm(regs, P0_VID_PERIOD, next_duty, &mut delay_us) {
                VidWriteResult::Applied => {
                    delay_us(VR_SETTLE_US);
                    state.cur_vid_duty = next_duty;
                }
                VidWriteResult::PreWriteFailed => {}
                VidWriteResult::PostWriteAmbiguous => {
                    state.cur_vid_duty = VID_DUTY_UNKNOWN;
                }
            }
        }
    } else if !volt_synced {
        // Clock already matches target NDIV, but a previous voltage write failed or
        // became ambiguous: reconcile VID PWM on this tick without changing clocks.
        match write_vid_pwm(regs, P0_VID_PERIOD, next_duty, &mut delay_us) {
            VidWriteResult::Applied => {
                delay_us(VR_SETTLE_US);
                state.cur_vid_duty = next_duty;
            }
            VidWriteResult::PreWriteFailed => {}
            VidWriteResult::PostWriteAmbiguous => {
                state.cur_vid_duty = VID_DUTY_UNKNOWN;
            }
        }
        if next_tier == state.tier {
            return None;
        }
    }
    state.tier = next_tier;
    Some((temp_c, ndiv_to_khz(next_ndiv)))
}

/// Restores GV100 NAFLL clocks FIRST, then derived LDIVs, then boot core voltage.
///
/// If reading one NAFLL domain hits a transient bus error, defers ramping that domain until
/// a healthy register read supplies its real current NDIV (never assuming a stale boosted
/// NDIV that could raise clocks above an idle-governed voltage); core VID voltage is lowered
/// only once every NAFLL domain is confirmed restored to `saved.orig_ndiv`.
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
    let mut cur_known = [false; 4];
    let mut i = 0usize;
    while i < 4 {
        let req = rd(regs, NAFLLS[i] + NAFLL_OFF_SW_FREQ_REQ);
        if !is_bus_error(req) {
            cur[i] = ((req >> 4) & 0x1ff) as u16;
            cur_known[i] = true;
        }
        i += 1;
    }

    // Lower clocks FIRST before lowering voltage; continue ramping readable
    // domains even if one NAFLL domain hits a bus error so partial clock/LDIV
    // teardown still completes while keeping the voltage-drop guard intact.
    let mut failed = [false; 4];
    loop {
        let mut any_moved = false;
        let mut idx = 0usize;
        while idx < 4 {
            if failed[idx] {
                idx += 1;
                continue;
            }
            if !cur_known[idx] {
                let req = rd(regs, NAFLLS[idx] + NAFLL_OFF_SW_FREQ_REQ);
                if is_bus_error(req) {
                    failed[idx] = true;
                    idx += 1;
                    continue;
                }
                cur[idx] = ((req >> 4) & 0x1ff) as u16;
                cur_known[idx] = true;
            }
            if cur[idx] != saved.orig_ndiv[idx] {
                let next = if cur[idx] < saved.orig_ndiv[idx] {
                    cur[idx]
                        .saturating_add(RAMP_STEP_NDIV)
                        .min(saved.orig_ndiv[idx])
                } else {
                    cur[idx]
                        .saturating_sub(RAMP_STEP_NDIV)
                        .max(saved.orig_ndiv[idx])
                };
                if !write_nafll_ndiv(regs, NAFLLS[idx], next) {
                    failed[idx] = true;
                } else {
                    cur[idx] = next;
                    any_moved = true;
                }
            }
            idx += 1;
        }
        if !any_moved {
            break;
        }
        delay_us(RAMP_DELAY_US);
    }

    if !is_bus_error(saved.ldiv0) {
        wr(regs, LDIV_0, saved.ldiv0);
    }
    if !is_bus_error(saved.ldiv1) {
        wr(regs, LDIV_1, saved.ldiv1);
    }
    if !failed[0]
        && !failed[1]
        && !failed[2]
        && !failed[3]
        && write_vid_pwm(regs, saved.vid_pwm0, saved.vid_pwm1, &mut delay_us)
            == VidWriteResult::Applied
    {
        delay_us(VR_SETTLE_US);
    }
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
    fn p0_gpc_request_is_capped_at_boot_voltage_and_reported() {
        // Issue #367: `v100_p0_gpc_ndiv=204` with the LOGIC rail at boot voltage is
        // applied as 172 (1290 MHz); the caller must be told so it can log it.
        assert_eq!(ndiv_to_khz(BOOT_VOLT_MAX_GPC_NDIV), 1_290_000);
        assert_eq!(clamp_p0_gpc_ndiv_for_volt(204, false), (172, true));
        assert_eq!(clamp_p0_gpc_ndiv_for_volt(190, false), (172, true));
        assert_eq!(clamp_p0_gpc_ndiv_for_volt(173, false), (172, true));
        assert_eq!(clamp_p0_gpc_ndiv_for_volt(511, false), (172, true));
        // At or below the cap, and 0 (leave the boot clock), pass through unreported.
        assert_eq!(clamp_p0_gpc_ndiv_for_volt(172, false), (172, false));
        assert_eq!(clamp_p0_gpc_ndiv_for_volt(160, false), (160, false));
        assert_eq!(clamp_p0_gpc_ndiv_for_volt(0, false), (0, false));
        // A raised rail lifts the cap.
        assert_eq!(clamp_p0_gpc_ndiv_for_volt(204, true), (204, false));
        assert_eq!(clamp_p0_gpc_ndiv_for_volt(190, true), (190, false));
    }

    fn never_write(_: u16) -> bool {
        panic!("no clock write expected");
    }

    #[test]
    fn p0_gpc_initial_capped_boost_is_reported_once_and_ticks_do_not_repeat_it() {
        let mut notice = P0GpcClampNotice::new();
        // Bring-up: nothing applied yet, request 204 at boot voltage, boost succeeds.
        let mut wrote = 0u16;
        let step = notice.retune(204, false, 0, false, |ndiv| {
            wrote = ndiv;
            true
        });
        assert_eq!(wrote, 172);
        assert_eq!(
            step,
            P0GpcRetune {
                target: 172,
                applied: 172,
                retuned: true,
                report_clamp: true
            }
        );
        // Governor ticks re-reading the same request: no write, no second report.
        for _ in 0..3 {
            let step = notice.retune(204, false, 172, true, never_write);
            assert_eq!(
                step,
                P0GpcRetune {
                    target: 172,
                    applied: 172,
                    retuned: false,
                    report_clamp: false
                }
            );
        }
        // A different capped request maps to the clock already applied: no write, one
        // report for the new request, then quiet again.
        assert!(
            notice
                .retune(190, false, 172, true, never_write)
                .report_clamp
        );
        assert!(
            !notice
                .retune(190, false, 172, true, never_write)
                .report_clamp
        );
        // An honoured request is not reported and clears the memory.
        let step = notice.retune(160, false, 172, true, |ndiv| ndiv == 160);
        assert_eq!(
            (step.applied, step.retuned, step.report_clamp),
            (160, true, false)
        );
        let step = notice.retune(190, false, 160, true, |ndiv| ndiv == 172);
        assert_eq!(
            (step.applied, step.retuned, step.report_clamp),
            (172, true, true)
        );
    }

    #[test]
    fn p0_gpc_failed_retune_is_not_reported_as_applied() {
        let mut notice = P0GpcClampNotice::new();
        // Boost active at an honoured 160 (1200 MHz).
        let step = notice.retune(160, false, 0, false, |_| true);
        assert_eq!((step.applied, step.report_clamp), (160, false));
        // sysfs write of 204: capped to 172, but the clock write fails
        // (`P0BoostStatus::NafllNotReady`). 160 stays applied; nothing may claim 172.
        let step = notice.retune(204, false, 160, true, |_| false);
        assert_eq!(
            step,
            P0GpcRetune {
                target: 172,
                applied: 160,
                retuned: false,
                report_clamp: false
            }
        );
        // The next tick retries; once the write succeeds the cap is reported, once.
        let step = notice.retune(204, false, 160, true, |_| true);
        assert_eq!(
            (step.applied, step.retuned, step.report_clamp),
            (172, true, true)
        );
        assert!(
            !notice
                .retune(204, false, 172, true, never_write)
                .report_clamp
        );
    }

    #[test]
    fn p0_gpc_skipped_retune_notice_names_the_live_clock() {
        let mut notice = P0GpcClampNotice::new();
        // Request 190 at boot voltage: boosted to the cap and reported.
        let step = notice.retune(190, false, 0, false, |ndiv| ndiv == 172);
        assert!(step.report_clamp);
        // A successful write names what was written, whatever the stale live value is.
        assert_eq!(step.notice_ndiv(None), 172);
        assert_eq!(step.notice_ndiv(Some(74)), 172);
        // A hot thermal tick lowers the hardware clock to HOT_GPC_NDIV (160); only the
        // live state changes, the retune baseline stays 172. The request then becomes 204.
        let step = notice.retune(204, false, 172, true, never_write);
        // The write decision still uses the retune target: no write back up to the cap.
        assert_eq!(
            step,
            P0GpcRetune {
                target: 172,
                applied: 172,
                retuned: false,
                report_clamp: true
            }
        );
        // The notice must name the clock that is in effect, 160, not the baseline 172.
        assert_eq!(step.notice_ndiv(Some(HOT_GPC_NDIV)), 160);
        // With the live clock at the cap, or no live state, it names the baseline.
        assert_eq!(step.notice_ndiv(Some(172)), 172);
        assert_eq!(step.notice_ndiv(None), 172);
    }

    #[test]
    fn p0_gpc_skipped_retune_notice_names_the_idle_clock() {
        use crate::gpu::pmu_pmgr::{IdlePstateGovernor, IdlePstateMode};
        // Same sequence as the governor tick in kernel/pmu_bringup.rs: retune, then the
        // idle governor writing through boost_gv100_p0 and updating the live state.
        let mut gpu = MockGv100::new(BOOT0_GV100);
        let mut notice = P0GpcClampNotice::new();
        let mut p0_restore = None;
        let step = notice.retune(190, false, 0, false, |ndiv| {
            match boost_gv100_p0(&mut gpu, ndiv, |_| {}) {
                P0BoostStatus::Boosted { saved, .. } => {
                    p0_restore = Some(saved);
                    true
                }
                _ => false,
            }
        });
        assert!(step.report_clamp);
        let applied_gpc_ndiv = step.applied;
        assert_eq!(applied_gpc_ndiv, 172);
        let mut idle_gov = IdlePstateGovernor::new();
        let mut idle_tick =
            |gpu: &mut MockGv100, st: &mut Option<SavedP0State>, util: u32, idle_ndiv: u16| {
                idle_gov.tick_tracking_live_ndiv(
                    true,
                    1,
                    util,
                    false,
                    idle_ndiv,
                    applied_gpc_ndiv,
                    st.as_mut().map(|st| &mut st.cur_gpc_ndiv),
                    |_, ndiv| {
                        matches!(
                            boost_gv100_p0(gpu, ndiv, |_| {}),
                            P0BoostStatus::Boosted { .. }
                        )
                    },
                )
            };
        let live_gpc =
            |gpu: &mut MockGv100| (rd(gpu, NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ) >> 4) & 0x1ff;
        // One idle second: the governor enters LowPower and writes the idle floor.
        assert_eq!(
            idle_tick(&mut gpu, &mut p0_restore, 0, MIN_SAFE_GPC_NDIV),
            Some(IdlePstateMode::LowPower)
        );
        assert_eq!(live_gpc(&mut gpu), u32::from(MIN_SAFE_GPC_NDIV));
        // Request 190 -> 204 while idle: the retune write is skipped (baseline 172), and
        // the notice names the idle clock in effect, not the baseline.
        let step = notice.retune(204, false, applied_gpc_ndiv, true, never_write);
        assert!(step.report_clamp && !step.retuned && step.applied == 172);
        let live = p0_restore.as_ref().map(|st| st.cur_gpc_ndiv);
        assert_eq!(step.notice_ndiv(live), MIN_SAFE_GPC_NDIV);
        // The idle clock changes while already idle: the next notice names the new one.
        assert_eq!(idle_tick(&mut gpu, &mut p0_restore, 0, 80), None);
        assert_eq!(live_gpc(&mut gpu), 80);
        let step = notice.retune(190, false, applied_gpc_ndiv, true, never_write);
        let live = p0_restore.as_ref().map(|st| st.cur_gpc_ndiv);
        assert_eq!(step.notice_ndiv(live), 80);
        // Waking restores the active clock, and the notice follows it.
        assert_eq!(
            idle_tick(&mut gpu, &mut p0_restore, 50, 80),
            Some(IdlePstateMode::Active)
        );
        assert_eq!(live_gpc(&mut gpu), 172);
        let step = notice.retune(204, false, applied_gpc_ndiv, true, never_write);
        let live = p0_restore.as_ref().map(|st| st.cur_gpc_ndiv);
        assert_eq!(step.notice_ndiv(live), 172);
    }

    #[test]
    fn p0_gpc_clamp_is_not_reported_where_no_boost_took_effect() {
        // Bring-up boost failed (not a GV100, or NAFLL not ready).
        let mut notice = P0GpcClampNotice::new();
        let step = notice.retune(204, false, 0, false, |_| false);
        assert_eq!(
            (step.target, step.applied, step.report_clamp),
            (172, 0, false)
        );
        // The tick keeps the pre-existing bookkeeping (`applied` = bring-up target) with
        // no active boost: no write and no report.
        assert!(
            !notice
                .retune(204, false, 172, false, never_write)
                .report_clamp
        );
        // Request 0 (leave the boot clock) never writes and never reports.
        let mut off = P0GpcClampNotice::new();
        let step = off.retune(0, false, 0, false, never_write);
        assert_eq!(
            (step.target, step.retuned, step.report_clamp),
            (0, false, false)
        );
        // With the rail raised nothing is capped.
        let mut raised = P0GpcClampNotice::new();
        let step = raised.retune(204, true, 0, false, |ndiv| ndiv == 204);
        assert_eq!(
            (step.applied, step.retuned, step.report_clamp),
            (204, true, false)
        );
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

    #[test]
    fn bus_error_aborts_vid_pwm_and_boost_without_hanging_or_overclocking() {
        let mut gpu = MockGv100::new(BOOT0_GV100);
        gpu.regs.insert(VID0_PWM_0, u32::MAX);
        assert_eq!(
            boost_gv100_p0(&mut gpu, DEFAULT_P0_GPC_NDIV, |_| {}),
            P0BoostStatus::NafllNotReady(VID0_PWM_0)
        );
        // GPC NAFLL must stay at boot NDIV (74) when voltage rail read failed.
        assert_eq!(
            (rd(&mut gpu, NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ) >> 4) & 0x1ff,
            74
        );

        // If VID0_PWM_1 returns bus error during thermal recovery, do not raise GPC clock.
        let mut gpu2 = MockGv100::new(BOOT0_GV100);
        let P0BoostStatus::Boosted { mut saved, .. } =
            boost_gv100_p0(&mut gpu2, DEFAULT_P0_GPC_NDIV, |_| {})
        else {
            panic!("expected boost");
        };
        gpu2.regs.insert(THERM_TEMP_C, 82);
        assert_eq!(
            thermal_tick_gv100_p0(&mut gpu2, &mut saved, |_| {}),
            Some((82, 1_200_000))
        );
        gpu2.regs.insert(THERM_TEMP_C, 65);
        gpu2.regs.insert(VID0_PWM_1, u32::MAX);
        let mut delays = 0u32;
        assert_eq!(
            thermal_tick_gv100_p0(&mut gpu2, &mut saved, |us| delays += us),
            None
        );
        assert_eq!(delays, 0);
        assert_eq!(saved.cur_gpc_ndiv, HOT_GPC_NDIV);
        assert_eq!(
            (rd(&mut gpu2, NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ) >> 4) & 0x1ff,
            u32::from(HOT_GPC_NDIV)
        );

        // If NAFLL_GPC write fails on bus error during thermal downclock, do NOT lower VID voltage!
        let mut gpu3 = MockGv100::new(BOOT0_GV100);
        let P0BoostStatus::Boosted { mut saved, .. } =
            boost_gv100_p0(&mut gpu3, DEFAULT_P0_GPC_NDIV, |_| {})
        else {
            panic!("expected boost");
        };
        let duty_before = saved.cur_vid_duty;
        let pwm1_before = rd(&mut gpu3, VID0_PWM_1);
        gpu3.regs.insert(THERM_TEMP_C, 82);
        gpu3.regs
            .insert(NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ, 0xbad0_0001);
        assert_eq!(thermal_tick_gv100_p0(&mut gpu3, &mut saved, |_| {}), None);
        assert_eq!(saved.tier, ThermalTier::Full);
        assert_eq!(saved.cur_gpc_ndiv, DEFAULT_P0_GPC_NDIV);
        assert_eq!(saved.cur_vid_duty, duty_before);
        assert_eq!(rd(&mut gpu3, VID0_PWM_1), pwm1_before);

        // Partial Hot->Full upclock progress (e.g. 160 -> 176 before failure) must still
        // be ramped back down to HOT_GPC_NDIV on a subsequent Hot tick.
        let mut gpu4 = MockGv100::new(BOOT0_GV100);
        let P0BoostStatus::Boosted { mut saved, .. } =
            boost_gv100_p0(&mut gpu4, DEFAULT_P0_GPC_NDIV, |_| {})
        else {
            panic!("expected boost");
        };
        saved.tier = ThermalTier::Hot;
        saved.cur_gpc_ndiv = HOT_GPC_NDIV + 16;
        gpu4.regs.insert(
            NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ,
            (u32::from(saved.cur_gpc_ndiv) << 4) | NAFLL_SW_OVERRIDE_NDIV,
        );
        gpu4.regs.insert(THERM_TEMP_C, 82);
        assert_eq!(
            thermal_tick_gv100_p0(&mut gpu4, &mut saved, |_| {}),
            Some((82, ndiv_to_khz(HOT_GPC_NDIV)))
        );
        assert_eq!(saved.cur_gpc_ndiv, HOT_GPC_NDIV);

        // Post-write ambiguous PWM failure during downclock must mark cur_vid_duty unknown
        // so the subsequent upclock reprograms and settles voltage before raising GPC.
        struct PollErrorAfterWrite {
            inner: MockGv100,
            arm_poll_fail: bool,
            saw_write: bool,
            pwm_writes: u32,
        }
        impl RegisterIo for PollErrorAfterWrite {
            fn read32(&mut self, offset: u32) -> Result<u32, NvStatus> {
                if offset == VID0_PWM_1 && self.arm_poll_fail && self.saw_write {
                    self.arm_poll_fail = false;
                    self.saw_write = false;
                    return Ok(u32::MAX);
                }
                self.inner.read32(offset)
            }
            fn write32(&mut self, offset: u32, value: u32) -> Result<(), NvStatus> {
                if offset == VID0_PWM_1 {
                    self.pwm_writes += 1;
                    if self.arm_poll_fail {
                        self.saw_write = true;
                    }
                }
                self.inner.write32(offset, value)
            }
        }
        let mut gpu6 = PollErrorAfterWrite {
            inner: MockGv100::new(BOOT0_GV100),
            arm_poll_fail: false,
            saw_write: false,
            pwm_writes: 0,
        };
        let P0BoostStatus::Boosted { mut saved, .. } =
            boost_gv100_p0(&mut gpu6, DEFAULT_P0_GPC_NDIV, |_| {})
        else {
            panic!("expected boost");
        };
        gpu6.arm_poll_fail = true;
        gpu6.inner.regs.insert(THERM_TEMP_C, 82);
        assert_eq!(
            thermal_tick_gv100_p0(&mut gpu6, &mut saved, |_| {}),
            Some((82, ndiv_to_khz(HOT_GPC_NDIV)))
        );
        assert_eq!(saved.cur_vid_duty, VID_DUTY_UNKNOWN);
        let writes_after_downclock = gpu6.pwm_writes;
        // Another tick at the SAME hot temperature must retry and reconcile VID PWM.
        assert_eq!(thermal_tick_gv100_p0(&mut gpu6, &mut saved, |_| {}), None);
        assert_eq!(gpu6.pwm_writes, writes_after_downclock + 1);
        assert_eq!(saved.cur_vid_duty, vid_duty_for_ndiv(HOT_GPC_NDIV));
        // Once reconciled, a further tick at the same temperature is a true no-op.
        assert_eq!(thermal_tick_gv100_p0(&mut gpu6, &mut saved, |_| {}), None);
        assert_eq!(gpu6.pwm_writes, writes_after_downclock + 1);
        // Cooldown must reprogram VID0_PWM_1 before upclocking back to Full.
        gpu6.inner.regs.insert(THERM_TEMP_C, 65);
        assert_eq!(
            thermal_tick_gv100_p0(&mut gpu6, &mut saved, |_| {}),
            Some((65, ndiv_to_khz(DEFAULT_P0_GPC_NDIV)))
        );
        assert_eq!(gpu6.pwm_writes, writes_after_downclock + 2);
        assert_eq!(saved.cur_vid_duty, vid_duty_for_ndiv(DEFAULT_P0_GPC_NDIV));

        // Persistent bus error on one NAFLL must still restore the other NAFLL domains
        // and LDIVs, while keeping VID voltage raised for safety.
        let mut gpu7 = MockGv100::new(BOOT0_GV100);
        let P0BoostStatus::Boosted { saved: saved7, .. } =
            boost_gv100_p0(&mut gpu7, DEFAULT_P0_GPC_NDIV, |_| {})
        else {
            panic!("expected boost");
        };
        let pwm1_boosted = rd(&mut gpu7, VID0_PWM_1);
        gpu7.regs
            .insert(NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ, 0xbad0_0001);
        restore_gv100_p0(&mut gpu7, saved7, |_| {});
        assert_eq!(rd(&mut gpu7, VID0_PWM_1), pwm1_boosted);
        assert_eq!(
            (rd(&mut gpu7, NAFLL_XBAR + NAFLL_OFF_SW_FREQ_REQ) >> 4) & 0x1ff,
            74
        );
        assert_eq!(rd(&mut gpu7, LDIV_0), 0x8710_0001);
        assert_eq!(rd(&mut gpu7, LDIV_1), 0x8710_0001);

        // Transient bus error on the initial NAFLL read must recover during the ramp
        // and complete clock, LDIV, and VID PWM restoration.
        struct TransientNafllRead {
            inner: MockGv100,
            fail_once: bool,
        }
        impl RegisterIo for TransientNafllRead {
            fn read32(&mut self, offset: u32) -> Result<u32, NvStatus> {
                if offset == NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ && self.fail_once {
                    self.fail_once = false;
                    return Ok(0xbad0_0001);
                }
                self.inner.read32(offset)
            }
            fn write32(&mut self, offset: u32, value: u32) -> Result<(), NvStatus> {
                self.inner.write32(offset, value)
            }
        }
        let mut gpu8 = TransientNafllRead {
            inner: MockGv100::new(BOOT0_GV100),
            fail_once: false,
        };
        let P0BoostStatus::Boosted { saved: saved8, .. } =
            boost_gv100_p0(&mut gpu8, DEFAULT_P0_GPC_NDIV, |_| {})
        else {
            panic!("expected boost");
        };
        gpu8.fail_once = true;
        restore_gv100_p0(&mut gpu8, saved8, |_| {});
        assert_eq!(
            (rd(&mut gpu8, NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ) >> 4) & 0x1ff,
            74
        );
        assert_eq!(rd(&mut gpu8, LDIV_0), 0x8710_0001);
        assert_eq!(rd(&mut gpu8, VID0_PWM_0), 0x0000_0360);
        assert_eq!(rd(&mut gpu8, VID0_PWM_1), 0x0000_0000);

        // If idle governor already lowered hardware GPC to 74 while saved.cur_gpc_ndiv is still 190,
        // a single transient GPC read error during teardown must re-read 74 and NEVER raise GPC!
        struct IdleGovTransientRead {
            inner: MockGv100,
            fail_once: bool,
            max_gpc_written: u16,
        }
        impl RegisterIo for IdleGovTransientRead {
            fn read32(&mut self, offset: u32) -> Result<u32, NvStatus> {
                if offset == NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ && self.fail_once {
                    self.fail_once = false;
                    return Ok(0xbad0_0001);
                }
                self.inner.read32(offset)
            }
            fn write32(&mut self, offset: u32, value: u32) -> Result<(), NvStatus> {
                if offset == NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ {
                    let ndiv = ((value >> 4) & 0x1ff) as u16;
                    if ndiv > self.max_gpc_written {
                        self.max_gpc_written = ndiv;
                    }
                }
                self.inner.write32(offset, value)
            }
        }
        let mut gpu9 = IdleGovTransientRead {
            inner: MockGv100::new(BOOT0_GV100),
            fail_once: false,
            max_gpc_written: 0,
        };
        let P0BoostStatus::Boosted { saved: saved9, .. } =
            boost_gv100_p0(&mut gpu9, DEFAULT_P0_GPC_NDIV, |_| {})
        else {
            panic!("expected boost");
        };
        // Simulate idle governor having lowered live GPC to boot NDIV 74 at low duty 62.
        gpu9.inner.regs.insert(
            NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ,
            (74u32 << 4) | NAFLL_SW_OVERRIDE_NDIV,
        );
        gpu9.inner.regs.insert(VID0_PWM_1, 62);
        gpu9.max_gpc_written = 0;
        gpu9.fail_once = true;
        restore_gv100_p0(&mut gpu9, saved9, |_| {});
        assert!(gpu9.max_gpc_written <= 74);
        assert_eq!(
            (rd(&mut gpu9, NAFLL_GPC + NAFLL_OFF_SW_FREQ_REQ) >> 4) & 0x1ff,
            74
        );
        assert_eq!(rd(&mut gpu9, VID0_PWM_0), 0x0000_0360);
        assert_eq!(rd(&mut gpu9, VID0_PWM_1), 0x0000_0000);
    }
}
