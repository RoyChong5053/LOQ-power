use serde::Serialize;

use crate::error::{Error, Result};
use crate::sysfs::Sysfs;
use crate::write::{self, WriteReport, write_tolerant};

#[derive(Debug, Clone, Default, Serialize)]
pub struct BatteryInfo {
    pub name: String,
    pub capacity: Option<i64>,
    pub status: Option<String>,
    pub voltage_v: Option<f64>,
    pub energy_now_wh: Option<f64>,
    pub energy_full_wh: Option<f64>,
    pub energy_full_design_wh: Option<f64>,
    pub power_w: Option<f64>,
    pub cycle_count: Option<i64>,
    pub charge_type: Option<String>,
    pub charge_types: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PowerSupplyInfo {
    pub batteries: Vec<BatteryInfo>,
    pub ac_online: Option<bool>,
    pub ac_name: Option<String>,
}

/// Parse `"Fast Standard [Long_Life]"` into `(Some("Long_Life"), [Fast, Standard, Long_Life])`.
pub fn parse_charge_types(value: &str) -> (Option<String>, Vec<String>) {
    let mut current = None;
    let mut choices = Vec::new();

    for token in value.split_whitespace() {
        if let Some(stripped) = token.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
            current = Some(stripped.to_string());
            choices.push(stripped.to_string());
        } else {
            choices.push(token.to_string());
        }
    }

    (current, choices)
}

fn read_battery(fs: &Sysfs, name: &str) -> BatteryInfo {
    let base = format!("/sys/class/power_supply/{name}");
    let charge_types_raw = fs.read(&format!("{base}/charge_types"));
    let (charge_type, charge_types) = charge_types_raw
        .as_deref()
        .map(parse_charge_types)
        .unwrap_or_default();

    BatteryInfo {
        name: name.to_string(),
        capacity: fs.read_i64(&format!("{base}/capacity")),
        status: fs.read(&format!("{base}/status")),
        voltage_v: fs
            .read_f64(&format!("{base}/voltage_now"))
            .map(|value| value / 1_000_000.0),
        energy_now_wh: fs
            .read_f64(&format!("{base}/energy_now"))
            .map(|value| value / 1_000_000.0),
        energy_full_wh: fs
            .read_f64(&format!("{base}/energy_full"))
            .map(|value| value / 1_000_000.0),
        energy_full_design_wh: fs
            .read_f64(&format!("{base}/energy_full_design"))
            .map(|value| value / 1_000_000.0),
        power_w: fs
            .read_f64(&format!("{base}/power_now"))
            .map(|value| value / 1_000_000.0),
        cycle_count: fs.read_i64(&format!("{base}/cycle_count")),
        charge_type,
        charge_types,
    }
}

pub fn detect(fs: &Sysfs) -> PowerSupplyInfo {
    let mut batteries = Vec::new();
    let mut ac_online = None;
    let mut ac_name = None;

    for entry in fs.list_dir("/sys/class/power_supply") {
        let base = format!("/sys/class/power_supply/{entry}");
        match fs.read(&format!("{base}/type")).as_deref() {
            Some("Battery") => batteries.push(read_battery(fs, &entry)),
            Some("Mains") => {
                ac_name = Some(entry.clone());
                ac_online = fs.read(&format!("{base}/online")).map(|value| value == "1");
            }
            _ => {}
        }
    }

    PowerSupplyInfo {
        batteries,
        ac_online,
        ac_name,
    }
}

/// First battery reported by the kernel.
pub fn primary(fs: &Sysfs) -> Option<BatteryInfo> {
    detect(fs).batteries.into_iter().next()
}

/// Change the battery charge type (`Fast`, `Standard`, `Long_Life`).
///
/// The kernel echoes the full choice list with the active entry in brackets,
/// so validation runs against the parsed list and the readback check uses
/// [`write::current_choice`].
pub fn set_charge_type(
    fs: &Sysfs,
    battery: &str,
    charge_type: &str,
    dry_run: bool,
) -> Result<WriteReport> {
    let base = format!("/sys/class/power_supply/{battery}");
    let path = format!("{base}/charge_types");

    let Some(raw) = fs.read(&path) else {
        return Err(Error::NotFound(format!(
            "{path} (battery charge limits may only support charge_control_end_threshold)"
        )));
    };

    let (_, choices) = parse_charge_types(&raw);
    if !choices
        .iter()
        .any(|choice| choice.eq_ignore_ascii_case(charge_type))
    {
        return Err(Error::InvalidValue(format!(
            "unknown charge type {charge_type}; expected one of {}",
            choices.join(", ")
        )));
    }

    let canonical = choices
        .iter()
        .find(|choice| choice.eq_ignore_ascii_case(charge_type))
        .cloned()
        .unwrap_or_else(|| charge_type.to_string());

    write::write_verified(fs, &path, &canonical, dry_run, write::current_choice)
}

/// Pick a different charge type to write first when re-syncing the EC.
///
/// On buggy ideapad/lenovo_wmi firmware a write equal to the current value is
/// ignored, so we move to a *different* type to make the EC re-latch before
/// returning to the requested one. A `Fast` (no-limit) type is avoided as the
/// intermediate when another type exists, so the battery does not briefly
/// float to 100%.
pub fn resync_intermediate<'a>(choices: &'a [String], target: &'a str) -> Option<&'a str> {
    choices
        .iter()
        .map(String::as_str)
        .find(|choice| !choice.eq_ignore_ascii_case(target) && !choice.eq_ignore_ascii_case("Fast"))
        .or_else(|| {
            choices
                .iter()
                .map(String::as_str)
                .find(|choice| !choice.eq_ignore_ascii_case(target))
        })
}

/// Set the charge type, forcing the EC to re-apply its limit.
///
/// This is the fix for the ideapad/lenovo charge-type bug (TLP issue #886):
/// it writes a different type first so the firmware re-latches, then writes
/// the requested type and verifies it. When there is no other type to switch
/// to it falls back to a single verified write.
pub fn set_charge_type_resync(
    fs: &Sysfs,
    battery: &str,
    charge_type: &str,
    dry_run: bool,
) -> Result<WriteReport> {
    let base = format!("/sys/class/power_supply/{battery}");
    let path = format!("{base}/charge_types");

    let Some(raw) = fs.read(&path) else {
        return Err(Error::NotFound(format!(
            "{path} (battery charge limits may only support charge_control_end_threshold)"
        )));
    };

    let (_, choices) = parse_charge_types(&raw);
    if !choices
        .iter()
        .any(|choice| choice.eq_ignore_ascii_case(charge_type))
    {
        return Err(Error::InvalidValue(format!(
            "unknown charge type {charge_type}; expected one of {}",
            choices.join(", ")
        )));
    }

    if let Some(intermediate) = resync_intermediate(&choices, charge_type) {
        // The intermediate only needs to move the firmware off its current
        // value; we do not verify it (it is transient).
        let _ = write_tolerant(fs, &path, intermediate, dry_run);
    }

    let canonical = choices
        .iter()
        .find(|choice| choice.eq_ignore_ascii_case(charge_type))
        .cloned()
        .unwrap_or_else(|| charge_type.to_string());

    write::write_verified(fs, &path, &canonical, dry_run, write::current_choice)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!(
            "loq-battery-test-{tag}-{pid}-{n}",
            pid = std::process::id(),
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn write(root: &Path, relative: &str, contents: &str) {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    fn battery_fs(charge_types: &str) -> Sysfs {
        let root = unique_root("bat");
        write(&root, "sys/class/power_supply/BAT1/type", "Battery");
        write(&root, "sys/class/power_supply/BAT1/status", "Charging");
        write(
            &root,
            "sys/class/power_supply/BAT1/charge_types",
            charge_types,
        );
        Sysfs::with_root(root)
    }

    #[test]
    fn resync_prefers_a_non_fast_intermediate() {
        let choices = ["Fast", "Standard", "Long_Life"].map(String::from);
        // Fast would float to 100%, so pick Long_Life as the stepping stone.
        assert_eq!(resync_intermediate(&choices, "Standard"), Some("Long_Life"));
        assert_eq!(resync_intermediate(&choices, "Fast"), Some("Standard"));
        assert_eq!(resync_intermediate(&choices, "Long_Life"), Some("Standard"));
    }

    #[test]
    fn resync_falls_back_to_any_other_type() {
        // With only Fast + Standard, Fast is still the only stepping stone.
        let choices = ["Fast", "Standard"].map(String::from);
        assert_eq!(resync_intermediate(&choices, "Standard"), Some("Fast"));
        assert_eq!(resync_intermediate(&choices, "Fast"), Some("Standard"));
    }

    #[test]
    fn resync_writes_intermediate_then_target() {
        let fs = battery_fs("Fast [Standard] Long_Life");
        let path = "sys/class/power_supply/BAT1/charge_types";
        assert_eq!(fs.read(path).unwrap(), "Fast [Standard] Long_Life");

        let report = set_charge_type_resync(&fs, "BAT1", "Standard", false).unwrap();
        assert!(report.verified);

        // The intermediate was non-Fast and the final write landed on target.
        assert_eq!(fs.read(path).unwrap(), "Standard");
        assert_eq!(report.value, "Standard");
        // Report shows the toggle (previous is the intermediate, not target).
        assert_ne!(report.previous.as_deref(), Some("Standard"));
    }

    #[test]
    fn resync_dry_run_writes_nothing_but_reports_target() {
        let fs = battery_fs("Fast [Standard] Long_Life");
        let path = "sys/class/power_supply/BAT1/charge_types";

        let report = set_charge_type_resync(&fs, "BAT1", "Standard", true).unwrap();
        assert!(report.dry_run);
        // Preview leaves the file untouched.
        assert_eq!(fs.read(path).unwrap(), "Fast [Standard] Long_Life");
    }
}
