//! Adaptive CPU frequency cap for thermals.
//!
//! This is a slow outer control loop on top of the EC:
//!
//! - the die temperature (`k10temp` Tctl, falling back to `acpitz`) is sampled
//!   by the daemon and smoothed with an EMA;
//! - while it stays above `hot_c` for `step_secs`, the maximum scaling
//!   frequency is lowered one rung (`step_khz`, 200 MHz by default);
//! - while it stays below `recover_c` for `recover_secs`, one rung is given
//!   back, and after `cool_secs` below `cool_c` the profile ceiling is
//!   restored outright.
//!
//! Only `scaling_max_freq` is touched. The fan curve stays with the EC, and
//! in `performance`/`max-power` mode the controller goes dormant so firmware
//! can use the full thermal envelope.

use serde::{Deserialize, Serialize};

use crate::sysfs::Sysfs;

/// Width of the band the governor oscillates around `target_c` to keep the
/// die near it. The three offsets are constants so the default config and the
/// derived band (see [`derive_band`]) can never drift apart.
const HOT_OFFSET: f64 = 2.0;
const RECOVER_OFFSET: f64 = -4.0;
const COOL_OFFSET: f64 = -10.0;

/// Which thermal modes the governor is allowed to touch.
///
/// `performance` and `max-power` are explicitly handed back to the EC: the
/// firmware is allowed to run the CPU at its own temperature wall there.
pub fn governs_mode(mode: &str) -> bool {
    !matches!(mode, "performance" | "max-power")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ThermalConfig {
    /// Master switch. Enabled by default: normal mode is the controlled one.
    pub enabled: bool,
    /// Nominal working point the governor targets: the die is held near this.
    /// The control band below it is derived from the target (`hot_c`,
    /// `recover_c`, `cool_c`), so moving the target shifts the whole band.
    pub target_c: f64,
    /// Start stepping down when the smoothed temperature stays above this.
    pub hot_c: f64,
    /// Give a rung back when the smoothed temperature stays below this.
    pub recover_c: f64,
    /// Drop back to the profile ceiling after this many seconds below `cool_c`.
    pub cool_c: f64,
    /// Step down faster (every `emergency_secs`) while above this.
    pub emergency_c: f64,
    /// Lowest frequency the ladder may reach.
    pub floor_khz: u64,
    /// Frequency removed per rung.
    pub step_khz: u64,
    /// Seconds above `hot_c` before stepping down once.
    pub step_secs: u64,
    /// Seconds below `recover_c` before stepping up once.
    pub recover_secs: u64,
    /// Seconds below `cool_c` before returning to the profile ceiling.
    pub cool_secs: u64,
    /// Interval between rungs while above `emergency_c`.
    pub emergency_secs: u64,
    /// Only govern while on AC power.
    pub ac_only: bool,
}

impl Default for ThermalConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            target_c: 90.0,
            hot_c: 92.0,
            recover_c: 86.0,
            cool_c: 80.0,
            emergency_c: 100.0,
            floor_khz: 2_800_000,
            step_khz: 200_000,
            step_secs: 20,
            recover_secs: 90,
            cool_secs: 600,
            emergency_secs: 10,
            ac_only: false,
        }
    }
}

/// Build the frequency ladder: profile ceiling first, floor last.
pub fn ladder(base_khz: u64, floor_khz: u64, step_khz: u64) -> Vec<u64> {
    let floor = floor_khz.min(base_khz);
    let step = step_khz.max(1);
    let mut rungs = vec![base_khz];
    let mut next = base_khz.saturating_sub(step);
    while next > floor && rungs.len() < 32 {
        rungs.push(next);
        next = next.saturating_sub(step);
    }
    if floor < base_khz {
        rungs.push(floor);
    }
    rungs
}

/// Recompute the control band from the working-point `target_c`.
///
/// The governor limit-cycles between `hot_c` (top) and `recover_c` (bottom)
/// with the full release at `cool_c`, all anchored to `target_c`. Deriving
/// them keeps a single knob (`target_c`) enough to retune the whole band.
fn derive_band(config: &mut ThermalConfig) {
    config.hot_c = config.target_c + HOT_OFFSET;
    config.recover_c = config.target_c + RECOVER_OFFSET;
    config.cool_c = config.target_c + COOL_OFFSET;
}

/// Read the CPU die temperature in °C.
///
/// `k10temp` exposes Tctl as `temp1_input` on this machine; `acpitz` is only a
/// fallback so the loop still runs on kernels without `k10temp`.
pub fn read_cpu_temp(fs: &Sysfs) -> Option<f64> {
    for entry in fs.list_dir("/sys/class/hwmon") {
        let base = format!("/sys/class/hwmon/{entry}");
        if fs.read(&format!("{base}/name")).as_deref() != Some("k10temp") {
            continue;
        }
        if let Some(raw) = fs.read_f64(&format!("{base}/temp1_input")) {
            return Some(raw / 1000.0);
        }
    }

    fs.read_f64("/sys/class/thermal/thermal_zone0/temp")
        .map(|raw| raw / 1000.0)
}

/// Live view of the governor, serialized into the daemon state snapshot.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ThermalStatus {
    pub enabled: bool,
    /// True when the governor is currently allowed to act (mode/AC checks).
    pub governing: bool,
    /// The working-point target the band is centred on.
    pub target_c: f64,
    /// Raw sensor reading.
    pub temp_c: Option<f64>,
    /// EMA used for the decisions.
    pub smoothed_c: Option<f64>,
    /// 0 = profile ceiling, 1 = one rung down, ...
    pub index: usize,
    /// Frequency currently requested by the governor.
    pub cap_khz: Option<u64>,
    /// Profile ceiling the ladder is built from.
    pub base_khz: Option<u64>,
}

/// Pure state machine; the daemon feeds it one sample every two seconds.
#[derive(Debug, Clone)]
pub struct Controller {
    config: ThermalConfig,
    base_khz: u64,
    rungs: Vec<u64>,
    index: usize,
    smoothed: Option<f64>,
    hot_since_ms: Option<u64>,
    recover_since_ms: Option<u64>,
    cool_since_ms: Option<u64>,
    last_change_ms: u64,
}

impl Controller {
    pub fn new(base_khz: u64, mut config: ThermalConfig) -> Self {
        // The target is the setpoint; the band is derived from it.
        derive_band(&mut config);
        let rungs = ladder(base_khz, config.floor_khz, config.step_khz);
        Self {
            config,
            base_khz,
            rungs,
            index: 0,
            smoothed: None,
            hot_since_ms: None,
            recover_since_ms: None,
            cool_since_ms: None,
            last_change_ms: 0,
        }
    }

    pub fn config(&self) -> &ThermalConfig {
        &self.config
    }

    /// Working-point target the band is centred on.
    pub fn target_c(&self) -> f64 {
        self.config.target_c
    }

    pub fn base_khz(&self) -> u64 {
        self.base_khz
    }

    pub fn rungs(&self) -> &[u64] {
        &self.rungs
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn smoothed(&self) -> Option<f64> {
        self.smoothed
    }

    pub fn cap_khz(&self) -> u64 {
        self.rungs[self.index.min(self.rungs.len() - 1)]
    }

    /// Rebuild the ladder when the active profile changed its ceiling. Any
    /// in-flight cap is released because it was derived from the old profile.
    pub fn set_base(&mut self, base_khz: u64) -> bool {
        if base_khz == self.base_khz {
            return false;
        }
        self.base_khz = base_khz;
        self.config.floor_khz = self.config.floor_khz.min(base_khz);
        self.rungs = ladder(base_khz, self.config.floor_khz, self.config.step_khz);
        self.index = 0;
        self.reset_timers();
        true
    }

    /// Repoint the working band at `target`, keeping its width fixed. Any
    /// in-flight rung is released because it was derived from the old target,
    /// so the cap re-anchors at the profile ceiling immediately. Returns true
    /// only when the target actually moved.
    pub fn set_target(&mut self, target: f64) -> bool {
        if (target - self.config.target_c).abs() <= 0.01 {
            return false;
        }
        self.config.target_c = target;
        derive_band(&mut self.config);
        self.index = 0;
        self.reset_timers();
        true
    }

    /// Release any cap and forget the history (performance mode, standby).
    pub fn release(&mut self) -> bool {
        let changed = self.index != 0;
        self.index = 0;
        self.reset_timers();
        changed
    }

    fn reset_timers(&mut self) {
        self.hot_since_ms = None;
        self.recover_since_ms = None;
        self.cool_since_ms = None;
    }

    /// Feed one temperature sample. Returns true when the rung changed.
    pub fn tick(&mut self, temp_c: f64, now_ms: u64) -> bool {
        let smoothed = match self.smoothed {
            // ~5 s half-life at the daemon's 2 s sampling interval.
            Some(previous) => previous * 0.6 + temp_c * 0.4,
            None => temp_c,
        };
        self.smoothed = Some(smoothed);

        // Above the emergency threshold the same one-rung ladder is walked,
        // just faster. Jumping straight to the floor would throw away most of
        // the performance the user is paying for.
        let step_ms = if smoothed >= self.config.emergency_c {
            self.config.emergency_secs.saturating_mul(1000)
        } else {
            self.config.step_secs.saturating_mul(1000)
        };
        let floor_reached = self.index + 1 >= self.rungs.len();

        if smoothed >= self.config.hot_c {
            self.recover_since_ms = None;
            self.cool_since_ms = None;
            let since = *self.hot_since_ms.get_or_insert(now_ms);
            if !floor_reached
                && now_ms.saturating_sub(since) >= step_ms
                && now_ms.saturating_sub(self.last_change_ms) >= step_ms
            {
                self.index += 1;
                self.last_change_ms = now_ms;
                self.hot_since_ms = None;
                return true;
            }
            return false;
        }

        self.hot_since_ms = None;

        if smoothed <= self.config.recover_c {
            let since = *self.recover_since_ms.get_or_insert(now_ms);
            if self.index > 0
                && now_ms.saturating_sub(since) >= self.config.recover_secs * 1000
                && now_ms.saturating_sub(self.last_change_ms) >= self.config.recover_secs * 1000
            {
                self.index -= 1;
                self.last_change_ms = now_ms;
                self.recover_since_ms = None;
                return true;
            }
        } else {
            self.recover_since_ms = None;
        }

        if smoothed <= self.config.cool_c {
            let since = *self.cool_since_ms.get_or_insert(now_ms);
            if self.index > 0 && now_ms.saturating_sub(since) >= self.config.cool_secs * 1000 {
                self.index = 0;
                self.last_change_ms = now_ms;
                self.reset_timers();
                return true;
            }
        } else {
            self.cool_since_ms = None;
        }

        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn controller() -> Controller {
        Controller::new(4_000_000, ThermalConfig::default())
    }

    fn feed(controller: &mut Controller, temp: f64, from_ms: u64, to_ms: u64) {
        for now in (from_ms..=to_ms).step_by(2_000) {
            controller.tick(temp, now);
        }
    }

    #[test]
    fn ladder_has_expected_rungs() {
        assert_eq!(
            ladder(4_000_000, 2_800_000, 200_000),
            [
                4_000_000, 3_800_000, 3_600_000, 3_400_000, 3_200_000, 3_000_000, 2_800_000
            ]
        );
    }

    #[test]
    fn steps_down_after_sustained_heat() {
        let mut controller = controller();
        // 10 s of 95 °C is not enough.
        feed(&mut controller, 95.0, 0, 10_000);
        assert_eq!(controller.index(), 0);
        // 20 s is.
        feed(&mut controller, 95.0, 12_000, 30_000);
        assert_eq!(controller.index(), 1);
        assert_eq!(controller.cap_khz(), 3_800_000);
    }

    #[test]
    fn walks_down_one_rung_per_interval() {
        let mut controller = controller();
        feed(&mut controller, 96.0, 0, 120_000);
        assert!(controller.index() >= 2);
        assert!(controller.cap_khz() <= 3_600_000);
    }

    #[test]
    fn emergency_walks_the_ladder_faster() {
        let mut controller = controller();
        feed(&mut controller, 101.0, 0, 24_000);
        // 10 s per rung instead of 20 s: two rungs, not the floor.
        assert_eq!(controller.index(), 2);
        assert_eq!(controller.cap_khz(), 3_600_000);
    }

    #[test]
    fn recovers_one_rung_after_cooldown() {
        let mut controller = controller();
        feed(&mut controller, 96.0, 0, 40_000);
        assert_eq!(controller.index(), 1);
        feed(&mut controller, 84.0, 42_000, 150_000);
        assert_eq!(controller.index(), 0);
    }

    #[test]
    fn cool_reset_releases_the_ladder() {
        let mut controller = controller();
        feed(&mut controller, 96.0, 0, 40_000);
        assert!(controller.index() > 0);
        feed(&mut controller, 75.0, 42_000, 42_000 + 600_000);
        assert_eq!(controller.index(), 0);
    }

    #[test]
    fn performance_mode_is_not_governed() {
        assert!(governs_mode("balanced"));
        assert!(governs_mode("low-power"));
        assert!(governs_mode("custom"));
        assert!(!governs_mode("performance"));
        assert!(!governs_mode("max-power"));
    }

    #[test]
    fn profile_change_rebuilds_and_releases() {
        let mut controller = controller();
        feed(&mut controller, 96.0, 0, 40_000);
        assert_eq!(controller.index(), 1);
        assert!(controller.set_base(2_800_000));
        assert_eq!(controller.index(), 0);
        assert_eq!(controller.cap_khz(), 2_800_000);
        assert_eq!(controller.rungs(), [2_800_000]);
    }

    #[test]
    fn band_tracks_target() {
        let mut cfg = ThermalConfig::default();
        assert_eq!(cfg.target_c, 90.0);
        // Default already equals the derived band.
        assert_eq!(cfg.hot_c, 92.0);
        assert_eq!(cfg.recover_c, 86.0);
        assert_eq!(cfg.cool_c, 80.0);

        cfg.target_c = 80.0;
        derive_band(&mut cfg);
        assert_eq!(cfg.hot_c, 82.0);
        assert_eq!(cfg.recover_c, 76.0);
        assert_eq!(cfg.cool_c, 70.0);
    }

    #[test]
    fn set_target_shifts_band_and_anchors() {
        let mut controller = controller();
        assert_eq!(controller.target_c(), 90.0);

        // No-op when the target has not moved.
        assert!(!controller.set_target(90.0));
        assert_eq!(controller.config().hot_c, 92.0);

        // Lower the target: the whole band follows.
        assert!(controller.set_target(85.0));
        assert_eq!(controller.target_c(), 85.0);
        assert_eq!(controller.config().hot_c, 87.0);
        assert_eq!(controller.config().recover_c, 81.0);
        assert_eq!(controller.config().cool_c, 75.0);

        // The new target now drives the loop: 89 °C is above the 87 °C ceiling.
        feed(&mut controller, 89.0, 0, 30_000);
        assert_eq!(controller.index(), 1);
        assert_eq!(controller.cap_khz(), 3_800_000);

        // Raise it back; the band returns to the defaults.
        assert!(controller.set_target(90.0));
        assert_eq!(controller.config().hot_c, 92.0);
        assert_eq!(controller.config().recover_c, 86.0);
        assert_eq!(controller.index(), 0);
    }
}
