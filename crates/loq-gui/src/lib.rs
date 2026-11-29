use loq_core::Capabilities;
use zbus::Connection;

const SERVICE: &str = "org.loq.Power1";
const PATH: &str = "/org/loq/Power1";
const INTERFACE: &str = "org.loq.Power1";

/// Return the full read-only capability manifest.
#[tauri::command]
fn get_capabilities() -> Capabilities {
    loq_core::probe()
}

/// Return the crate version so the UI can display it.
#[tauri::command]
fn get_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

async fn daemon_connection() -> Result<Connection, String> {
    Connection::system()
        .await
        .map_err(|error| format!("cannot connect to system bus: {error}"))
}

async fn name_has_owner(connection: &Connection, name: &str) -> Result<bool, String> {
    let reply = connection
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "NameHasOwner",
            &(name,),
        )
        .await
        .map_err(|error| format!("cannot query bus name: {error}"))?;

    reply
        .body()
        .deserialize::<bool>()
        .map_err(|error| format!("cannot parse bus reply: {error}"))
}

/// JSON snapshot from `loq-powerd`, or `null` when the daemon is not running.
#[tauri::command]
async fn get_daemon_state() -> Result<Option<serde_json::Value>, String> {
    let connection = daemon_connection().await?;
    if !name_has_owner(&connection, SERVICE).await? {
        return Ok(None);
    }

    let reply = connection
        .call_method(Some(SERVICE), PATH, Some(INTERFACE), "GetState", &())
        .await
        .map_err(|error| format!("cannot read daemon state: {error}"))?;

    let raw: String = reply
        .body()
        .deserialize()
        .map_err(|error| format!("cannot parse daemon state: {error}"))?;

    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|error| format!("daemon returned invalid JSON: {error}"))
}

/// Apply an `ApplyRequest` through the daemon. Polkit may prompt the user.
#[tauri::command]
async fn apply_request(request_json: String) -> Result<serde_json::Value, String> {
    let connection = daemon_connection().await?;
    if !name_has_owner(&connection, SERVICE).await? {
        return Err("loq-powerd is not running; start the daemon first".to_string());
    }

    // Fail early on malformed input so the user gets a clear message.
    serde_json::from_str::<loq_core::ApplyRequest>(&request_json)
        .map_err(|error| format!("invalid request format: {error}"))?;

    let reply = connection
        .call_method(
            Some(SERVICE),
            PATH,
            Some(INTERFACE),
            "Apply",
            &(request_json.as_str(),),
        )
        .await
        .map_err(|error| format!("apply failed: {error}"))?;

    let raw: String = reply
        .body()
        .deserialize()
        .map_err(|error| format!("cannot parse daemon reply: {error}"))?;

    serde_json::from_str(&raw).map_err(|error| format!("daemon returned invalid JSON: {error}"))
}

/// Change the battery charge type (`Fast`, `Standard`, `Long_Life`).
///
/// `Long_Life` caps charging at ~80%. Routed through the daemon's dedicated
/// `SetChargeType` method, which re-asserts (re-latches) the limit on
/// ideapad/lenovo_wmi firmware that ignores a matching write (TLP #886), so
/// the charge-to-80% feature actually takes effect. Polkit may prompt.
#[tauri::command]
async fn set_charge_type(charge_type: String) -> Result<serde_json::Value, String> {
    call_json("SetChargeType", &(charge_type,)).await
}

/// Live power-saving state (WiFi, USB, PCIe ASPM, NVMe, audio, NMI).
#[tauri::command]
async fn get_power_saving() -> Result<serde_json::Value, String> {
    call_json("GetPowerSaving", &()).await
}

/// Write power-saving settings directly.
#[tauri::command]
async fn set_power_saving(
    settings: serde_json::Value,
    dry_run: bool,
) -> Result<serde_json::Value, String> {
    let json = serde_json::to_string(&settings).map_err(|error| error.to_string())?;
    call_json("SetPowerSaving", &(json, dry_run)).await
}

/// Profile names and the AC/battery mapping.
#[tauri::command]
async fn get_profiles() -> Result<serde_json::Value, String> {
    call_json("GetProfiles", &()).await
}

/// Apply a named profile through the daemon.
#[tauri::command]
async fn apply_profile(name: String, dry_run: bool) -> Result<serde_json::Value, String> {
    call_json("ApplyProfile", &(name, dry_run)).await
}

/// Set the thermal working-point target (°C). The daemon persists it and the
/// running governor re-anchors on its next sample.
#[tauri::command]
async fn set_thermal_target(target_c: f64) -> Result<serde_json::Value, String> {
    call_json("SetThermalTarget", &(target_c,)).await
}

/// TLP hand-over status (includes the rollback record check).
#[tauri::command]
async fn get_takeover_status() -> Result<serde_json::Value, String> {
    call_json("GetTakeoverStatus", &()).await
}

/// Disable TLP and start LOQ Power. Polkit prompts for the takeover action.
#[tauri::command]
async fn takeover(import: bool, force: bool) -> Result<serde_json::Value, String> {
    call_json("Takeover", &(import, force)).await
}

/// Give power management back to TLP; the daemon stops itself afterwards.
#[tauri::command]
async fn restore_tlp() -> Result<serde_json::Value, String> {
    call_json("RestoreTlp", &()).await
}

async fn call_json<R>(method: &str, body: &R) -> Result<serde_json::Value, String>
where
    R: serde::ser::Serialize + zbus::zvariant::DynamicType,
{
    let connection = daemon_connection().await?;
    if !name_has_owner(&connection, SERVICE).await? {
        return Err("loq-powerd is not running; start the daemon first".to_string());
    }

    let reply = connection
        .call_method(Some(SERVICE), PATH, Some(INTERFACE), method, body)
        .await
        .map_err(|error| format!("{method} failed: {error}"))?;

    let raw: String = reply
        .body()
        .deserialize()
        .map_err(|error| format!("cannot parse daemon reply: {error}"))?;

    serde_json::from_str(&raw).map_err(|error| format!("daemon returned invalid JSON: {error}"))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            get_capabilities,
            get_version,
            get_daemon_state,
            apply_request,
            get_profiles,
            apply_profile,
            set_charge_type,
            set_thermal_target,
            get_power_saving,
            set_power_saving,
            get_takeover_status,
            takeover,
            restore_tlp
        ])
        .run(tauri::generate_context!())
        .expect("failed to start LOQ Power");
}
