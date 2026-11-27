use std::sync::RwLock;

use loq_core::profile::{ProfileFile, Resolved};
use loq_core::request::{ApplyRequest, ApplyResponse};
use loq_core::thermal::ThermalStatus;
use loq_core::{Sysfs, apply, battery, cpu, platform, powersave, profile};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerSource {
    Ac,
    Battery,
    Unknown,
}

impl PowerSource {
    pub fn as_str(self) -> &'static str {
        match self {
            PowerSource::Ac => "ac",
            PowerSource::Battery => "battery",
            PowerSource::Unknown => "unknown",
        }
    }

    pub fn detect(fs: &Sysfs) -> Self {
        match battery::detect(fs).ac_online {
            Some(true) => PowerSource::Ac,
            Some(false) => PowerSource::Battery,
            None => PowerSource::Unknown,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Hold {
    pub cookie: u32,
    pub profile: String,
    pub reason: String,
    pub application_id: String,
}

/// The three profiles exposed through `net.hadess.PowerProfiles`.
pub const PPD_PROFILES: [&str; 3] = ["power-saver", "balanced", "performance"];

pub fn ppd_to_thermal(profile: &str) -> Option<&'static str> {
    match profile {
        "power-saver" => Some("low-power"),
        "balanced" => Some("balanced"),
        "performance" => Some("performance"),
        _ => None,
    }
}

pub fn thermal_to_ppd(thermal: &str) -> &'static str {
    match thermal {
        "low-power" => "power-saver",
        "performance" | "max-power" => "performance",
        "balanced" | "custom" => "balanced",
        _ => "balanced",
    }
}

fn ppd_rank(profile: &str) -> u8 {
    match profile {
        "performance" => 2,
        "balanced" => 1,
        _ => 0,
    }
}

pub struct State {
    pub fs: Sysfs,
    pub profiles: ProfileFile,
    pub active_profile: String,
    pub power_source: PowerSource,
    /// Last profile explicitly selected through `net.hadess.PowerProfiles`.
    /// Kept separately so releasing a hold falls back to it instead of
    /// deriving the profile from the (already modified) thermal mode.
    pub ppd_base: String,
    pub holds: Vec<Hold>,
    /// True when TLP was still active when the daemon started. Automatic
    /// switching is suspended so the two managers never fight; the takeover
    /// wizard clears it (or a restart after TLP is disabled).
    pub standby: bool,
    /// Live thermal governor state, published in the daemon snapshot.
    pub thermal: ThermalStatus,
    /// Fallback frequency ceiling when the active profile does not set one.
    pub thermal_base_khz: Option<u64>,
    next_cookie: u32,
}

impl State {
    pub fn new(fs: Sysfs, profiles: ProfileFile) -> Self {
        let power_source = PowerSource::detect(&fs);
        let active_profile = match power_source {
            PowerSource::Battery => profiles.power.battery.clone(),
            _ => profiles.power.ac.clone(),
        };
        let thermal = platform::detect(&fs)
            .current
            .unwrap_or_else(|| "balanced".to_string());
        let standby = loq_core::services::is_active("tlp.service") == Some(true);
        let thermal_base_khz = profiles
            .get(&active_profile)
            .ok()
            .and_then(|profile| profile.cpu.as_ref())
            .and_then(|cpu| cpu.max_khz)
            .or_else(|| cpu::detect(&fs).cpuinfo_max_khz);
        let thermal_status = ThermalStatus {
            enabled: profiles.thermal.enabled,
            target_c: profiles.thermal.target_c,
            base_khz: thermal_base_khz,
            cap_khz: thermal_base_khz,
            ..Default::default()
        };
        Self {
            fs,
            profiles,
            active_profile,
            power_source,
            ppd_base: thermal_to_ppd(&thermal).to_string(),
            holds: Vec::new(),
            standby,
            thermal: thermal_status,
            thermal_base_khz,
            next_cookie: 1,
        }
    }

    pub fn thermal_mode(&self) -> String {
        platform::detect(&self.fs)
            .current
            .unwrap_or_else(|| "unknown".to_string())
    }

    pub fn ppd_active(&self) -> String {
        let mut best = self.ppd_base.clone();
        for hold in &self.holds {
            if ppd_rank(&hold.profile) > ppd_rank(&best) {
                best = hold.profile.clone();
            }
        }
        best
    }

    /// Align the reported PPD profile with a thermal mode that was just set
    /// through the LOQ Power interface.
    pub fn sync_ppd_base(&mut self) {
        self.ppd_base = thermal_to_ppd(&self.thermal_mode()).to_string();
    }

    pub fn resolve(&self, name: &str) -> loq_core::Result<Resolved> {
        let profile = self.profiles.get(name)?;
        Ok(profile::resolve(&self.fs, profile))
    }

    pub fn apply_profile(&self, name: &str, dry_run: bool) -> (ApplyResponse, Vec<String>) {
        match self.resolve(name) {
            Ok(resolved) => {
                let mut request = resolved.request;
                request.dry_run = dry_run;
                let mut response = apply::apply(&self.fs, &request);

                // TLP-absorbed power saving runs after the EC/platform writes,
                // so a failure here never leaves the machine in CUSTOM mode.
                if let Some(settings) = self
                    .profiles
                    .get(name)
                    .ok()
                    .and_then(|profile| profile.power_saving.as_ref())
                {
                    let report = powersave::apply(&self.fs, settings, dry_run);
                    response.writes.extend(report.writes);
                    response.skipped.extend(report.skipped);
                    response.errors.extend(report.errors);
                    response.ok = response.errors.is_empty();
                }

                (response, resolved.warnings)
            }
            Err(error) => (ApplyResponse::error(error.to_string()), Vec::new()),
        }
    }

    pub fn apply_request(&self, request: ApplyRequest) -> ApplyResponse {
        apply::apply(&self.fs, &request)
    }

    pub fn hold_profile(&mut self, profile: &str, reason: &str, application_id: &str) -> u32 {
        let cookie = self.next_cookie;
        self.next_cookie = self.next_cookie.wrapping_add(1).max(1);
        self.holds.push(Hold {
            cookie,
            profile: profile.to_string(),
            reason: reason.to_string(),
            application_id: application_id.to_string(),
        });
        cookie
    }

    pub fn release_profile(&mut self, cookie: u32) -> bool {
        let before = self.holds.len();
        self.holds.retain(|hold| hold.cookie != cookie);
        self.holds.len() != before
    }

    pub fn snapshot_json(&self) -> String {
        let battery = battery::primary(&self.fs);
        serde_json::json!({
            "active_profile": self.active_profile,
            "power_source": self.power_source.as_str(),
            "thermal_mode": self.thermal_mode(),
            "ppd_profile": self.ppd_active(),
            "battery": battery,
            "holds": self.holds.len(),
            "standby": self.standby,
            "thermal": self.thermal,
        })
        .to_string()
    }
}

/// Convenience alias used by the interfaces.
pub type SharedState = std::sync::Arc<RwLock<State>>;

#[cfg(test)]
mod tests {
    use super::*;

    /// A `State` backed by an empty sysfs: nothing is discoverable, so
    /// `thermal_mode()` resolves to `unknown` and the platform/PPD mapping is
    /// exercised without touching real hardware.
    fn stub_state() -> State {
        let root = std::env::temp_dir().join(format!(
            "loq-powerd-state-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::create_dir_all(&root);
        State::new(Sysfs::with_root(root), ProfileFile::builtin())
    }

    #[test]
    fn ppd_round_trip_is_consistent() {
        // The two converters must agree on the mapping the GUI and PPD clients
        // rely on; a break here would desync the reported and effective modes.
        // `custom` deliberately excluded: it is reported as `balanced` (PPD has
        // no custom slot), so it only round-trips through `balanced`.
        for thermal in ["low-power", "balanced", "performance"] {
            let ppd = thermal_to_ppd(thermal);
            let back = ppd_to_thermal(ppd).unwrap_or("matched");
            assert_eq!(
                thermal, back,
                "thermal {thermal} -> ppd {ppd} -> {back} mismatch"
            );
        }
        // An unknown thermal mode collapses to balanced, never panics.
        assert_eq!(thermal_to_ppd("nope"), "balanced");
    }

    #[test]
    fn ppd_active_uses_holds_by_priority() {
        let mut state = stub_state();
        state.ppd_base = "power-saver".to_string();
        assert_eq!(state.ppd_active(), "power-saver");

        // A hold only overrides the base when its rank is higher
        // (performance > balanced > power-saver); it can only push UP.
        let balanced = state.hold_profile("balanced", "test", "test");
        assert_eq!(state.ppd_active(), "balanced");

        let perf = state.hold_profile("performance", "test", "test");
        assert_eq!(state.ppd_active(), "performance");

        // Releasing the winning hold falls back to the next highest rank.
        assert!(state.release_profile(perf));
        assert_eq!(state.ppd_active(), "balanced");
        assert!(state.release_profile(balanced));
        assert_eq!(state.ppd_active(), "power-saver");
        assert!(!state.release_profile(perf));
    }

    #[test]
    fn sync_ppd_base_tracks_current_mode() {
        let mut state = stub_state();
        // Empty sysfs -> platform unknown -> collapses to `balanced`.
        state.sync_ppd_base();
        assert_eq!(state.ppd_base, "balanced");
    }
}
