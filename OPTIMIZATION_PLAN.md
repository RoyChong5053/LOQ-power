# 优化计划（Optimization Plan）

> 与 `plan.md`（Rust 重写总方案 Phase 0–8）分开存放。
> 目标：在不改变对外行为的前提下，补齐守护进程测试覆盖、消除几处隐患、加固 CI。
> 每一项都保证：`cargo test` / `cargo clippy` 通过 → 独立 commit → push。

## 原则

- 只改低风险、可独立验证项；不动 GUI 大重构、不动写路径的 async 改造。
- 每个优化一个 commit，信息用 conventional commit（`test:` / `perf:` / `ci:` / `fix:`）。
- 先跑测试再提交，提交前跑 clippy。

## 清单

### [P0] 1. 补齐 powerd 运行时逻辑单测（最高价值）
- 现状：`loq-core` 有 61 个测试，但守护进程的核心决策（ppd 排名、holds、
  thermal↔ppd 往返）一个测试都没有。
- 内容：在 `loq-powerd/src/state.rs` 加 `#[cfg(test)] mod tests`：
  - `ppd_rank` / `ppd_active`：holds 优先级（performance > balanced > power-saver）
  - `hold_profile` / `release_profile`：cookie 语义
  - `thermal_to_ppd` / `ppd_to_thermal` 往返一致性
- 验收：`cargo test -p loq-powerd` 通过。

### [P1] 2. 消除 `apply.rs` 对 `battery::primary` 的双读
- 现状：`apply.rs` 第 137–151 行把 `battery::primary(fs)` 读了两次（一次取 name，
  一次算 unchanged），两次结果必须一致但各自独立读取。
- 内容：读一次缓存为 `Option<..>`，name 与 unchanged 复用。
- 验收：新增/保留 apply 单测，行为一致（`cargo test -p loq-core`）。

### [P1] 3. powerd 消除 RwLock poison 级联
- 现状：`expect("state lock poisoned")` 约 30 处；任一 task 持锁 panic 会污染
  整个 daemon 的锁，导致后续每次访问都 panic。
- 内容：新增 `lock` 辅助（`read`/`write`），用 `.into_inner()` 恢复被 poison 的锁；
  替换全部 `.expect(...)` 调用点。
- 验收：`cargo clippy --workspace --all-targets -- -D warnings` 通过；构建正常。

### [P2] 4. CI 增加 `cargo-deny` 依赖安全审计
- 现状：CI 覆盖 fmt/clippy/test/前端，但无依赖供应链审计。daemon 经 pkexec 提权，
  值得纳入。
- 内容：`Cargo.toml` 加 `[workspace.dependencies.deny]` 段 + `.github/workflows/ci.yml`
  增加 `cargo deny check` 步骤。
- 验收：本地 `cargo deny check` 通过；CI 新步骤绿。

### [P3] 待办（暂不做，留待后续）
- `ui/src/App.svelte` 1357 行单组件按 tab 拆小组件（维护性，但改动大、需重建 Tauri）。
- `write.rs` 验证重试由 `std::thread::sleep` 改为非阻塞（current-thread runtime 下会
  阻塞事件循环；实测几乎不触发，风险/收益比一般）。
- `thermal_base_khz` 启动时一次性缓存导致的“用户实时改频率在 balanced 被 governor
  回拉”——文档/帮助点明即可。

---
*创建于 2026-11-27*
