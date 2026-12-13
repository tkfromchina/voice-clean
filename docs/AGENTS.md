# VoiceClean 协作与 Remote Agent 接力规范

本文件供本地开发 Agent（macOS Apple Silicon）与云端无头 Linux Remote Agent 共同遵守。

## 1. 开工前必读清单
1. 完整阅读 `SPEC.md`、`docs/ARCHITECTURE.md` 与 `docs/PROGRESS.md`。
2. 明确当前处于哪个里程碑（V1 / V2 / V3）以及上一次提交遗留的待办项。
3. 涉及前端 UI/UX 改动时，**必须先读取并遵守全局 `apple-design` 技能规范**（语义化颜色 Token、明暗自适应、4.5:1 对比度、禁止 AI 紫色渐变与内容层毛玻璃）。

## 2. 环境分工与验证门禁

### 云端无头 Linux Remote Agent（沙盒）
- **仅验证以下两项**：
  1. `npm run build`（前端 TypeScript + Vite 构建）
  2. `cargo test -p audio-core`（纯 Rust 核心引擎单测与离线 DSP/AI 算法验证）
- **严禁事项**：
  - 严禁在云端无头 Linux 沙盒里折腾安装 `webkit2gtk`、`libayatana-appindicator`、`alsa` 等桌面/声卡系统依赖，也不要强行在无桌面依赖的 Linux 上编译 `src-tauri` 完整桌面壳。
  - 若需验证音频算法效果，一律使用 `cargo run -p audio-core --bin offline_test -- --mode dsp ...` 跑离线 WAV 测试。

### 本地 macOS Agent
- 除了 `npm run build` 与 `cargo test -p audio-core`，还需验证：
  - `cargo check --workspace` / `cargo check --bins`
  - `offline_test --mode dsp` 生成测试音频并核验 RMS / Peak（严格 <= -1.5 dBFS）。

### Windows CI（GitHub Actions `windows-latest`）
- 负责校验 `wasapi_win.rs` 编译、版本号三处一致同步、签名 NSIS 安装包构建与 VPS 原子部署。

## 3. 安全红线
- **严禁打印、回显或提交任何私钥**（包括 `~/.tauri/voiceclean.key`、`~/.ssh/id_ed25519` 或任何密码/Token）。
- 前端**严禁硬编码版本号**，必须使用 Tauri `getVersion()`。
- 更新检查逻辑**严禁静默吞错**，必须向用户展示明确的状态反馈。

## 4. 收尾必做步骤
每完成一个阶段或任务，必须按顺序执行：
1. 运行对应环境的验证门禁并确认全部绿灯。
2. 更新 `docs/PROGRESS.md`（记录已完成项、验证数据与下一步计划）。
3. 执行 `git status` 检查无敏感文件或临时产物污染后，`git add`、`git commit` 并 `git push origin main`。
