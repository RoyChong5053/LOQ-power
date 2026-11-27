# 优化计划（Optimization Plan）

> 与 `plan.md`（Rust 重写总方案 Phase 0–8）分开存放。
> 目标：在不改变对外行为的前提下，补齐守护进程测试覆盖、消除几处隐患、加固 CI。
> 每一项都保证：`cargo test` / `cargo clippy` 通过 → 独立 commit → push。

## 原则

- 只改低风险、可独立验证项；不动 GUI 大重构、不动写路径的 async 改造。
- 每个优化一个 commit，信息用 conventional commit（`test:` / `perf:` / `ci:` / `fix:`）。
- 先跑测试再提交，提交前跑 clippy。

## 清单

### ✅ 1. 补齐 powerd 运行时逻辑单测（已完成 — ef1048e）
- 在 `loq-powerd/src/state.rs` 加 `#[cfg(test)] mod tests`：
  - `thermal_to_ppd` / `ppd_to_thermal` 往返一致性
  - `ppd_active` + holds 优先级（performance > balanced > power-saver，只升不降）
  - `hold_profile` / `release_profile` cookie 语义、`sync_ppd_base`
- 验收：`cargo test -p loq-powerd` 3/3 通过；clippy 干净。

### ✅ 2. 消除 `apply.rs` 对 `battery::primary` 的双读（已完成 — a474b96）
- 读一次缓存为 `Option<..>`，name 与 unchanged 复用同一份 sysfs 读取，避免两者可能不一致。
- 验收：loq-core 61 个测试全绿。

### ✅ 3. powerd 消除 RwLock poison 级联（已完成 — df3e802）
- 新增 `lock::recover`（从 `PoisonError` 恢复内容），统一替换全部 41 处
  `.expect("state lock poisoned")` 为 `.unwrap_or_else(crate::lock::recover)`。
- 任一 task 持锁 panic 不再污染整个 daemon 的锁访问。
- 验收：`cargo clippy --workspace --all-targets -- -D warnings` 通过；全量测试绿；构建正常。

### ✅ 4. CI 增加 `cargo-deny` 依赖安全审计（已完成 — ee54e8f）
- 新增 `deny.toml`：`[graph].targets` 限定为发包的 Linux 目标（排除仅 apple/windows 的 crate）；
  `[licenses]` 放行已核对的宽松许可（MIT/Apache-2.0/BSD/Zlib/MPL-2.0/ISC…）；`[advisories]`
  始终校验；`[bans]`/`[sources]` 默认加固。
- CI 新增 `deny` job，锁定 cargo-deny **0.22.1**（与本地验证一致，避免 schema 漂移）。
- 顺手修两个真实漏洞（而非忽略）：`cookie` 0.18.2→0.18.3、`url` 2.5.8→2.5.9。
- 验收：`cargo deny check` exit 0（advisories/bans/licenses/sources 均 ok）；`cargo test --workspace` 绿。

### 🕓 待办（暂不做，留待后续）
- `ui/src/App.svelte` 1357 行单组件按 tab 拆小组件（维护性，但改动大、需重建 Tauri）。
- `write.rs` 验证重试由 `std::thread::sleep` 改为非阻塞（current-thread runtime 下会阻塞事件循环；
  实测几乎不触发，风险/收益比一般）。
- `thermal_base_khz` 启动时一次性缓存导致的"用户实时改频率在 balanced 被 governor 回拉"——
  文档/帮助点明即可。

---
*计划创建于 2026-11-27；2–4 项已于 2026-11-27 完成。*
