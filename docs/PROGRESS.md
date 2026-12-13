# VoiceClean 工程进度追踪

## 里程碑总览
- [x] **M0: 仓库初始化与签名配置**
  - GitHub 私有仓库 `tkfromchina/voice-clean` 创建并推送 `SPEC.md`
  - Tauri Ed25519 签名密钥生成并写入 `TAURI_SIGNING_PRIVATE_KEY`
  - 复用 `minimal-replay` 的 VPS Caddy 静态目录架构：创建 `/var/www/voiceclean`，在 `/etc/caddy/Caddyfile` 新增 `/voiceclean/*` 路由并重载，补齐全部 VPS GitHub Secrets（`VPS_HOST` / `VPS_PORT` / `VPS_USER` / `VPS_SSH_KEY` / `VPS_TARGET_DIR` / `VPS_DOMAIN` / `VPS_APP_PATH`）
- [x] **M1: V1 完整开发与本地门禁验收**
  - [x] 协作文档 `docs/ARCHITECTURE.md` / `docs/AGENTS.md` / `docs/PROGRESS.md`
  - [x] Cargo Workspace 搭建与 `crates/audio-core`（80Hz 二阶高通、带迟滞平滑噪声门、3 段参数 EQ、-1.5 dBFS 硬限幅、`drift.rs` 跨时钟漂移补偿、V2/V3 AI 占位 trait、`offline_test` 离线测试工具）
  - [x] `src-tauri` 桌面壳（macOS `cpal` 调试后端 + Windows `windows-rs` WASAPI 低延迟后端与热插拔/休眠自动恢复 + 系统托盘 + 单实例锁 + 开机静默自启 + VPS Updater）
  - [x] Apple HIG 前端界面（总开关 + 双排平滑电平条 + `getVersion()` 动态版本号 + 三段模式切换 + 设备路由与防啸叫耳返 + 声纹 6 秒建档占位 + 可折叠调音抽屉 + 启动 3 秒静默更新与完整状态机检查更新按钮）
  - [x] `scripts/sync-version.mjs` 与 `.github/workflows/release.yml`（`macos-latest` 校验 → `windows-latest` 三处版本同步与 NSIS 签名打包 → `ubuntu-latest` SCP 原子部署至 VPS）
  - [x] 本地门禁验收全部绿灯：
    - `npm run build`（`tsc && vite build`）：PASS
    - `node scripts/sync-version.mjs --check`：PASS（`0.1.0` 三处一致）
    - `cargo test -p audio-core`：PASS（5/5 单元测试通过，0 警告）
    - `cargo check --bins`：PASS（`audio-core` + `src-tauri` 0 错误 0 警告）
    - `offline_test --mode dsp`（48kHz 4s 含 50Hz 电流底噪与削波尖峰合成 WAV）：
      - Before DSP：`RMS = -17.67 dBFS | Peak = +5.44 dBFS`
      - After DSP：`RMS = -18.56 dBFS | Peak = -1.50 dBFS`（严格 <= -1.5 dBFS）
      - Avg Frame Time：`34.37 us`（10ms 帧），`RTF = 0.00344`（远低于 0.5 门限）
- [ ] **M2: V2 AI 人声隔离链（待启动）**
  - Silero VAD + GTCRN + VoxLock ONNX 16kHz CPU 独立线程推理 + 6 秒声纹建档
- [ ] **M3: V3 实时自然女声（待启动）**
  - MeanVC 零样本 / RVC CUDA 变声实现
