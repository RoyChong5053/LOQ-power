//! Adaptive thermal governor loop.
//!
//! Samples `k10temp` every two seconds and lowers `scaling_max_freq` one rung
//! at a time when the die stays hot. The policy lives in
//! [`loq_core::thermal`] so it can be unit-tested without hardware.
//!
//! Normal modes (`balanced`, `low-power`, `custom`) are governed. In
//! `performance`/`max-power` the cap is released every tick, so the EC owns
//! thermals again even if Fn+Q is toggled while the daemon is running.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use loq_core::request::{ApplyRequest, CpuRequest};
use loq_core::thermal::{self, Controller, ThermalStatus};

use crate::interfaces::publish;
use crate::state::{PowerSource, SharedState};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(2);
const SCALING_MAX: &str = "/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq";

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Frequency ceiling of the active profile. Falls back to the value captured
/// at startup when a profile does not set `cpu.max_khz`.
fn profile_base_khz(state: &crate::state::State) -> Option<u64> {
    state
        .profiles
        .get(&state.active_profile)
        .ok()
        .and_then(|profile| profile.cpu.as_ref())
        .and_then(|cpu| cpu.max_khz)
        .or(state.thermal_base_khz)
}

pub async fn watch(state: SharedState, conn: zbus::Connection) {
    let mut controller: Option<Controller> = None;
    let mut published_cap: Option<u64> = None;

    loop {
        tokio::time::sleep(SAMPLE_INTERVAL).await;

        let (config, mode, standby, source, base, temp) = {
            let state = state.read().unwrap_or_else(crate::lock::recover);
            (
                state.profiles.thermal.clone(),
                state.thermal_mode(),
                state.standby,
                state.power_source,
                profile_base_khz(&state),
                thermal::read_cpu_temp(&state.fs),
            )
        };

        let Some(base) = base.filter(|base| *base > 0) else {
            continue;
        };

        // Standby means TLP is still writing cpufreq; never fight it.
        let governing = config.enabled
            && !standby
            && thermal::governs_mode(&mode)
            && (!config.ac_only || source == PowerSource::Ac);

        let mut changed = false;
        let mut released = false;
        if governing {
            let controller =
                controller.get_or_insert_with(|| Controller::new(base, config.clone()));
            controller.set_base(base);
            // Pick up a target the GUI changed while we were running: the
            // freshly loaded config is compared against the live controller.
            changed |= controller.set_target(config.target_c);
            if let Some(temp) = temp {
                changed |= controller.tick(temp, now_ms());
            }
        } else if let Some(controller) = controller.as_mut() {
            released = controller.release();
            changed |= released;
        }

        let desired = if governing {
            controller.as_ref().map(Controller::cap_khz)
        } else if released && !standby {
            // We lowered the ceiling during an earlier hot period; give the
            // full hardware range back to the EC instead of the profile cap.
            let hardware_max = {
                let state = state.read().unwrap_or_else(crate::lock::recover);
                state
                    .fs
                    .read_u64("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq")
            };
            Some(hardware_max.unwrap_or(base))
        } else {
            // Never touch cpufreq in standby/disabled/performance mode unless
            // we have a cap of our own to release.
            None
        };

        let actual = {
            let state = state.read().unwrap_or_else(crate::lock::recover);
            state.fs.read_u64(SCALING_MAX)
        };

        if let Some(desired) = desired
            && actual != Some(desired)
        {
            let request = ApplyRequest {
                cpu: Some(CpuRequest {
                    max_khz: Some(desired),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let response = state
                .read()
                .unwrap_or_else(crate::lock::recover)
                .apply_request(request);
            if !response.ok {
                tracing::warn!(
                    errors = ?response.errors,
                    khz = desired,
                    "thermal frequency write failed"
                );
            }
        }

        let index = controller.as_ref().map(Controller::index).unwrap_or(0);
        let smoothed = controller.as_ref().and_then(Controller::smoothed);

        {
            let mut state = state.write().unwrap_or_else(crate::lock::recover);
            state.thermal = ThermalStatus {
                enabled: config.enabled,
                governing,
                target_c: config.target_c,
                temp_c: temp,
                smoothed_c: smoothed,
                index,
                cap_khz: desired.or(actual),
                base_khz: Some(base),
            };
        }

        if changed {
            tracing::info!(
                temp_c = ?temp,
                smoothed_c = ?smoothed,
                index,
                cap_khz = desired,
                mode = %mode,
                "thermal governor changed the CPU ceiling"
            );
        }

        let publish_cap = desired.filter(|_| governing);
        if changed || publish_cap != published_cap {
            published_cap = publish_cap;
            if let Err(error) = publish(&conn, &state).await {
                tracing::warn!("cannot publish thermal state: {error}");
            }
        }
    }
}
