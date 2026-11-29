<script lang="ts">
  import type { Capabilities, PowerSavingState, SavingDraft } from "../types";
  import { S, chargeTypeLabel } from "../strings";

  let {
    capabilities,
    busy,
    setChargeType,
    powerSaving,
    savingDraft,
    applyPowerSaving,
    restoreSaving,
    updateSaving,
    setBacklight,
  }: {
    capabilities: Capabilities;
    busy: boolean;
    setChargeType: (type: string) => void;
    powerSaving: PowerSavingState | null;
    savingDraft: SavingDraft | null;
    applyPowerSaving: (dryRun: boolean) => void;
    restoreSaving: () => void;
    updateSaving: (key: keyof SavingDraft, value: boolean | string) => void;
    setBacklight: (value: number) => void;
  } = $props();

  function number(value: number | null | undefined, digits = 0): string {
    if (value === null || value === undefined || Number.isNaN(value)) return S.none;
    return value.toFixed(digits);
  }

  const battery = $derived(capabilities.power_supply.batteries[0] ?? null);
  const ac = $derived(capabilities.power_supply.ac_online);

  const acLabel = $derived(
    ac === true ? "AC connected" : ac === false ? "On battery" : S.unknown,
  );

  const kbd = $derived(capabilities.leds.find((entry) => entry.name.includes("kbd_backlight")));
  const kbdBrightness = $derived(kbd?.brightness ?? 0);
  const kbdMax = $derived(kbd?.max_brightness ?? 2);
</script>

<section class="panel">
  <div class="panel-head">
    <h2>Battery Charging</h2>
    <span class="hint">Current {battery?.charge_type ?? S.none}</span>
  </div>
  {#if battery && battery.charge_types.length > 0}
    <div class="mode-row">
      {#each battery.charge_types as type}
        <button
          class="mode"
          class:active={battery.charge_type === type}
          onclick={() => setChargeType(type)}
          disabled={busy}
        >
          {chargeTypeLabel(type)}
          <span>{type}</span>
        </button>
      {/each}
    </div>
    <p class="hint curve-note">
      {#if battery.charge_types.includes("Long_Life")}
        <strong>Maximum lifespan (80%)</strong> = <code>Long_Life</code> caps charging at ~80%; arbitrary
        thresholds are not supported. Re-selecting re-applies the limit.
      {:else}
        <code>Long_Life</code> (80% cap) is not exposed by this battery's driver.
      {/if}
      Some Lenovo firmware silently stops enforcing a limit; LOQ Power re-asserts it on every change.
    </p>
  {:else}
    <p class="hint">
      This battery exposes no charge-type controls
      {#if battery?.name}<span class="mono">({battery.name})</span>{/if}.
    </p>
  {/if}
</section>

<section class="panel">
  <div class="panel-head">
    <h2>Battery Status</h2>
    <span class="hint">{acLabel}</span>
  </div>
  {#if battery}
    <div class="grid">
      <article class="card">
        <span class="label">Charge</span>
        <strong>{battery.capacity ?? S.none}%</strong>
        <span class="hint">{battery.status ?? S.none}</span>
      </article>
      <article class="card">
        <span class="label">Power</span>
        <strong>{number(battery.power_w, 1)} W</strong>
        <span class="hint">{acLabel}</span>
      </article>
      <article class="card">
        <span class="label">Voltage</span>
        <strong>{number(battery.voltage_v, 2)} V</strong>
        <span class="hint">{battery.name}</span>
      </article>
      <article class="card">
        <span class="label">Energy now</span>
        <strong>{number(battery.energy_now_wh, 1)} Wh</strong>
        <span class="hint">full {number(battery.energy_full_wh, 1)} Wh</span>
      </article>
      <article class="card">
        <span class="label">Energy (design)</span>
        <strong>{number(battery.energy_full_design_wh, 1)} Wh</strong>
        <span class="hint">original capacity</span>
      </article>
      <article class="card">
        <span class="label">Cycle count</span>
        <strong>{battery.cycle_count ?? S.none}</strong>
        <span class="hint">charge cycles</span>
      </article>
    </div>
  {:else}
    <p class="hint">No battery detected.</p>
  {/if}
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
      max={kbdMax}
      step="1"
      value={kbdBrightness}
      onchange={(event) => setBacklight(Number((event.currentTarget as HTMLInputElement).value))}
      disabled={busy}
    />
  </div>
</section>

<section class="panel">
  <div class="panel-head">
    <h2>Power-saving switches</h2>
    <span class="hint">absorbed from TLP; written directly to kernel interfaces</span>
  </div>
  {#if savingDraft && powerSaving}
    <div class="saving-form">
      <label class="toggle">
        <input
          type="checkbox"
          checked={savingDraft.wifi}
          disabled={busy || !powerSaving.wifi_interface}
          onchange={(event) => updateSaving("wifi", (event.currentTarget as HTMLInputElement).checked)}
        />
        WiFi power saving
        <em class="hint">{powerSaving.wifi_interface ?? "no wireless interface"}</em>
      </label>

      <label class="toggle">
        <input
          type="checkbox"
          checked={savingDraft.usb}
          disabled={busy || powerSaving.usb_autosuspend_devices === 0}
          onchange={(event) => updateSaving("usb", (event.currentTarget as HTMLInputElement).checked)}
        />
        USB autosuspend
        <em class="hint">
          {powerSaving.usb_autosuspend_devices} devices, {powerSaving.usb_autosuspend_enabled} enabled (audio & printers skipped)
        </em>
      </label>

      <label class="field">
        <span>PCIe ASPM</span>
        <select
          value={savingDraft.aspm}
          disabled={busy || powerSaving.pcie_aspm_choices.length === 0}
          onchange={(event) => updateSaving("aspm", (event.currentTarget as HTMLSelectElement).value)}
        >
          {#each powerSaving.pcie_aspm_choices as choice}
            <option value={choice}>{choice}</option>
          {/each}
        </select>
        <em class="hint">current {powerSaving.pcie_aspm ?? S.unknown} · changes may affect stability</em>
      </label>

      <label class="toggle">
        <input
          type="checkbox"
          checked={savingDraft.nmi}
          disabled={busy}
          onchange={(event) => updateSaving("nmi", (event.currentTarget as HTMLInputElement).checked)}
        />
        NMI watchdog
        <em class="hint">turning off reduces idle wakeups</em>
      </label>

      <label class="field">
        <span>NVMe runtime power management</span>
        <select
          value={savingDraft.nvme}
          disabled={busy || powerSaving.nvme_runtime_pm.length === 0}
          onchange={(event) => updateSaving("nvme", (event.currentTarget as HTMLSelectElement).value)}
        >
          {#each powerSaving.nvme_runtime_pm as value}
            <option value={value}>{value}</option>
          {/each}
        </select>
        <em class="hint">current {powerSaving.nvme_runtime_pm.join(", ") || "no NVMe"}</em>
      </label>

      <label class="toggle">
        <input
          type="checkbox"
          checked={savingDraft.audio}
          disabled={busy || powerSaving.audio_power_save === null}
          onchange={(event) => updateSaving("audio", (event.currentTarget as HTMLInputElement).checked)}
        />
        HDA audio power saving
        <em class="hint">may introduce pops; off by default</em>
      </label>
    </div>
    <div class="panel-actions">
      <button class="ghost" onclick={restoreSaving} disabled={busy}>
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
  <p class="hint">
    <strong>Maximum lifespan (80%)</strong> maps to the kernel <code>Long_Life</code> charge type. Profiles can
    also persist a charge type via <code>battery_charge_type</code>. Some firmware restores the default after
    reboot or suspend; re-apply if needed.
  </p>
  <p class="hint saving-note">
    Power-saving switches mirror TLP settings effective on this machine. Applying a profile also overrides
    them via the profile's <code>power_saving</code> section. After takeover, loq-powerd manages them.
  </p>
</section>
