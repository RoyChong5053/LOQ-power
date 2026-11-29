use std::collections::HashMap;

use loq_core::profile::ProfileFile;
use loq_core::request::{ApplyRequest, BatteryRequest, IdeapadRequest};
use zbus::message::Header;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{Connection, fdo};

use crate::polkit;
use crate::state::{PPD_PROFILES, SharedState, ppd_to_thermal, thermal_to_ppd};

const LOQ_PATH: &str = "/org/loq/Power1";
const LOQ_IFACE: &str = "org.loq.Power1";
const PPD_PATH: &str = "/net/hadess/PowerProfiles";
const PPD_IFACE: &str = "net.hadess.PowerProfiles";

async fn authorize(
    conn: &Connection,
    header: Option<&Header<'_>>,
    action: &str,
) -> fdo::Result<()> {
    let sender = header.and_then(|header| header.sender().map(|name| name.to_string()));

    match polkit::check(conn, sender.as_deref(), action).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(fdo::Error::AccessDenied(
            "polkit denied this request".to_string(),
        )),
        Err(error) => Err(fdo::Error::Failed(format!("cannot reach polkit: {error}"))),
    }
}

async fn emit_loq_state(conn: &Connection, snapshot: String) -> zbus::Result<()> {
    zbus::object_server::SignalEmitter::new(conn, LOQ_PATH)?
        .state_changed(snapshot)
        .await
}

async fn emit_loq_properties(
    conn: &Connection,
    active_profile: String,
    power_source: String,
    thermal_mode: String,
) -> zbus::Result<()> {
    let changed: HashMap<&str, Value<'static>> = HashMap::from([
        ("ActiveProfile", Value::from(active_profile)),
        ("PowerSource", Value::from(power_source)),
        ("ThermalMode", Value::from(thermal_mode)),
    ]);

    conn.emit_signal(
        None::<&str>,
        LOQ_PATH,
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
        &(LOQ_IFACE, changed, Vec::<&str>::new()),
    )
    .await
}

async fn emit_ppd_properties(conn: &Connection, active: String) -> zbus::Result<()> {
    let changed: HashMap<&str, Value<'static>> =
        HashMap::from([("ActiveProfile", Value::from(active))]);

    conn.emit_signal(
        None::<&str>,
        PPD_PATH,
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
        &(PPD_IFACE, changed, Vec::<&str>::new()),
    )
    .await
}

pub(crate) async fn publish(conn: &Connection, state: &SharedState) -> zbus::Result<()> {
    let (snapshot, active, source, thermal) = {
        let state = state.read().unwrap_or_else(crate::lock::recover);
        (
            state.snapshot_json(),
            state.active_profile.clone(),
            state.power_source.as_str().to_string(),
            state.thermal_mode(),
        )
    };

    emit_loq_state(conn, snapshot).await?;
    emit_loq_properties(conn, active, source, thermal.clone()).await?;
    emit_ppd_properties(conn, thermal_to_ppd(&thermal).to_string()).await
}

/// Apply the thermal mode implied by the effective PPD profile when holds or
/// an explicit PPD selection changed it.
fn apply_ppd_effective(state: &SharedState) -> Option<loq_core::ApplyResponse> {
    let (profile, current) = {
        let state = state.read().unwrap_or_else(crate::lock::recover);
        (state.ppd_active(), state.thermal_mode())
    };
    let target = ppd_to_thermal(&profile).unwrap_or("balanced");
    if target == current {
        return None;
    }

    let request = ApplyRequest {
        platform: Some(target.to_string()),
        ..Default::default()
    };
    Some(
        state
            .read()
            .unwrap_or_else(crate::lock::recover)
            .apply_request(request),
    )
}

fn sync_ppd(state: &SharedState) {
    state
        .write()
        .unwrap_or_else(crate::lock::recover)
        .sync_ppd_base();
}

fn to_json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|error| {
        format!("{{\"ok\":false,\"errors\":[\"cannot serialize: {error}\"]}}")
    })
}

pub struct PowerIface {
    pub state: SharedState,
}

#[zbus::interface(name = "org.loq.Power1")]
impl PowerIface {
    /// Current profile name from the profile file.
    #[zbus(property)]
    fn active_profile(&self) -> String {
        self.state
            .read()
            .unwrap_or_else(crate::lock::recover)
            .active_profile
            .clone()
    }

    /// `ac`, `battery` or `unknown`.
    #[zbus(property)]
    fn power_source(&self) -> String {
        self.state
            .read()
            .unwrap_or_else(crate::lock::recover)
            .power_source
            .as_str()
            .to_string()
    }

    /// Raw platform profile reported by the EC/gamezone driver.
    #[zbus(property)]
    fn thermal_mode(&self) -> String {
        self.state
            .read()
            .unwrap_or_else(crate::lock::recover)
            .thermal_mode()
    }

    #[zbus(property)]
    fn daemon_version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    /// Full state snapshot as JSON.
    fn get_state(&self) -> String {
        self.state
            .read()
            .unwrap_or_else(crate::lock::recover)
            .snapshot_json()
    }

    /// Complete read-only capability manifest as JSON.
    fn probe(&self) -> String {
        to_json(&loq_core::probe())
    }

    /// Apply a named profile. Enters CUSTOM mode when EC limits change.
    async fn apply_profile(
        &self,
        name: String,
        dry_run: bool,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<String> {
        if !dry_run {
            authorize(conn, Some(&header), "org.loq.power.apply").await?;
        }

        let (response, warnings) = {
            let state = self.state.read().unwrap_or_else(crate::lock::recover);
            state.apply_profile(&name, dry_run)
        };

        if response.ok && !dry_run {
            {
                let mut state = self.state.write().unwrap_or_else(crate::lock::recover);
                state.active_profile = name;
            }
            sync_ppd(&self.state);
            let _ = publish(conn, &self.state).await;
        }

        let mut json: serde_json::Value = serde_json::from_str(&to_json(&response))
            .unwrap_or_else(|_| serde_json::json!({ "ok": response.ok }));
        if !warnings.is_empty() {
            json["warnings"] = serde_json::json!(warnings);
        }
        Ok(json.to_string())
    }

    /// Write one or more EC attributes.
    async fn set_ec(
        &self,
        values: HashMap<String, i64>,
        dry_run: bool,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<String> {
        if !dry_run {
            authorize(conn, Some(&header), "org.loq.power.apply").await?;
        }

        let request = ApplyRequest {
            ec: values.into_iter().collect(),
            dry_run,
            ..Default::default()
        };
        let response = self
            .state
            .read()
            .unwrap_or_else(crate::lock::recover)
            .apply_request(request);

        if response.ok && !dry_run {
            sync_ppd(&self.state);
            let _ = publish(conn, &self.state).await;
        }
        Ok(to_json(&response))
    }

    /// Switch the thermal mode (same five values as gamezone).
    async fn set_platform(
        &self,
        mode: String,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<String> {
        authorize(conn, Some(&header), "org.loq.power.apply").await?;

        let request = ApplyRequest {
            platform: Some(mode),
            ..Default::default()
        };
        let response = self
            .state
            .read()
            .unwrap_or_else(crate::lock::recover)
            .apply_request(request);

        if response.ok {
            sync_ppd(&self.state);
            let _ = publish(conn, &self.state).await;
        }
        Ok(to_json(&response))
    }

    /// Change the battery charge type.
    async fn set_charge_type(
        &self,
        charge_type: String,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<String> {
        authorize(conn, Some(&header), "org.loq.power.apply").await?;

        let request = ApplyRequest {
            battery: Some(BatteryRequest {
                name: None,
                charge_type,
                // Re-assert the limit: matching values are not re-latched by
                // the ideapad/lenovo_wmi firmware (TLP issue #886).
                force: Some(true),
            }),
            ..Default::default()
        };
        let response = self
            .state
            .read()
            .unwrap_or_else(crate::lock::recover)
            .apply_request(request);

        if response.ok {
            let _ = publish(conn, &self.state).await;
        }
        Ok(to_json(&response))
    }

    /// Change the EC fan mode (0, 1, 2 or 4).
    async fn set_fan_mode(
        &self,
        mode: u32,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<String> {
        authorize(conn, Some(&header), "org.loq.power.apply").await?;

        let request = ApplyRequest {
            ideapad: Some(IdeapadRequest {
                fan_mode: Some(i64::from(mode)),
                fn_lock: None,
            }),
            ..Default::default()
        };
        let response = self
            .state
            .read()
            .unwrap_or_else(crate::lock::recover)
            .apply_request(request);

        if response.ok {
            let _ = publish(conn, &self.state).await;
        }
        Ok(to_json(&response))
    }

    /// Apply a full JSON `ApplyRequest` (used by the CLI and the GUI).
    async fn apply(
        &self,
        request_json: String,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<String> {
        let request: ApplyRequest = serde_json::from_str(&request_json)
            .map_err(|error| fdo::Error::InvalidArgs(error.to_string()))?;

        if !request.dry_run {
            authorize(conn, Some(&header), "org.loq.power.apply").await?;
        }

        let dry_run = request.dry_run;
        let response = self
            .state
            .read()
            .unwrap_or_else(crate::lock::recover)
            .apply_request(request);

        if response.ok && !dry_run {
            sync_ppd(&self.state);
            let _ = publish(conn, &self.state).await;
        }
        Ok(to_json(&response))
    }

    /// Live state of the power-saving knobs absorbed from TLP.
    fn get_power_saving(&self) -> String {
        let state = self.state.read().unwrap_or_else(crate::lock::recover);
        to_json(&loq_core::powersave::detect(&state.fs))
    }

    /// Write the power-saving knobs directly, without switching profile.
    async fn set_power_saving(
        &self,
        settings_json: String,
        dry_run: bool,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<String> {
        let settings: loq_core::profile::PowerSaving = serde_json::from_str(&settings_json)
            .map_err(|error| fdo::Error::InvalidArgs(error.to_string()))?;

        if !dry_run {
            authorize(conn, Some(&header), "org.loq.power.apply").await?;
        }

        let report = {
            let state = self.state.read().unwrap_or_else(crate::lock::recover);
            loq_core::powersave::apply(&state.fs, &settings, dry_run)
        };

        Ok(serde_json::json!({
            "ok": report.ok(),
            "dry_run": dry_run,
            "writes": report.writes,
            "skipped": report.skipped,
            "errors": report.errors,
            "warnings": [],
        })
        .to_string())
    }

    /// Profile names and the AC/battery mapping.
    fn get_profiles(&self) -> String {
        let state = self.state.read().unwrap_or_else(crate::lock::recover);
        serde_json::json!({
            "names": state.profiles.names(),
            "active_profile": state.active_profile,
            "ac": state.profiles.power.ac,
            "battery": state.profiles.power.battery,
            "auto_switch": state.profiles.power.auto_switch,
        })
        .to_string()
    }

    /// TLP hand-over status and rollback availability.
    fn get_takeover_status(&self) -> String {
        let status =
            loq_core::takeover::status(&self.state.read().unwrap_or_else(crate::lock::recover).fs);
        to_json(&status)
    }

    /// Hand power management over from TLP (post-install wizard step).
    async fn takeover(
        &self,
        import: bool,
        force: bool,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<String> {
        authorize(conn, Some(&header), "org.loq.power.takeover").await?;

        let report = tokio::task::spawn_blocking(move || {
            loq_core::takeover::takeover(&loq_core::Sysfs::new(), false, import, force)
        })
        .await
        .map_err(|error| fdo::Error::Failed(format!("takeover task failed: {error}")))?
        .map_err(|error| fdo::Error::Failed(error.to_string()))?;

        {
            let mut state = self.state.write().unwrap_or_else(crate::lock::recover);
            state.standby = false;
        }
        let _ = publish(conn, &self.state).await;
        Ok(to_json(&report))
    }

    /// Give power management back to TLP. The daemon schedules its own stop
    /// after replying, because the rollback disables `loq-powerd.service`.
    async fn restore_tlp(
        &self,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<String> {
        authorize(conn, Some(&header), "org.loq.power.takeover").await?;

        let report =
            tokio::task::spawn_blocking(|| loq_core::takeover::restore_tlp_keep_daemon(false))
                .await
                .map_err(|error| fdo::Error::Failed(format!("restore task failed: {error}")))?
                .map_err(|error| fdo::Error::Failed(error.to_string()))?;

        tokio::spawn(async {
            tokio::time::sleep(std::time::Duration::from_millis(800)).await;
            let _ = std::process::Command::new("systemctl")
                .args(["stop", "loq-powerd.service"])
                .status();
        });

        Ok(to_json(&report))
    }

    /// Re-read the daemon configuration file.
    async fn reload(
        &self,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<String> {
        authorize(conn, Some(&header), "org.loq.power.apply").await?;

        let path = crate::config_path();
        let profiles = ProfileFile::load_or_builtin(&path);
        {
            let mut state = self.state.write().unwrap_or_else(crate::lock::recover);
            state.profiles = profiles;
        }
        let _ = publish(conn, &self.state).await;
        Ok(format!("{{\"ok\":true,\"path\":\"{}\"}}", path.display()))
    }

    /// Set the thermal working-point target (°C). The change is persisted and
    /// the running governor picks it up on its next sample, shifting the band
    /// that keeps the die near the target.
    async fn set_thermal_target(
        &self,
        target_c: f64,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<String> {
        authorize(conn, Some(&header), "org.loq.power.apply").await?;

        const MIN_TARGET_C: f64 = 50.0;
        const MAX_TARGET_C: f64 = 99.0;
        if !(MIN_TARGET_C..=MAX_TARGET_C).contains(&target_c) {
            return Err(fdo::Error::InvalidArgs(format!(
                "目标温度 {target_c} °C 超出范围 [{MIN_TARGET_C}, {MAX_TARGET_C}] °C"
            )));
        }

        {
            let mut state = self.state.write().unwrap_or_else(crate::lock::recover);
            state.profiles.thermal.target_c = target_c;
            // Make the change visible in the snapshot right away; the thermal
            // watch loop re-anchors the governor on its next tick.
            state.thermal.target_c = target_c;
        }

        // Persist only the target key, so comments and other sections survive.
        let path = crate::config_path();
        let content = std::fs::read_to_string(&path).unwrap_or_default();
        let updated = set_thermal_target_in(&content, target_c)
            .map_err(|error| fdo::Error::Failed(format!("写入配置失败: {error}")))?;
        std::fs::write(&path, updated)
            .map_err(|error| fdo::Error::Failed(format!("无法写入 {}: {error}", path.display())))?;

        let _ = publish(conn, &self.state).await;
        Ok(format!("{{\"ok\":true,\"target_c\":{target_c}}}"))
    }

    #[zbus(signal)]
    async fn state_changed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        snapshot: String,
    ) -> zbus::Result<()>;
}

/// Rewrite `thermal.target_c` in place, preserving every other line, key and
/// comment in the file. Creates a `[thermal]` section if the file has none.
fn set_thermal_target_in(content: &str, target_c: f64) -> anyhow::Result<String> {
    // Rust prints whole-number floats as "90"; a bare integer would not parse
    // back into the `f64` `target_c` field, so force a decimal point.
    let mut value = format!("{target_c}");
    if !value.contains('.') && !value.contains('e') && !value.contains('E') {
        value.push_str(".0");
    }

    let mut lines: Vec<String> = content.lines().map(String::from).collect();

    // Locate the [thermal] header (may be absent).
    let header = lines.iter().position(|l| {
        let t = l.trim_start();
        t == "[thermal]" || t.starts_with("[thermal].")
    });

    // Rewrite an existing target_c line inside [thermal].
    let mut in_thermal = false;
    for (i, line) in lines.iter_mut().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('[') {
            in_thermal = header == Some(i);
            continue;
        }
        if in_thermal && is_target_c_key(trimmed) {
            *line = rewrite_target_line(line, &value);
            return Ok(lines.join("\n"));
        }
    }

    // No target_c present yet: add it under [thermal].
    if let Some(idx) = header {
        lines.insert(idx + 1, format!("target_c = {value}"));
        return Ok(lines.join("\n"));
    }

    // No [thermal] section at all: create one above the existing content.
    let mut out = String::from("[thermal]\ntarget_c = ");
    out.push_str(&value);
    out.push('\n');
    if !content.is_empty() {
        out.push('\n');
        if !content.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(content);
    }
    Ok(out)
}

/// True when `trimmed` names the `target_c` key (not e.g. `target_cool`).
fn is_target_c_key(trimmed: &str) -> bool {
    const KEY: &str = "target_c";
    trimmed == KEY
        || (trimmed.starts_with(KEY)
            && matches!(
                trimmed[KEY.len()..].chars().next(),
                Some(c) if c.is_ascii_whitespace() || c == '='
            ))
}

/// Replace the value on a `target_c` line, keeping indentation and any trailing
/// comment (and the line terminator) intact.
fn rewrite_target_line(line: &str, value: &str) -> String {
    let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
    let rest = &line[indent.len()..];
    let after_key = &rest["target_c".len()..];
    let eq = after_key.find('=').expect("target_c line has no '='");
    let before_eq = &after_key[..eq];
    let after_eq = after_key[eq + 1..].trim_start();
    let split = after_eq.find(char::is_whitespace).unwrap_or(after_eq.len());
    let trailing_comment = &after_eq[split..];
    format!("{indent}target_c{before_eq}= {value}{trailing_comment}")
}

pub struct PpdIface {
    pub state: SharedState,
}

/// `net.hadess.PowerProfiles` compatibility layer, so GNOME/KDE power widgets
/// keep working after `tlp-pd` is disabled.
#[zbus::interface(name = "net.hadess.PowerProfiles")]
impl PpdIface {
    #[zbus(property)]
    fn active_profile(&self) -> String {
        self.state
            .read()
            .unwrap_or_else(crate::lock::recover)
            .ppd_active()
    }

    #[zbus(property)]
    fn performance_degraded(&self) -> String {
        "none".to_string()
    }

    #[zbus(property)]
    fn profiles(&self) -> Vec<HashMap<String, OwnedValue>> {
        PPD_PROFILES
            .iter()
            .map(|profile| {
                HashMap::from([
                    (
                        "profile".to_string(),
                        OwnedValue::try_from(Value::from(profile.to_string()))
                            .expect("string is a valid value"),
                    ),
                    (
                        "driver".to_string(),
                        OwnedValue::try_from(Value::from("loq-power"))
                            .expect("string is a valid value"),
                    ),
                    (
                        "platform_driver".to_string(),
                        OwnedValue::try_from(Value::from("lenovo-wmi-gamezone"))
                            .expect("string is a valid value"),
                    ),
                ])
            })
            .collect()
    }

    #[zbus(property)]
    fn actions(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(property)]
    fn active_profile_holds(&self) -> Vec<HashMap<String, OwnedValue>> {
        self.state
            .read()
            .unwrap_or_else(crate::lock::recover)
            .holds
            .iter()
            .map(|hold| {
                HashMap::from([
                    (
                        "profile".to_string(),
                        OwnedValue::try_from(Value::from(hold.profile.clone()))
                            .expect("string is a valid value"),
                    ),
                    (
                        "reason".to_string(),
                        OwnedValue::try_from(Value::from(hold.reason.clone()))
                            .expect("string is a valid value"),
                    ),
                    (
                        "application_id".to_string(),
                        OwnedValue::try_from(Value::from(hold.application_id.clone()))
                            .expect("string is a valid value"),
                    ),
                ])
            })
            .collect()
    }

    /// Setting the property behaves like a one-shot profile request.
    #[zbus(property)]
    async fn set_active_profile(
        &self,
        profile: String,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Option<Header<'_>>,
    ) -> fdo::Result<()> {
        let Some(thermal) = ppd_to_thermal(&profile) else {
            return Err(fdo::Error::InvalidArgs(format!(
                "unknown profile {profile}"
            )));
        };

        authorize(conn, header.as_ref(), "org.loq.power.apply").await?;

        let request = ApplyRequest {
            platform: Some(thermal.to_string()),
            ..Default::default()
        };
        let response = self
            .state
            .read()
            .unwrap_or_else(crate::lock::recover)
            .apply_request(request);

        if !response.ok {
            return Err(fdo::Error::Failed(response.errors.join("; ")));
        }

        self.state
            .write()
            .unwrap_or_else(crate::lock::recover)
            .ppd_base = profile;

        let _ = publish(conn, &self.state).await;
        Ok(())
    }

    /// Hold `profile` until the returned cookie is released.
    async fn hold_profile(
        &self,
        profile: String,
        reason: String,
        application_id: String,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<u32> {
        if ppd_to_thermal(&profile).is_none() {
            return Err(fdo::Error::InvalidArgs(format!(
                "unknown profile {profile}"
            )));
        }
        authorize(conn, Some(&header), "org.loq.power.apply").await?;

        let cookie = self
            .state
            .write()
            .unwrap_or_else(crate::lock::recover)
            .hold_profile(&profile, &reason, &application_id);

        if let Some(response) = apply_ppd_effective(&self.state)
            && !response.ok
        {
            tracing::warn!(errors = ?response.errors, "cannot apply held profile");
        }

        let _ = publish(conn, &self.state).await;
        Ok(cookie)
    }

    /// Release a previously taken hold.
    async fn release_profile(
        &self,
        cookie: u32,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        authorize(conn, Some(&header), "org.loq.power.apply").await?;

        if !self
            .state
            .write()
            .unwrap_or_else(crate::lock::recover)
            .release_profile(cookie)
        {
            return Err(fdo::Error::InvalidArgs(format!(
                "unknown hold cookie {cookie}"
            )));
        }

        if let Some(response) = apply_ppd_effective(&self.state)
            && !response.ok
        {
            tracing::warn!(errors = ?response.errors, "cannot restore profile after hold");
        }

        let _ = publish(conn, &self.state).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thermal_target_edit_preserves_comments_and_other_keys() {
        const EXAMPLE: &str = "# working point (shown in the UI)\n\
[thermal]\n\
enabled = true\n\
target_c = 90        # keep the die near this\n\
hot_c = 92\n\
\n\
[profile.\"平衡\"]\n\
platform = \"balanced\"\n";
        let out = set_thermal_target_in(EXAMPLE, 85.0).unwrap();

        // Only the target line changed; every comment and key is intact.
        assert!(
            out.contains("# working point (shown in the UI)"),
            "header comment dropped:\n{out}"
        );
        assert!(
            out.contains("# keep the die near this"),
            "inline comment dropped:\n{out}"
        );
        assert!(out.contains("hot_c = 92"), "other key changed:\n{out}");
        assert!(
            out.contains("platform = \"balanced\""),
            "unrelated section changed:\n{out}"
        );
        assert!(
            out.contains("target_c = 85.0"),
            "target not rewritten:\n{out}"
        );
        assert!(
            !out.contains("target_c = 90 "),
            "old value still present:\n{out}"
        );
    }

    #[test]
    fn thermal_target_edit_creates_section_when_absent() {
        // No [thermal] section here; the helper must add one.
        const NO_THERMAL: &str = "# a minimal config without thermal\n\
[power]\n\
auto_switch = true\n";
        let out = set_thermal_target_in(NO_THERMAL, 80.0).unwrap();
        assert!(
            out.contains("[thermal]"),
            "missing section not created:\n{out}"
        );
        assert!(out.contains("target_c = 80.0"), "target not set:\n{out}");
        assert!(
            out.contains("auto_switch = true"),
            "unrelated key dropped:\n{out}"
        );
    }

    #[test]
    fn thermal_target_adds_decimal_to_whole_numbers() {
        // A bare integer would fail to parse back into the f64 field.
        let out = set_thermal_target_in("[thermal]\ntarget_c = 90\n", 90.0).unwrap();
        assert!(
            out.contains("target_c = 90.0"),
            "whole number not suffixed with .0:\n{out}"
        );
    }

    #[test]
    fn thermal_target_does_not_touch_similar_keys() {
        // `target_cooling` must be left alone; only `target_c` is rewritten.
        const CFG: &str = "[thermal]\ntarget_cooling = disabled\n";
        let out = set_thermal_target_in(CFG, 75.0).unwrap();
        assert!(
            out.contains("target_cooling = disabled"),
            "similar key altered:\n{out}"
        );
        assert!(out.contains("target_c = 75.0"), "target not set:\n{out}");
    }
}
