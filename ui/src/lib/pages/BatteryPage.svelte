<script lang="ts">
  import type { Capabilities } from "../types";
  import { S, chargeTypeLabel } from "../strings";

  let {
    capabilities,
    busy,
    setChargeType,
  }: {
    capabilities: Capabilities;
    busy: boolean;
    setChargeType: (type: string) => void;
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
    <h2>Notes</h2>
  </div>
  <p class="hint">
    <strong>Maximum lifespan (80%)</strong> maps to the kernel <code>Long_Life</code> charge type. Profiles can
    also persist a charge type via <code>battery_charge_type</code>. Some firmware restores the default after
    reboot or suspend; re-apply if needed.
  </p>
</section>
