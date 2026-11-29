<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import type { Capabilities, FanCurve } from "./lib/types";
  import { S, profileLabel, thermalLabel, chargeTypeLabel } from "./lib/strings";
  import FanPage from "./lib/pages/FanPage.svelte";
  import BatteryPage from "./lib/pages/BatteryPage.svelte";

  type Tab = "dashboard" | "power" | "fan" | "battery" | "saving" | "system" | "ec";

  type CurveGroup = "fan1_pwm" | "fan2_pwm" | "cpu_temp" | "gpu_temp" | "ic_temp";

  interface ThermalState {
    enabled: boolean;
    governing: boolean;
    target_c: number;
    temp_c: number | null;
    smoothed_c: number | null;
    index: number;
    cap_khz: number | null;
    base_khz: number | null;
  }

  interface DaemonState {
    active_profile: string;
    power_source: string;
    thermal_mode: string;
    ppd_profile: string;
    holds: number;
    standby: boolean;
    thermal?: ThermalState | null;
  }

  interface PowerSavingState {
    wifi_interface: string | null;
    wifi_power_save: boolean | null;
    usb_autosuspend_devices: number;
    usb_autosuspend_enabled: number;
    pcie_aspm: string | null;
    pcie_aspm_choices: string[];
    nmi_watchdog: boolean | null;
    nvme_runtime_pm: string[];
    audio_power_save: boolean | null;
  }

  interface SavingDraft {
    wifi: boolean;
    usb: boolean;
    aspm: string;
    nmi: boolean;
    nvme: string;
    audio: boolean;
  }

  interface ProfileState {
    names: string[];
    active_profile: string;
    ac: string;
    battery: string;
    auto_switch: boolean;
  }

  interface TakeoverStatus {
    taken_over: boolean;
    rollback_available: boolean;
    tlp: {
      installed: boolean;
      service_active: boolean | null;
      pd_active: boolean | null;
      config_files: string[];
    };
  }

  interface TakeoverReport {
    dry_run: boolean;
    steps: { action: string; ok: boolean; detail: string }[];
    notes: string[];
    errors: string[];
  }

  interface ApplyResponse {
    ok: boolean;
    dry_run: boolean;
    writes: { target: string; previous: string | null; value: string; verified: boolean }[];
    skipped: string[];
    errors: string[];
    warnings?: string[];
  }

  let tab = $state<Tab>("dashboard");
  let capabilities = $state<Capabilities | null>(null);
  let daemon = $state<DaemonState | null>(null);
  let daemonChecked = $state(false);
  let loading = $state(true);
  let busy = $state(false);
  let error = $state("");
  let notice = $state("");
  let noticeKind = $state<"ok" | "error" | "info">("info");
  let version = $state("");

  let ecDraft = $state<Record<string, number>>({});
  let platformTarget = $state("");
  let dirty = $state(false);
  let takeoverStatus = $state<TakeoverStatus | null>(null);
  let wizardBusy = $state(false);
  let profiles = $state<ProfileState | null>(null);
  let powerSaving = $state<PowerSavingState | null>(null);
  let savingDraft = $state<SavingDraft | null>(null);
  let curveDraft = $state<FanCurve | null>(null);
  let cpuDraft = $state<
    { governor: string; epp: string; maxMhz: number; boost: boolean } | null
  >(null);
  let thermalTargetDraft = $state<number | null>(null);

  async function refresh(silent = false) {
    if (!silent) loading = true;
    error = "";
    try {
      const next = await invoke<Capabilities>("get_capabilities");
      capabilities = next;

      if (!dirty || !silent) {
        const draft: Record<string, number> = {};
        for (const attribute of next.ec.attributes) {
          draft[attribute.name] = attribute.current ?? attribute.min ?? 0;
        }
        ecDraft = draft;
        platformTarget = next.platform.current ?? "";
        dirty = false;
        curveDraft = next.legion.fan_curve ? structuredClone(next.legion.fan_curve) : null;
        cpuDraft = {
          governor: next.cpu.governor ?? "",
          epp: next.cpu.epp ?? "",
          maxMhz: Math.round((next.cpu.scaling_max_khz ?? next.cpu.cpuinfo_max_khz ?? 4000000) / 1000),
          boost: next.cpu.boost ?? true,
        };
      }
    } catch (reason) {
      error = String(reason);
    } finally {
      loading = false;
    }
  }

  async function loadDaemon() {
    try {
      daemon = await invoke<DaemonState | null>("get_daemon_state");
      thermalTargetDraft = daemon?.thermal?.target_c ?? null;
    } catch (reason) {
      daemon = null;
      error = String(reason);
    } finally {
      daemonChecked = true;
    }
  }

  async function loadProfiles() {
    try {
      profiles = await invoke<ProfileState>("get_profiles");
    } catch {
      profiles = null;
    }
  }

  async function applyProfile(name: string) {
    if (!profiles || name === profiles.active_profile) return;
    busy = true;
    notice = "";
    try {
      const response = await invoke<ApplyResponse>("apply_profile", { name, dryRun: false });
      if (response.ok) {
        noticeKind = "ok";
        notice = `Switched to profile "${profileLabel(name)}".`;
        appendWarnings(response);
        await refresh();
        await loadDaemon();
        await loadProfiles();
      } else {
        noticeKind = "error";
        notice = `Switch failed: ${response.errors.join("; ")}`;
      }
    } catch (reason) {
      noticeKind = "error";
      notice = String(reason);
    } finally {
      busy = false;
    }
  }

  function appendWarnings(response: ApplyResponse): void {
    if (response.warnings && response.warnings.length > 0) {
      notice += ` Hint: ${response.warnings.join("; ")}`;
    }
  }

  function draftFromSaving(state: PowerSavingState): SavingDraft {
    return {
      wifi: state.wifi_power_save === true,
      usb: state.usb_autosuspend_devices > 0 && state.usb_autosuspend_enabled > 0,
      aspm: state.pcie_aspm ?? state.pcie_aspm_choices[0] ?? "default",
      nmi: state.nmi_watchdog !== false,
      nvme: state.nvme_runtime_pm[0] ?? "on",
      audio: state.audio_power_save === true,
    };
  }

  async function loadPowerSaving() {
    try {
      powerSaving = await invoke<PowerSavingState>("get_power_saving");
      savingDraft = draftFromSaving(powerSaving);
    } catch {
      powerSaving = null;
      savingDraft = null;
    }
  }

  async function applyPowerSaving(dryRun: boolean) {
    if (!savingDraft) return;
    busy = true;
    notice = "";
    try {
      const response = await invoke<ApplyResponse>("set_power_saving", {
        settings: {
          wifi_power_save: savingDraft.wifi,
          usb_autosuspend: savingDraft.usb,
          pcie_aspm: savingDraft.aspm,
          nmi_watchdog: savingDraft.nmi,
          nvme_runtime_pm: savingDraft.nvme,
          audio_power_save: savingDraft.audio,
        },
        dryRun,
      });
      if (response.ok) {
        noticeKind = "ok";
        notice = dryRun
          ? `Preview: ${response.writes.length} changes, ${response.skipped.length} skipped.`
          : `Applied ${response.writes.length} power-saving settings.`;
        appendWarnings(response);
        if (!dryRun) await loadPowerSaving();
      } else {
        noticeKind = "error";
        notice = `Failed: ${response.errors.join("; ")}`;
      }
    } catch (reason) {
      noticeKind = "error";
      notice = String(reason);
    } finally {
      busy = false;
    }
  }

  async function loadTakeover() {
    try {
      takeoverStatus = await invoke<TakeoverStatus>("get_takeover_status");
    } catch {
      takeoverStatus = null;
    }
  }

  onMount(async () => {
    try {
      version = await invoke<string>("get_version");
    } catch {
      version = "";
    }
    await refresh();
    await loadDaemon();
    await loadProfiles();
    await loadPowerSaving();
    await loadTakeover();
  });

  $effect(() => {
    const id = setInterval(() => {
      if (tab === "dashboard") {
        refresh(true);
        loadDaemon();
        loadProfiles();
      }
    }, 4000);
    return () => clearInterval(id);
  });

  function number(value: number | null | undefined, digits = 0): string {
    if (value === null || value === undefined || Number.isNaN(value)) return S.none;
    return value.toFixed(digits);
  }

  function battery() {
    return capabilities?.power_supply.batteries[0] ?? null;
  }

  function acLabel(): string {
    const ac = capabilities?.power_supply.ac_online;
    if (ac === true) return "AC connected";
    if (ac === false) return "On battery";
    return S.unknown;
  }

  function daemonLabel(): string {
    if (!daemonChecked) return "checking…";
    return daemon ? "running" : "not running";
  }

  function tlpLabel(): string {
    if (!capabilities?.tlp.installed) return S.notInstalled;
    return capabilities.tlp.service_active ? S.running : S.stopped;
  }

  function chargeLabel(): string {
    const type = battery()?.charge_type;
    return type ? chargeTypeLabel(type) : S.none;
  }

  function fanSpeed(): string {
    const fan = capabilities?.hwmon
      .flatMap((device) => device.fans)
      .find((sensor) => sensor.label.toLowerCase().includes("fan"));
    return fan ? `${number(fan.value)} RPM` : S.none;
  }

  function cpuTemp(): string {
    const preferred = capabilities?.hwmon.find((device) => device.name === "k10temp");
    const sensor = preferred?.temperatures[0];
    return sensor ? `${number(sensor.value, 1)} °C` : S.none;
  }

  function fanMode(): number | null {
    const raw = capabilities?.ideapad.attributes.find((attribute) => attribute.name === "fan_mode")?.value;
    if (raw === null || raw === undefined) return null;
    const parsed = Number.parseInt(raw, 10);
    return Number.isNaN(parsed) ? null : parsed;
  }

  function kbdBrightness(): number {
    const led = capabilities?.leds.find((entry) => entry.name.includes("kbd_backlight"));
    return led?.brightness ?? 0;
  }

  function kbdMax(): number {
    const led = capabilities?.leds.find((entry) => entry.name.includes("kbd_backlight"));
    return led?.max_brightness ?? 2;
  }

  function markDirty() {
    dirty = true;
  }

  function formatResponse(response: ApplyResponse): void {
    if (response.ok) {
      const writes = response.writes.length;
      const skipped = response.skipped.length;
      noticeKind = "ok";
      notice = response.dry_run
        ? `Preview OK: will write ${writes}${skipped ? `, skip ${skipped}` : ""}.`
        : `Applied ${writes}${skipped ? `, skipped ${skipped}` : ""}.`;
    } else {
      noticeKind = "error";
      notice = `Failed: ${response.errors.join("; ")}`;
    }
    appendWarnings(response);
  }

  function resetDrafts() {
    if (!capabilities) return;
    const draft: Record<string, number> = {};
    for (const attribute of capabilities.ec.attributes) {
      draft[attribute.name] = attribute.current ?? attribute.min ?? 0;
    }
    ecDraft = draft;
    platformTarget = capabilities.platform.current ?? "";
    dirty = false;
  }

  function buildRequest(dryRun: boolean) {
    if (!capabilities) return null;
    const ec: Record<string, number> = {};
    for (const attribute of capabilities.ec.attributes) {
      const value = ecDraft[attribute.name];
      if (value !== undefined && value !== attribute.current) {
        ec[attribute.name] = value;
      }
    }

    const request: Record<string, unknown> = { dry_run: dryRun };
    if (Object.keys(ec).length > 0) request.ec = ec;
    if (platformTarget && platformTarget !== capabilities.platform.current) {
      request.platform = platformTarget;
    }
    return request;
  }

  async function applyEc(dryRun: boolean) {
    const request = buildRequest(dryRun);
    if (!request) return;
    if (Object.keys(request).length === 1) {
      noticeKind = "info";
      notice = "No changes to apply.";
      return;
    }
    await send(request);
  }

  function formatTakeover(report: TakeoverReport, verb: string): void {
    const failed = report.errors.length > 0;
    noticeKind = failed ? "error" : "ok";
    const steps = report.steps.map((step) => `${step.ok ? "✓" : "×"} ${step.action}`).join("; ");
    notice = failed ? `${verb} failed: ${report.errors.join("; ")}` : `${verb} complete: ${steps}`;
    if (report.notes.length > 0) {
      notice += ` (${report.notes.join("; ")})`;
    }
  }

  async function startTakeover() {
    if (
      !confirm(
        "Takeover will stop and disable TLP (tlp.service / tlp-pd.service), import TLP configuration and start loq-powerd.\n\nContinue?",
      )
    ) {
      return;
    }
    wizardBusy = true;
    notice = "";
    try {
      const report = await invoke<TakeoverReport>("takeover", { import: true, force: false });
      formatTakeover(report, "TLP takeover");
      await refresh();
      await loadDaemon();
      await loadTakeover();
    } catch (reason) {
      noticeKind = "error";
      notice = String(reason);
    } finally {
      wizardBusy = false;
    }
  }

  async function restoreTlp() {
    if (!confirm("Disable loq-powerd and restore the pre-takeover TLP state.\n\nContinue?")) return;
    wizardBusy = true;
    notice = "";
    try {
      const report = await invoke<TakeoverReport>("restore_tlp");
      formatTakeover(report, "TLP restore");
      await refresh();
      await loadDaemon();
      await loadTakeover();
    } catch (reason) {
      noticeKind = "error";
      notice = String(reason);
    } finally {
      wizardBusy = false;
    }
  }

  async function send(request: Record<string, unknown>) {
    busy = true;
    notice = "";
    try {
      const response = await invoke<ApplyResponse>("apply_request", {
        requestJson: JSON.stringify(request),
      });
      formatResponse(response);
      if (response.ok && !response.dry_run) {
        await refresh();
        await loadDaemon();
      }
    } catch (reason) {
      noticeKind = "error";
      notice = String(reason);
    } finally {
      busy = false;
    }
  }

  async function setFanMode(mode: number, label: string) {
    if ((mode === 2 || mode === 4) && !confirm(`Fan mode "${label}" is noticeably louder. Switch anyway?`)) {
      return;
    }
    await send({ ideapad: { fan_mode: mode } });
  }

  // Battery charge type. `Long_Life` = ~80% cap. Routed through the daemon's
  // dedicated SetChargeType so the limit is re-asserted (re-latched) on
  // firmware that ignores a matching write.
  async function setChargeType(type: string) {
    busy = true;
    notice = "";
    try {
      const response = await invoke<ApplyResponse>("set_charge_type", { chargeType: type });
      formatResponse(response);
      if (response.ok) {
        await refresh();
        await loadDaemon();
      }
    } catch (reason) {
      noticeKind = "error";
      notice = String(reason);
    } finally {
      busy = false;
    }
  }

  // Thermal working-point target (°C). Kept within a sane range; the daemon
  // persists it and re-anchors the governor, so this just nudges the draft.
  const TARGET_MIN = 50;
  const TARGET_MAX = 99;

  async function applyThermalTarget() {
    if (thermalTargetDraft === null || Number.isNaN(thermalTargetDraft)) return;
    const target = Math.min(TARGET_MAX, Math.max(TARGET_MIN, Math.round(thermalTargetDraft)));
    busy = true;
    notice = "";
    try {
      const response = await invoke<{ ok: boolean; target_c: number }>(
        "set_thermal_target",
        { targetC: target },
      );
      if (response.ok) {
        noticeKind = "ok";
        notice = `Thermal target set to ${number(target, 0)} °C.`;
        thermalTargetDraft = target;
        await loadDaemon();
      }
    } catch (reason) {
      noticeKind = "error";
      notice = String(reason);
    } finally {
      busy = false;
    }
  }

  function cpuMinMhz(): number {
    return Math.round((capabilities?.cpu.cpuinfo_min_khz ?? 400000) / 1000);
  }

  function cpuMaxMhz(): number {
    return Math.round((capabilities?.cpu.cpuinfo_max_khz ?? 5000000) / 1000);
  }

  async function applyCpu() {
    if (!cpuDraft || !capabilities) return;
    const cpu: Record<string, unknown> = {};
    if (cpuDraft.governor && cpuDraft.governor !== capabilities.cpu.governor) {
      cpu.governor = cpuDraft.governor;
    }
    if (cpuDraft.epp && cpuDraft.epp !== capabilities.cpu.epp) {
      cpu.epp = cpuDraft.epp;
    }
    if (Math.round(cpuDraft.maxMhz * 1000) !== capabilities.cpu.scaling_max_khz) {
      cpu.max_khz = Math.round(cpuDraft.maxMhz * 1000);
    }
    if (cpuDraft.boost !== capabilities.cpu.boost) {
      cpu.boost = cpuDraft.boost;
    }
    if (Object.keys(cpu).length === 0) {
      noticeKind = "info";
      notice = "No CPU changes.";
      return;
    }
    await send({ cpu });
  }

  async function setLegionFullspeed(enabled: boolean) {
    await send({ legion: { fullspeed: enabled } });
  }

  async function setLegionPowermode(mode: number) {
    await send({ legion: { powermode: mode } });
  }

  async function applyCurve() {
    if (!curveDraft) return;
    if (!confirm("Write the whole fan curve to EC; fan speed may change briefly.\n\nContinue?")) return;
    await send({ legion: { fan_curve: curveDraft } });
  }

  function setCurveValue(group: CurveGroup, index: number, raw: string) {
    if (!curveDraft) return;
    const values = curveDraft[group];
    if (!values) return;
    const parsed = Number.parseInt(raw, 10);
    if (Number.isNaN(parsed)) return;
    values[index] = parsed;
    curveDraft = { ...curveDraft };
  }

  function restoreCurve() {
    curveDraft = capabilities?.legion.fan_curve ? structuredClone(capabilities.legion.fan_curve) : null;
  }

  async function setBacklight(value: number) {
    await send({ led: { name: "platform::kbd_backlight", brightness: value } });
  }
</script>

<div class="app">
  <aside class="sidebar">
    <div class="brand">LOQ<span>Power</span></div>
    <nav>
      <button class:active={tab === "dashboard"} onclick={() => (tab = "dashboard")}>
        <span class="dot"></span>{S.nav.dashboard}
      </button>
      <button class:active={tab === "power"} onclick={() => (tab = "power")}>
        <span class="dot"></span>{S.nav.power}
      </button>
      <button class:active={tab === "fan"} onclick={() => (tab = "fan")}>
        <span class="dot"></span>{S.nav.fan}
      </button>
      <button class:active={tab === "battery"} onclick={() => (tab = "battery")}>
        <span class="dot"></span>{S.nav.battery}
      </button>
      <button class:active={tab === "saving"} onclick={() => { tab = "saving"; loadPowerSaving(); }}>
        <span class="dot"></span>{S.nav.saving}
      </button>
      <button class:active={tab === "system"} onclick={() => (tab = "system")}>
        <span class="dot"></span>{S.nav.system}
      </button>
      <button class:active={tab === "ec"} onclick={() => (tab = "ec")}>
        <span class="dot"></span>{S.nav.ec}
      </button>
    </nav>
    <div class="side-footer">
      <div class="daemon-state" class:online={daemon}>
        {daemonLabel()}
      </div>
      <div>{version ? `v${version}` : "v0.1.0"} · Rust + Tauri</div>
    </div>
  </aside>

  <main class="content">
    <header class="topbar">
      <div>
        <h1>{S.app}</h1>
        <p class="subtitle">
          {capabilities?.dmi.sys_vendor ?? "Lenovo"} {capabilities?.dmi.product_name ?? ""}
          · {capabilities?.kernel ?? `kernel ${S.unknown}`}
        </p>
      </div>
      <div class="actions">
        <button class="ghost" onclick={() => { refresh(); loadDaemon(); loadProfiles(); loadPowerSaving(); loadTakeover(); }} disabled={loading || busy}>
          {loading ? S.reading : S.refresh}
        </button>
      </div>
    </header>

    {#if error}
      <section class="notice error">
        <strong>Could not read the capability manifest.</strong>
        <p>{error}</p>
        <p class="hint">Start the app through Tauri: <code>cargo tauri dev</code>.</p>
      </section>
    {/if}

    {#if notice}
      <section class="notice" class:error={noticeKind === "error"} class:ok={noticeKind === "ok"}>
        <p>{notice}</p>
        <button class="dismiss" onclick={() => (notice = "")}>{S.dismiss}</button>
      </section>
    {/if}

    {#if capabilities}
      {#if tab === "dashboard"}
        <section class="grid">
          <article class="card">
            <span class="label">Thermal mode</span>
            <strong>{thermalLabel(capabilities.platform.current)}</strong>
            <span class="hint">{capabilities.platform.choices.join(" · ")}</span>
          </article>
          <article class="card">
            <span class="label">Power</span>
            <strong>{acLabel()}</strong>
            <span class="hint">{chargeLabel()}</span>
          </article>
          <article class="card">
            <span class="label">Battery</span>
            <strong>{battery()?.capacity ?? S.none}%</strong>
            <span class="hint">{battery()?.status ?? S.none}</span>
          </article>
          <article class="card">
            <span class="label">CPU temp</span>
            <strong>{cpuTemp()}</strong>
            <span class="hint">{capabilities.cpu.governor ?? S.none} · EPP {capabilities.cpu.epp ?? S.none}</span>
          </article>
          <article class="card">
            <span class="label">Thermal control</span>
            <strong>
              {daemon?.thermal
                ? daemon.thermal.governing
                  ? `${number(daemon.thermal.temp_c)} °C`
                  : "hand to EC"
                : S.none}
            </strong>
            <span class="hint">
              {daemon?.thermal
                ? daemon.thermal.governing
                  ? `cap ${number((daemon.thermal.cap_khz ?? 0) / 1000)} GHz · step ${daemon.thermal.index}`
                  : `performance · cap ${number((daemon.thermal.cap_khz ?? 0) / 1000)} GHz`
                : "loq-powerd not running"}
            </span>
            {#if daemon?.thermal?.governing && thermalTargetDraft !== null}
              <div class="target-row">
                <span class="target-label">Target temp</span>
                <input
                  class="target-input"
                  type="number"
                  min={TARGET_MIN}
                  max={TARGET_MAX}
                  step="1"
                  value={thermalTargetDraft}
                  onchange={(event) =>
                    (thermalTargetDraft = Number((event.target as HTMLInputElement).value))
                  }
                />
                <span class="unit">°C</span>
                <button
                  class="primary"
                  type="button"
                  onclick={applyThermalTarget}
                  disabled={busy}
                >{S.set}</button>
              </div>
              <span class="hint" style="margin-top: 4px;">
                Only applies in controlled modes (e.g. balanced/full-speed); range {TARGET_MIN}–{TARGET_MAX} °C.
              </span>
            {/if}
          </article>
          <article class="card">
            <span class="label">GPU</span>
            <strong>{number(capabilities.gpu?.power_draw_w, 1)} W</strong>
            <span class="hint">
              {number(capabilities.gpu?.temperature_c)} °C · util {number(capabilities.gpu?.utilization_percent)}%
            </span>
          </article>
          <article class="card">
            <span class="label">Fan</span>
            <strong>{fanSpeed()}</strong>
            <span class="hint">EC fan mode {fanMode() ?? S.none}</span>
          </article>
          <article class="card">
            <span class="label">Daemon</span>
            <strong>{daemonLabel()}</strong>
            <span class="hint">{daemon ? `PPD ${daemon.ppd_profile} · holds ${daemon.holds}` : "loq-powerd not running"}</span>
          </article>
          <article class="card">
            <span class="label">TLP</span>
            <strong>{tlpLabel()}</strong>
            <span class="hint">{capabilities.tlp.version ?? S.none} · tlp-pd {capabilities.tlp.pd_active ? S.running : S.stopped}</span>
          </article>
        </section>

        {#if profiles}
          <section class="panel">
            <div class="panel-head">
              <h2>Profiles</h2>
              <span class="hint">
                current "{profileLabel(profiles.active_profile)}" · AC → {profileLabel(profiles.ac)} · battery → {profileLabel(profiles.battery)}
                {profiles.auto_switch ? "· auto-switch on" : ""}
              </span>
            </div>
            <div class="mode-row">
              {#each profiles.names as name}
                <button
                  class="mode"
                  class:active={name === profiles.active_profile}
                  onclick={() => applyProfile(name)}
                  disabled={busy}
                >
                  {profileLabel(name)}
                  <span>{name === profiles.ac ? "AC default" : name === profiles.battery ? "battery default" : "profile"}</span>
                </button>
              {/each}
            </div>
          </section>
        {:else}
          <section class="notice">
            loq-powerd is not running; profiles cannot be switched. Start the daemon to list available profiles.
          </section>
        {/if}

        <section class="panel">
          <div class="panel-head">
            <h2>Sensors</h2>
            <span class="hint">{capabilities.hwmon.length} hwmon devices</span>
          </div>
          <div class="sensor-grid">
            {#each capabilities.hwmon as device}
              {#if device.temperatures.length || device.fans.length || device.powers.length}
                <div class="sensor">
                  <strong>{device.name}</strong>
                  <div class="sensor-values">
                    {#each device.temperatures as sensor}
                      <span>{sensor.label} {number(sensor.value, 1)}°C</span>
                    {/each}
                    {#each device.fans as sensor}
                      <span>{sensor.label} {number(sensor.value)} RPM</span>
                    {/each}
                    {#each device.powers as sensor}
                      <span>{sensor.label} {number(sensor.value, 1)} W</span>
                    {/each}
                  </div>
                </div>
              {/if}
            {/each}
          </div>
        </section>
      {:else if tab === "power"}
        <section class="panel">
          <div class="panel-head">
            <h2>Thermal mode</h2>
            <span class="hint">EC writes need CUSTOM; applied automatically then restored to target mode</span>
          </div>
          <div class="mode-row">
            {#each capabilities.platform.choices as mode}
              <button
                class="mode"
                class:active={platformTarget === mode}
                onclick={() => { platformTarget = mode; markDirty(); }}
              >
                {thermalLabel(mode)}
                <span>{mode}</span>
              </button>
            {/each}
          </div>
        </section>

        <section class="panel">
          <div class="panel-head">
            <h2>CPU frequency &amp; efficiency</h2>
            <span class="hint">
              {capabilities.cpu.driver ?? "cpufreq"} · {capabilities.cpu.amd_pstate_status ?? S.none}
            </span>
          </div>
          {#if cpuDraft}
            <div class="cpu-form">
              <label class="field">
                <span>Governor</span>
                <select bind:value={cpuDraft.governor} onchange={markDirty}>
                  {#each capabilities.cpu.available_governors as governor}
                    <option value={governor}>{governor}</option>
                  {/each}
                </select>
              </label>
              <label class="field">
                <span>Energy performance preference (EPP)</span>
                <select bind:value={cpuDraft.epp} onchange={markDirty} disabled={capabilities.cpu.available_epp.length === 0}>
                  {#each capabilities.cpu.available_epp as epp}
                    <option value={epp}>{epp}</option>
                  {/each}
                </select>
                {#if capabilities.cpu.available_epp.length === 0}
                  <em class="hint">EPP not available in current power state</em>
                {/if}
              </label>
              <label class="field">
                <span>
                  Max frequency
                  <strong>{cpuDraft.maxMhz} MHz</strong>
                </span>
                <input
                  type="range"
                  min={cpuMinMhz()}
                  max={cpuMaxMhz()}
                  step="100"
                  bind:value={cpuDraft.maxMhz}
                  oninput={markDirty}
                />
                <em class="hint">
                  current {Math.round((capabilities.cpu.scaling_max_khz ?? 0) / 1000)} MHz ·
                  hardware {cpuMinMhz()}–{cpuMaxMhz()} MHz
                </em>
              </label>
              <label class="toggle">
                <input type="checkbox" bind:checked={cpuDraft.boost} onchange={markDirty} />
                CPU Boost
              </label>
            </div>
            <div class="panel-actions">
              <button class="primary" onclick={applyCpu} disabled={busy}>
                {busy ? S.applying : "Apply CPU settings"}
              </button>
            </div>
          {/if}
        </section>

        <section class="panel">
          <div class="panel-head">
            <h2>EC power</h2>
            <span class="hint">{capabilities.ec.base ?? "no lenovo-wmi-other found"}</span>
          </div>
          <div class="slider-list">
            {#each capabilities.ec.attributes as attribute}
              <div class="slider-row">
                <div class="slider-title">
                  <strong>{attribute.display_name}</strong>
                  <span class="value">
                    {ecDraft[attribute.name] ?? attribute.current ?? S.none} {attribute.unit}
                    {#if attribute.current !== null && ecDraft[attribute.name] !== attribute.current}
                      <em>(current {attribute.current})</em>
                    {/if}
                  </span>
                </div>
                <input
                  type="range"
                  min={attribute.min ?? 0}
                  max={attribute.max ?? 100}
                  step={attribute.step ?? 1}
                  bind:value={ecDraft[attribute.name]}
                  oninput={markDirty}
                />
                <div class="slider-meta">
                  <span>{attribute.min ?? S.none}{attribute.unit}</span>
                  <span>default {attribute.default ?? S.none}</span>
                  <span>{attribute.max ?? S.none}{attribute.unit}</span>
                </div>
                <p class="hint">{attribute.description}</p>
              </div>
            {/each}
          </div>
          <div class="panel-actions">
            <button class="ghost" onclick={resetDrafts} disabled={busy}>{S.restore}</button>
            <button class="ghost" onclick={() => applyEc(true)} disabled={busy}>{S.preview}</button>
            <button class="primary" onclick={() => applyEc(false)} disabled={busy}>
              {busy ? S.applying : S.apply}
            </button>
          </div>
        </section>
      {:else if tab === "fan"}
        <FanPage
          capabilities={capabilities}
          busy={busy}
          curveDraft={curveDraft}
          setFanMode={setFanMode}
          setLegionFullspeed={setLegionFullspeed}
          setLegionPowermode={setLegionPowermode}
          applyCurve={applyCurve}
          setCurveValue={setCurveValue}
          restoreCurve={restoreCurve}
        />
      {:else if tab === "battery"}
        <BatteryPage
          capabilities={capabilities}
          busy={busy}
          setChargeType={setChargeType}
        />
      {:else if tab === "saving"}
        <section class="panel">
          <div class="panel-head">
            <h2>Power-saving switches</h2>
            <span class="hint">absorbed from TLP; written directly to kernel interfaces</span>
          </div>
          {#if savingDraft && powerSaving}
            <div class="saving-form">
              <label class="toggle">
                <input type="checkbox" bind:checked={savingDraft.wifi} disabled={busy || !powerSaving.wifi_interface} />
                WiFi power saving
                <em class="hint">{powerSaving.wifi_interface ?? "no wireless interface"}</em>
              </label>

              <label class="toggle">
                <input type="checkbox" bind:checked={savingDraft.usb} disabled={busy || powerSaving.usb_autosuspend_devices === 0} />
                USB autosuspend
                <em class="hint">
                  {powerSaving.usb_autosuspend_devices} devices, {powerSaving.usb_autosuspend_enabled} enabled (audio & printers skipped)
                </em>
              </label>

              <label class="field">
                <span>PCIe ASPM</span>
                <select bind:value={savingDraft.aspm} disabled={busy || powerSaving.pcie_aspm_choices.length === 0}>
                  {#each powerSaving.pcie_aspm_choices as choice}
                    <option value={choice}>{choice}</option>
                  {/each}
                </select>
                <em class="hint">current {powerSaving.pcie_aspm ?? S.unknown} · changes may affect stability</em>
              </label>

              <label class="toggle">
                <input type="checkbox" bind:checked={savingDraft.nmi} disabled={busy} />
                NMI watchdog
                <em class="hint">turning off reduces idle wakeups</em>
              </label>

              <label class="field">
                <span>NVMe runtime power management</span>
                <select bind:value={savingDraft.nvme} disabled={busy || powerSaving.nvme_runtime_pm.length === 0}>
                  {#each powerSaving.nvme_runtime_pm as value}
                    <option value={value}>{value}</option>
                  {/each}
                </select>
                <em class="hint">current {powerSaving.nvme_runtime_pm.join(", ") || "no NVMe"}</em>
              </label>

              <label class="toggle">
                <input type="checkbox" bind:checked={savingDraft.audio} disabled={busy || powerSaving.audio_power_save === null} />
                HDA audio power saving
                <em class="hint">may introduce pops; off by default</em>
              </label>
            </div>
            <div class="panel-actions">
              <button class="ghost" onclick={() => powerSaving && (savingDraft = draftFromSaving(powerSaving))} disabled={busy}>
                {S.restore}
              </button>
              <button class="ghost" onclick={() => applyPowerSaving(true)} disabled={busy}>{S.preview}</button>
              <button class="primary" onclick={() => applyPowerSaving(false)} disabled={busy}>
                {busy ? S.applying : "Apply power-saving settings"}
              </button>
            </div>
          {:else}
            <p class="hint">loq-powerd is not running; cannot read or modify power-saving settings.</p>
          {/if}
        </section>

        <section class="panel">
          <div class="panel-head">
            <h2>Notes</h2>
          </div>
          <p class="hint saving-note">
            These switches mirror TLP settings effective on this machine. Applying a profile also overrides
            them via the profile's <code>power_saving</code> section. After takeover, loq-powerd manages them.
          </p>
        </section>
      {:else if tab === "system"}
        <section class="grid">
          <article class="card">
            <span class="label">Daemon</span>
            <strong>{daemonLabel()}</strong>
            <span class="hint">
              {daemon
                ? daemon.standby
                  ? "TLP still running; auto-switch paused"
                  : `profile ${profileLabel(daemon.active_profile)}`
                : "start loq-powerd to enable auto-switch"}
            </span>
          </article>
          <article class="card">
            <span class="label">Power</span>
            <strong>{acLabel()}</strong>
            <span class="hint">auto-switch {capabilities.tlp.effective.AUTO_SWITCH ?? "set by loq-powerd config"}</span>
          </article>
          <article class="card">
            <span class="label">CPU</span>
            <strong>{capabilities.cpu.cpus} cores</strong>
            <span class="hint">
              {capabilities.cpu.driver ?? S.none} · {capabilities.cpu.scaling_min_khz ?? S.none}..{capabilities.cpu.scaling_max_khz ?? S.none} kHz
            </span>
          </article>
          <article class="card">
            <span class="label">TLP</span>
            <strong>{tlpLabel()}</strong>
            <span class="hint">tlp-pd {capabilities.tlp.pd_active ? S.running : S.stopped}</span>
          </article>
        </section>

        <section class="panel">
          <div class="panel-head">
            <h2>Keyboard backlight</h2>
            <span class="hint">0 off · 1 low · 2 high</span>
          </div>
          <div class="slider-row">
            <input
              type="range"
              min="0"
              max={kbdMax()}
              step="1"
              value={kbdBrightness()}
              onchange={(event) => setBacklight(Number((event.currentTarget as HTMLInputElement).value))}
              disabled={busy}
            />
          </div>
        </section>

        <section class="panel">
          <div class="panel-head">
            <h2>TLP takeover wizard</h2>
            <span class="hint">
              {takeoverStatus?.taken_over
                ? "already taken over by LOQ Power"
                : takeoverStatus?.rollback_available
                  ? "rollback record available"
                  : "currently managed by TLP"}
            </span>
          </div>
          <div class="wizard">
            <ol class="wizard-steps">
              <li class:done={takeoverStatus?.rollback_available}>
                <strong>1. Save rollback record</strong>
                <span>write /etc/loq-power/takeover.json with TLP unit state and config backups</span>
              </li>
              <li class:done={takeoverStatus?.taken_over}>
                <strong>2. Import TLP config</strong>
                <span>map CPU scaling, PCIe ASPM, WiFi power saving, etc. into LOQ Power profiles</span>
              </li>
              <li class:done={takeoverStatus?.taken_over}>
                <strong>3. Hand over service</strong>
                <span>stop &amp; disable tlp / tlp-pd; enable &amp; start loq-powerd</span>
              </li>
            </ol>
            <div class="wizard-actions">
              <button class="ghost" onclick={restoreTlp} disabled={wizardBusy || !takeoverStatus?.rollback_available}>
                Restore TLP
              </button>
              <button class="primary" onclick={startTakeover} disabled={wizardBusy || takeoverStatus?.taken_over}>
                {wizardBusy ? S.processing : "Start takeover"}
              </button>
            </div>
            <p class="hint">
              Takeover requires loq-powerd to be running and polkit authorization. TLP config is not deleted;
              restore at any time.
            </p>
          </div>
        </section>

        <section class="panel">
          <div class="panel-head">
            <h2>TLP status</h2>
            <span class="hint">{capabilities.tlp.config_files.join(", ") || "no config files found"}</span>
          </div>
          <div class="table-wrap">
            <table>
              <thead>
                <tr><th>Key</th><th>Value</th></tr>
              </thead>
              <tbody>
                {#each Object.entries(capabilities.tlp.effective).filter(([key]) =>
                  key.startsWith("CPU_") ||
                  key.startsWith("PLATFORM_PROFILE") ||
                  key.startsWith("STOP_CHARGE") ||
                  key.startsWith("PCIE_ASPM") ||
                  key.startsWith("WIFI_PWR") ||
                  key.startsWith("USB_")
                ) as [key, value]}
                  <tr><td class="mono">{key}</td><td class="mono">{value}</td></tr>
                {/each}
              </tbody>
            </table>
          </div>
        </section>

        <section class="panel">
          <div class="panel-head">
            <h2>Services</h2>
          </div>
          <div class="service-grid">
            <span>tlp: {String(capabilities.services.tlp)}</span>
            <span>tlp-pd: {String(capabilities.services.tlp_pd)}</span>
            <span>nvidia-powerd: {String(capabilities.services.nvidia_powerd)}</span>
            <span>power-profiles-daemon: {String(capabilities.services.power_profiles_daemon)}</span>
          </div>
        </section>
      {:else if tab === "ec"}
        <section class="panel">
          <div class="panel-head">
            <h2>EC firmware attributes</h2>
            <span class="hint">{capabilities.ec.attributes.length} items</span>
          </div>
          <div class="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>Attribute</th>
                  <th>Current</th>
                  <th>Range</th>
                  <th>Default</th>
                  <th>Unit</th>
                  <th>Path</th>
                </tr>
              </thead>
              <tbody>
                {#each capabilities.ec.attributes as attribute}
                  <tr>
                    <td>
                      <strong>{attribute.display_name}</strong>
                      <div class="hint">{attribute.name}</div>
                    </td>
                    <td class="mono">{attribute.current ?? S.none}</td>
                    <td class="mono">{attribute.min ?? "?"}..{attribute.max ?? "?"}</td>
                    <td class="mono">{attribute.default ?? S.none}</td>
                    <td>{attribute.unit || S.none}</td>
                    <td class="mono path">{attribute.path}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        </section>

        <section class="panel">
          <div class="panel-head">
            <h2>Ideapad EC interface</h2>
            <span class="hint">{capabilities.ideapad.base ?? "not found"}</span>
          </div>
          <div class="table-wrap">
            <table>
              <thead>
                <tr><th>Attribute</th><th>Value</th><th>Writable</th><th>Notes</th></tr>
              </thead>
              <tbody>
                {#each capabilities.ideapad.attributes as attribute}
                  <tr>
                    <td class="mono">{attribute.name}</td>
                    <td class="mono">{attribute.value ?? S.none}</td>
                    <td>{attribute.writable ? "rw" : "ro"}</td>
                    <td class="hint">{attribute.description || "unrecognized; kept read-only"}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        </section>

        <section class="panel">
          <div class="panel-head">
            <h2>LED</h2>
          </div>
          <div class="table-wrap">
            <table>
              <thead>
                <tr><th>Name</th><th>Brightness</th><th>Max</th></tr>
              </thead>
              <tbody>
                {#each capabilities.leds as led}
                  <tr>
                    <td class="mono">{led.name}</td>
                    <td class="mono">{led.brightness ?? S.none}</td>
                    <td class="mono">{led.max_brightness ?? S.none}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        </section>
      {/if}
    {:else}
      <section class="notice">Reading hardware capabilities…</section>
    {/if}
  </main>
</div>
