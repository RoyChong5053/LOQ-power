// Central English string table. Keeping UI text here (instead of inlining it
// across components) makes the copy auditable and leaves room for i18n later.
// Hardware/kernel tokens (`Fast`, `Long_Life`, `low-power`, `custom`, NVMe
// `auto`/`on`, PCIe ASPM choices, sysfs names, profile identifiers) are NOT
// translated; only human-readable labels are.

export const S = {
  app: "LOQ Power",
  brandPower: "Power",

  // Navigation
  nav: {
    power: "Power",
    battery: "Battery",
    system: "System",
    ec: "EC Browser",
  },

  // Shared
  refresh: "Refresh",
  reading: "Reading…",
  dismiss: "Dismiss",
  apply: "Apply",
  preview: "Preview",
  restore: "Restore",
  applying: "Applying…",
  writing: "Writing…",
  processing: "Working…",
  set: "Set",
  unknown: "unknown",
  notRunning: "not running",
  running: "running",
  stopped: "stopped",
  notInstalled: "not installed",
  none: "—",

  // Status labels
  thermal: {
    "low-power": "Low Power",
    balanced: "Balanced",
    performance: "Performance",
    "max-power": "Max Power",
    custom: "Custom (EC-writable)",
  } as Record<string, string>,

  profile: {
    // Display-only mapping; identifiers on disk stay unchanged.
    "省电": "Power Saver",
    "平衡": "Balanced",
    "性能": "Performance",
    "自定义": "Custom",
    "Power Saver": "Power Saver",
    Balanced: "Balanced",
    Performance: "Performance",
    Custom: "Custom",
    "Max Power": "Max Power",
    "极速": "Max Power",
  } as Record<string, string>,

  // Battery charge type (kernel token -> label)
  chargeType: {
    Fast: "Fast",
    Standard: "Standard",
    Long_Life: "Maximum lifespan (80%)",
  } as Record<string, string>,

} as const;

export function profileLabel(name: string): string {
  return S.profile[name] ?? name;
}

export function thermalLabel(mode: string | null | undefined): string {
  if (!mode) return S.none;
  return S.thermal[mode] ?? mode;
}

export function chargeTypeLabel(type: string): string {
  return S.chargeType[type] ?? type;
}
