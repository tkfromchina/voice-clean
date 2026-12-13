# VoiceClean 架构设计文档

## 1. 总体分层（Cargo Workspace）

```text
voice-clean/
├── Cargo.toml                  # Workspace 根配置 (resolver = "2")
├── SPEC.md                     # 全局架构与工程总规范
├── docs/
│   ├── ARCHITECTURE.md         # 本文档：分层、数据流、线程与安全边界
│   ├── AGENTS.md               # 本地 + 云端无头 Linux Remote Agent 接力规范
│   └── PROGRESS.md             # 里程碑进度与验收记录
├── crates/
│   └── audio-core/             # 纯 Rust 音频引擎（零 GUI / 零声卡系统依赖）
│       ├── src/
│       │   ├── lib.rs          # 公共导出与 V1 AudioPipeline
│       │   ├── dsp/
│       │   │   ├── mod.rs      # DspChain 串联调度与参数模型
│       │   │   ├── hpf.rs      # 80Hz 二阶巴特沃斯高通滤波器
│       │   │   ├── gate.rs     # 带迟滞与平滑 Attack/Release 的噪声门
│       │   │   ├── eq.rs       # 3 段参数 EQ（自然原声 / 通透播音 / 竞技清晰）
│       │   │   └── limiter.rs  # 软削波 + 硬顶 -1.5 dBFS 防炸麦限幅器
│       │   ├── drift.rs        # 跨时钟域漂移补偿（SPSC 环形缓冲 + 动态微调重采样）
│       │   ├── meter.rs        # 输入/输出 RMS & Peak 电平计量器
│       │   └── ai/
│       │       ├── mod.rs      # V2/V3 Trait 占位（VoiceIsolationEngine / VoiceConverter）
│       │       └── bypass.rs   # 直通占位实现（V1 零开销）
│       └── src/bin/
│           └── offline_test.rs # 离线 WAV 测试与验收工具
├── src-tauri/                  # 极薄 Tauri v2 桌面壳
│   ├── src/
│   │   ├── main.rs             # Windows subsystem 入口
│   │   ├── lib.rs              # Tauri Builder、托盘、单实例锁、Updater、Commands
│   │   ├── audio/
│   │   │   ├── mod.rs          # 跨平台 AudioEngine 抽象与实时遥测状态
│   │   │   ├── cpal_mac.rs     # macOS 本地调试后端（cpal）
│   │   │   └── wasapi_win.rs   # Windows 11 WASAPI 低延迟后端 + 热插拔/休眠恢复
│   │   └── tray.rs             # 系统托盘菜单（快速静音 / 模式切换 / 检查更新 / 退出）
│   └── tauri.conf.json         # 窗口、打包与 VPS Updater 配置
├── src/                        # React + TypeScript + Apple HIG 前端
├── scripts/
│   └── sync-version.mjs        # CI 版本号唯一真理源同步与断言脚本
└── .github/workflows/
    └── release.yml             # macos-latest 校验 → windows-latest NSIS 签名 → VPS 部署
```

## 2. 音频管线拓扑（48kHz 实时处理）

```text
[物理麦克风 48kHz] (Win: WASAPI 采 G30 / Mac: cpal 默认麦 / CLI: WAV 离线源)
   │
   ▼
[V1 DSP 链 - 48kHz, <1ms, 无堆分配]
   ├─ 80Hz 二阶巴特沃斯高通滤波 (hpf.rs)
   ├─ 噪声门：迟滞开闭 + 平滑 Attack/Release (gate.rs)
   ├─ 3 段参数 EQ：低频搁架 / 中频峰值 / 高频搁架 (eq.rs)
   └─ 防炸麦硬限幅器：软削波 + 硬顶 -1.5 dBFS (limiter.rs)
   │
   ▼  (V1 阶段 Bypass 直通；V2 阶段接 Silero VAD → GTCRN → VoxLock)
[V2 AI 隔离槽位: VoiceIsolationEngine trait]
   │
   ▼  (V1/V2 阶段 Bypass 直通；V3 阶段接 MeanVC / RVC)
[V3 变声槽位: VoiceConverter trait]
   │
   ▼
[时钟漂移补偿层 drift.rs]
   ├─ rtrb 无锁 SPSC 环形缓冲 + 填充率 PI 控制
   ├─ 线性/插值微调比率，防止物理麦与 VB-CABLE 晶振误差导致爆音
   ├─ 主输出 → CABLE Input (VB-CABLE)
   └─ 副输出 → 物理耳机（实时耳返，默认关闭防啸叫）
```

## 3. 实时线程与内存安全边界

- **禁止实时回调内堆分配与阻塞锁**：`audio-core` 中所有 DSP 节点在构造时一次性分配状态，处理函数 `process_sample` / `process_block` 为纯栈计算；参数热更新采用无锁原子或双缓冲快照，不阻塞音频线程。
- **解耦 GUI 与音频引擎**：`crates/audio-core` 不依赖 `tauri`、`cpal`、`windows`、`webkit2gtk` 等任何平台库，确保云端无头 Linux 沙盒可直接运行 `cargo test -p audio-core`。

## 4. 版本号与 VPS 热更新架构

- **唯一真理源**：前端严禁硬编码版本号，通过 `@tauri-apps/api/app` 的 `getVersion()` 动态读取；CI 在 `v*` 标签构建时先运行 `scripts/sync-version.mjs`，同步并断言 `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json` 三处版本一致。
- **VPS 静态目录更新（复用 `minimal-replay` 方案）**：
  - 更新清单地址：`http://38-84-202-170.sslip.io/voiceclean/latest.json`
  - 静态部署目录：`/var/www/voiceclean`（由 Caddy 提供 `Cache-Control: no-cache` 静态分发）
  - 签名校验：Ed25519（私钥存 GitHub Secret `TAURI_SIGNING_PRIVATE_KEY`，公钥内嵌 `src-tauri/tauri.conf.json`）
  - 安装模式：Windows NSIS `passive` 静默覆盖安装。
