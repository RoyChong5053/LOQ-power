# 自适应温控（thermal governor）

`loq-powerd` 内置一个慢速外环控制器：当 CPU 温度持续偏高时，逐级下调
`scaling_max_freq`，把温度拉回目标工作点。它不接管风扇，也不写 EC 功率。
风扇曲线仍由 EC 根据当前热模式（`balanced` / `performance` …）管理。

## 作用范围

| 热模式 | 是否控温 |
|---|---|
| `low-power` | 是 |
| `balanced`（白灯 normal） | 是 |
| `custom` | 是 |
| `performance`（红灯） | **否，交还 EC**，允许顶到 100 °C |
| `max-power` | **否，交还 EC** |

切换到 `performance` / `max-power` 时，守护进程会把上限还原成当前配置档的
`cpu.max_khz`；切回 `balanced` 后重新从温度开始阶梯降频。因此 Fn+Q 切模式不需要
重启守护进程。

## 控制律

- 每 2 秒读一次 `k10temp` 的 Tctl（没有 `k10temp` 时回退 `acpitz`），并做 EMA 平滑。
- 平滑温度 ≥ `hot_c`（默认 92 °C）持续 `step_secs`（20 s）→ 上限降一档（默认 200 MHz）。
- 平滑温度 ≥ `emergency_c`（100 °C）时，降档间隔缩短到 `emergency_secs`（10 s），
  仍然一档一档走，不会直接砸到地板。
- 平滑温度 ≤ `recover_c`（86 °C）持续 `recover_secs`（90 s）→ 回升一档。
- 平滑温度 ≤ `cool_c`（80 °C）持续 `cool_secs`（10 min）→ 直接回到配置档上限。

以 4.0 GHz 的 `平衡` 配置档为例，阶梯是：

```
4.0 → 3.8 → 3.6 → 3.4 → 3.2 → 3.0 → 2.8 GHz
```

阶梯相对配置档的 `cpu.max_khz` 生成，配置档换上限时会重建并立即释放旧的限制。

## 配置

配置写在 `/etc/loq-power/profiles.toml` 的 `[thermal]` 段，缺省值即
`ThermalConfig::default()`：

```toml
[thermal]
enabled = true
target_c = 90
hot_c = 92
recover_c = 86
cool_c = 80
emergency_c = 100
floor_khz = 2800000
step_khz = 200000
step_secs = 20
recover_secs = 90
cool_secs = 600
emergency_secs = 10
ac_only = false
```

修改后 `systemctl restart loq-powerd` 生效（配置在启动时读取）。

## 状态

守护进程的 `GetState` JSON 里新增 `thermal`：

```json
{
  "enabled": true,
  "governing": true,
  "temp_c": 93.4,
  "smoothed_c": 92.8,
  "index": 1,
  "cap_khz": 3800000,
  "base_khz": 4000000
}
```

GUI 仪表盘的「温控」卡片显示当前温度、档位和频率上限；性能模式下显示
「交给 EC」。

## 安全设计

- 只写 `scaling_max_freq`，不碰 EC 功率、风扇和 boost。
- 传感器读不到时保持当前档位，不会误升频。
- 守护进程重启后阶梯归零；`Restart=on-failure` 由 systemd 兜底。
- TLP 仍在运行时守护进程处于 `standby`，完全不动 cpufreq。
- `performance` / `max-power` 模式下不写入任何频率限制；如果之前降过档，
  会先把上限还原再交还 EC，绝不覆盖固件的决定。
