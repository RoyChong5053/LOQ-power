<script lang="ts">
  import type { Capabilities, FanCurve } from "../types";
  import { S } from "../strings";

  type CurveGroup = "fan1_pwm" | "fan2_pwm" | "cpu_temp" | "gpu_temp" | "ic_temp";

  let {
    capabilities,
    busy,
    curveDraft,
    setFanMode,
    setLegionFullspeed,
    setLegionPowermode,
    applyCurve,
    setCurveValue,
    restoreCurve,
  }: {
    capabilities: Capabilities;
    busy: boolean;
    curveDraft: FanCurve | null;
    setFanMode: (mode: number, label: string) => void;
    setLegionFullspeed: (enabled: boolean) => void;
    setLegionPowermode: (mode: number) => void;
    applyCurve: () => void;
    setCurveValue: (group: CurveGroup, index: number, raw: string) => void;
    restoreCurve: () => void;
  } = $props();

  function number(value: number | null | undefined, digits = 0): string {
    if (value === null || value === undefined || Number.isNaN(value)) return S.none;
    return value.toFixed(digits);
  }

  function fanMode(): number | null {
    const raw = capabilities.ideapad.attributes.find((a) => a.name === "fan_mode")?.value;
    if (raw === null || raw === undefined) return null;
    const parsed = Number.parseInt(raw, 10);
    return Number.isNaN(parsed) ? null : parsed;
  }

  function curveValue(group: CurveGroup, index: number): string {
    const values = curveDraft?.[group];
    if (!values || values[index] === undefined) return "";
    return String(values[index]);
  }
</script>

<section class="panel">
  <div class="panel-head">
    <h2>EC Fan Mode</h2>
    <span class="hint">Readback may be unreliable; not kept across reboot</span>
  </div>
  <div class="mode-row">
    {#each S.fanModes as entry}
      <button
        class="mode"
        class:active={fanMode() === entry.mode}
        onclick={() => setFanMode(entry.mode, entry.label)}
        disabled={busy}
      >
        {entry.label}
        <span>{entry.hint}</span>
      </button>
    {/each}
  </div>
</section>

<section class="panel">
  <div class="panel-head">
    <h2>Fan Sensors</h2>
    <span class="hint">{capabilities.hwmon.length} hwmon devices</span>
  </div>
  <div class="sensor-grid">
    {#each capabilities.hwmon as device}
      {#if device.fans.length}
        <div class="sensor">
          <strong>{device.name}</strong>
          <div class="sensor-values">
            {#each device.fans as sensor}
              <span>{sensor.label} {number(sensor.value)} RPM</span>
            {/each}
          </div>
        </div>
      {/if}
    {/each}
  </div>
</section>

{#if capabilities.legion.installed}
  <section class="panel">
    <div class="panel-head">
      <h2>LenovoLegionLinux</h2>
      <span class="hint">legion_hwmon detected</span>
    </div>
    <div class="sensor-grid">
      {#each capabilities.legion.fans as sensor}
        <div class="sensor"><strong>{sensor.label}</strong><span>{number(sensor.value)} {sensor.unit}</span></div>
      {/each}
    </div>
    <div class="mode-row">
      <label class="toggle">
        <input
          type="checkbox"
          checked={capabilities.legion.fullspeed === true}
          onchange={(event) => setLegionFullspeed((event.currentTarget as HTMLInputElement).checked)}
          disabled={busy || !capabilities.legion.fullspeed_path}
        />
        Fan full speed
      </label>
      {#each S.legionPowermodes as entry}
        <button
          class="mode"
          class:active={Number(capabilities.legion.powermode) === entry.mode}
          onclick={() => setLegionPowermode(entry.mode)}
          disabled={busy || !capabilities.legion.powermode_path}
        >
          {entry.label}
          <span>powermode {entry.mode}</span>
        </button>
      {/each}
    </div>
  </section>

  <section class="panel">
    <div class="panel-head">
      <h2>Fan Curve</h2>
      <span class="hint">
        {curveDraft ? `${curveDraft.points} points · written via hwmon` : "No hwmon fan curve exposed on this machine"}
      </span>
    </div>
    {#if curveDraft}
      <div class="table-wrap">
        <table>
          <thead>
            <tr>
              <th>Point</th>
              <th>Fan 1 PWM</th>
              {#if curveDraft.fan2_pwm}<th>Fan 2 PWM</th>{/if}
              <th>CPU °C</th>
              {#if curveDraft.gpu_temp}<th>GPU °C</th>{/if}
              {#if curveDraft.ic_temp}<th>IC °C</th>{/if}
            </tr>
          </thead>
          <tbody>
            {#each Array.from({ length: curveDraft.points }, (_, index) => index) as index}
              <tr>
                <td class="mono">{index + 1}</td>
                <td>
                  <input
                    class="cell-input"
                    type="number"
                    min="0"
                    max="255"
                    value={curveValue("fan1_pwm", index)}
                    onchange={(event) => setCurveValue("fan1_pwm", index, (event.currentTarget as HTMLInputElement).value)}
                  />
                </td>
                {#if curveDraft.fan2_pwm}
                  <td>
                    <input
                      class="cell-input"
                      type="number"
                      min="0"
                      max="255"
                      value={curveValue("fan2_pwm", index)}
                      onchange={(event) => setCurveValue("fan2_pwm", index, (event.currentTarget as HTMLInputElement).value)}
                    />
                  </td>
                {/if}
                <td>
                  <input
                    class="cell-input"
                    type="number"
                    min="0"
                    max="127"
                    value={curveValue("cpu_temp", index)}
                    onchange={(event) => setCurveValue("cpu_temp", index, (event.currentTarget as HTMLInputElement).value)}
                  />
                </td>
                {#if curveDraft.gpu_temp}
                  <td>
                    <input
                      class="cell-input"
                      type="number"
                      min="0"
                      max="127"
                      value={curveValue("gpu_temp", index)}
                      onchange={(event) => setCurveValue("gpu_temp", index, (event.currentTarget as HTMLInputElement).value)}
                    />
                  </td>
                {/if}
                {#if curveDraft.ic_temp}
                  <td>
                    <input
                      class="cell-input"
                      type="number"
                      min="0"
                      max="127"
                      value={curveValue("ic_temp", index)}
                      onchange={(event) => setCurveValue("ic_temp", index, (event.currentTarget as HTMLInputElement).value)}
                    />
                  </td>
                {/if}
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
      <div class="panel-actions">
        <button class="ghost" onclick={restoreCurve} disabled={busy}>{S.restore}</button>
        <button class="primary" onclick={applyCurve} disabled={busy}>
          {busy ? S.writing : "Write curve"}
        </button>
      </div>
      <p class="hint curve-note">
        Temperature and speed must be non-decreasing with point number. Some models round PWM to 0–10 steps;
        switching LLL power mode or rebooting may restore the default curve, so rewrite it afterward.
      </p>
    {:else}
      <p class="hint curve-note">
        legion_hwmon is loaded but exposes no pwm*_auto_point* attributes; this model's LLL driver may not
        support fan curve writing.
      </p>
    {/if}
  </section>
{:else}
  <section class="notice">
    LenovoLegionLinux not detected. Install the out-of-tree module to edit fan curves here; this tool will not
    load it automatically.
  </section>
{/if}
