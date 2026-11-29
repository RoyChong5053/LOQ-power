use std::fs;
use std::path::Path;

use loq_core::Sysfs;
use loq_core::profile::{self, Profile};
use loq_core::request::CpuRequest;

fn write(root: &Path, path: &str, content: &str) {
    let full = root.join(path.trim_start_matches('/'));
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, content).unwrap();
}

fn cpufreq_tree(root: &Path) {
    let base = "/sys/devices/system/cpu/cpu0/cpufreq";
    write(root, &format!("{base}/scaling_governor"), "performance\n");
    write(
        root,
        &format!("{base}/scaling_available_governors"),
        "performance powersave\n",
    );
    write(
        root,
        &format!("{base}/energy_performance_preference"),
        "performance\n",
    );
    write(
        root,
        &format!("{base}/energy_performance_available_preferences"),
        "performance\n",
    );
    write(root, &format!("{base}/scaling_min_freq"), "1800000\n");
    write(root, &format!("{base}/scaling_max_freq"), "4000000\n");
    write(root, &format!("{base}/cpuinfo_min_freq"), "411505\n");
    write(root, &format!("{base}/cpuinfo_max_freq"), "4553983\n");
    write(root, "/sys/devices/system/cpu/cpufreq/boost", "1\n");
}

#[test]
fn drops_epp_values_the_kernel_does_not_support() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    cpufreq_tree(root);

    let profile = Profile {
        thermal_mode: Some("low-power".to_string()),
        cpu: Some(CpuRequest {
            governor: Some("powersave".to_string()),
            epp: Some("power".to_string()),
            min_khz: Some(100_000),
            max_khz: Some(9_000_000),
            boost: Some(true),
        }),
        ..Default::default()
    };

    let resolved = profile::resolve(&Sysfs::with_root(root), &profile);
    let cpu = resolved.request.cpu.unwrap();

    // `powersave` is available, so it is kept.
    assert_eq!(cpu.governor.as_deref(), Some("powersave"));
    // `power` is not available on the fake (AC) tree, so it is dropped.
    assert_eq!(cpu.epp, None);
    // Frequencies are clamped to the hardware range.
    assert_eq!(cpu.min_khz, Some(411_505));
    assert_eq!(cpu.max_khz, Some(4_553_983));

    assert!(
        resolved
            .warnings
            .iter()
            .any(|warning| warning.contains("EPP power")),
        "warnings: {:?}",
        resolved.warnings
    );
    assert!(
        resolved
            .warnings
            .iter()
            .any(|warning| warning.contains("minimum frequency")),
        "warnings: {:?}",
        resolved.warnings
    );
}

#[test]
fn drops_unknown_governors_with_a_warning() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    cpufreq_tree(root);

    let profile = Profile {
        cpu: Some(CpuRequest {
            governor: Some("schedutil".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let resolved = profile::resolve(&Sysfs::with_root(root), &profile);
    assert_eq!(resolved.request.cpu.unwrap().governor, None);
    assert!(
        resolved
            .warnings
            .iter()
            .any(|warning| warning.contains("schedutil")),
        "warnings: {:?}",
        resolved.warnings
    );
}

#[test]
fn shipped_example_config_parses() {
    // Regression: bare non-ASCII TOML keys (`[profile.省电]`) are invalid and
    // made the daemon fail at startup. Keep the example loadable.
    let file: profile::ProfileFile =
        toml::from_str(include_str!("../../../packaging/profiles.toml")).unwrap();

    assert!(file.power.auto_switch);
    assert_eq!(file.power.ac, "平衡");
    assert!(file.thermal.enabled);
    assert_eq!(file.thermal.floor_khz, 2_800_000);
    assert!(file.profile.contains_key("平衡"));
    assert!(file.profile.contains_key("省电"));
    assert_eq!(
        file.profile["平衡"].cpu.as_ref().unwrap().max_khz,
        Some(4_000_000)
    );
}

#[test]
fn auto_switch_defaults_on() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("profiles.toml");
    fs::write(&path, "[profile.\"测试\"]\nplatform = \"balanced\"\n").unwrap();

    let file = profile::ProfileFile::load(&path).unwrap();
    assert!(file.power.auto_switch, "auto_switch must default to true");

    fs::write(
        &path,
        "[power]\nauto_switch = false\n\n[profile.\"测试\"]\nplatform = \"balanced\"\n",
    )
    .unwrap();
    let file = profile::ProfileFile::load(&path).unwrap();
    assert!(!file.power.auto_switch);
}
