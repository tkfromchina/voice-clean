# VoiceClean（暂定名）全栈架构与工程总规范

## 0. 全局铁律（开工前必须遵守）
1. **审美标准**：所有前端页面、组件、动效、配色、圆角、毛玻璃与暗黑/浅色模式，**必须调用并严格遵循全局已安装的 `apple-design` 技能规范**。严禁默认 AI 紫色渐变、杂乱表单或廉价电竞风，做到克制、通透、macOS/Apple 级原生质感。
2. **协作文档先行**：开始写业务代码前，先生成 `docs/ARCHITECTURE.md`、`docs/AGENTS.md`、`docs/PROGRESS.md`，每完成一个里程碑必须更新 `PROGRESS.md`。
3. **单进程零 Python + 兼容云端无头沙盒**：
   - 核心引擎纯 Rust + Tauri v2 + ONNX Runtime（`ort`），禁止打包 Python、禁止子进程调用外部脚本、禁止在实时音频回调线程内分配堆内存或阻塞加锁。
   - 必须采用 Cargo Workspace 拆层：`crates/audio-core` 存放纯 Rust 核心引擎（DSP、时钟漂移补偿、ONNX 推理、变声 trait、`offline_test` 离线测试工具），零系统图形/声卡依赖，确保云端无头 Linux Remote Agent 可直接跑 `cargo test -p audio-core`；`src-tauri` 仅作极薄桌面壳。
4. **版本号唯一真理源（强制防错）**：
   - 前端**严禁硬编码版本号**，必须通过 Tauri `getVersion()` 实时读取。
   - CI 触发 `v*` 标签构建时，第一步必须运行同步脚本，将 `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json` 三处版本号统一同步为 Tag 版本（去掉 `v`），并在编译前断言三者一致。
5. **大厂级更新体验（禁止静默吞错）**：
   - 使用 Tauri v2 官方 `tauri-plugin-updater` + **NSIS 安装包（`passive` 静默覆盖安装）** + Ed25519 签名校验。
   - 更新源指向自有 VPS 静态目录（`https://<VPS_DOMAIN>/<VPS_APP_PATH>/latest.json`），不走 GitHub Releases 直连下载。
   - 应用启动 3 秒后静默检查更新，有新版后台下载完毕弹出轻提示“已就绪，重启即可生效”；设置区“检查更新”按钮必须有完整状态反馈（`检查中...` / `已是最新版本 vX.Y.Z` / `发现新版并下载进度 %` / `检查失败：[具体原因]`），严禁点击无反应。

## 1. 目标环境与硬件约束
- **开发环境**：macOS（Apple Silicon）本地开发调试 + Antigravity Remote Agent（无头 Linux 云端接力）。
- **目标运行环境**：Windows 11 x64（RTX 3060 + BOYA CastMic G30 USB-C 麦克风 + VB-CABLE 虚拟声卡）。
- **发布方式**：GitHub Actions（`macos-latest` 跑检查与单测 → `windows-latest` 编译 NSIS 签名安装包并生成 `latest.json` → SSH/SCP 原子同步到自有 VPS 静态目录）。

## 2. 必须参考与整合的 GitHub 开源项目及精确落地路径
开发对应模块前先查阅以下开源仓库架构与模型张量规范，严禁凭空猜测张量名称或音频 API：

1. **Windows 底层音频路由 & 基础 DSP（V1）**
   - 仓库：`https://github.com/mengshouer/XMic`
   - 使用路径：`src-tauri/src/audio/wasapi_win.rs`、`crates/audio-core/src/drift.rs`、`crates/audio-core/src/dsp/`
   - 整合要点：参考其 `windows-rs` 原生 WASAPI 低延迟采/放、`rubato` 异步重采样、`rtrb` 无锁环形缓冲、高通滤波、防炸麦 Limiter、VB-CABLE 自动识别与系统休眠/设备热插拔重连。
2. **声纹提取工程框架与打包方案（V2）**
   - 仓库：`https://github.com/ChickenPige0n/Beeswax`
   - 使用路径：`crates/audio-core/src/ai/voxlock.rs`、`models/manifest.json`、`.github/workflows/release.yml`
   - 整合要点：参考其 Rust `ort` 推理管线、6 秒录音自动截取最清晰 3 秒声纹建档（`voice_profile.wav`）、模型清单校验下载与 CI 自包含 ONNX Runtime 打包。
3. **目标说话人提取核心模型（V2 - 过滤室友）**
   - 仓库：`https://github.com/arbazsiddiqui/voxlock`
   - 使用路径：`crates/audio-core/src/ai/voxlock.rs`
   - 整合要点：加载 `int8` 流式 ONNX 模型，16kHz CPU 推理（1~2 线程，不抢显卡），仅保留个人声纹，过滤房间内他人说话与背景声。
4. **超轻量流式去底噪（V2 可选前置）**
   - 仓库：`https://github.com/Xiaobin-Rong/gtcrn`
   - 使用路径：`crates/audio-core/src/ai/denoise.rs`
   - 整合要点：接入流式 GTCRN ONNX 权重，可独立开关。
5. **静音检测休眠（V2 省电降载）**
   - 仓库：`https://github.com/snakers4/silero-vad`
   - 使用路径：`crates/audio-core/src/ai/vad.rs`
   - 整合要点：接入 Silero VAD ONNX，无说话状态自动休眠下游所有 AI 推理。
6. **实时自然女声 - 零样本路线（V3 预留接口，阶段 3 实现）**
   - 仓库：`https://github.com/m96-chan/babiniku.rs`
   - 使用路径：`crates/audio-core/src/ai/vc_zeroshot.rs`（V1/V2 阶段定义 `VoiceConverter` trait 直通占位）
   - 整合要点：参考其纯 Rust MeanVC/MeanVC2 零样本流式架构，仅需几秒参考女声即可实时克隆自然人声。
7. **实时自然女声 - RVC CUDA 路线（V3 备选分支）**
   - 仓库：`https://github.com/Ramo-Inc/rvc-realtime`
   - 使用路径：`crates/audio-core/src/ai/vc_rvc.rs`
   - 整合要点：参考其 Rust `ort` + CUDA Graphs 流式 RVC 推理管线，支持加载外部自然中文女声 `.onnx` 模型。

## 3. 音频管线拓扑
```text
[物理输入 48kHz] (Win: WASAPI 采 G30 / Mac: cpal 默认麦或 WAV 离线源)
   │
   ▼
[V1 DSP 链 - 48kHz, <1ms, <1% CPU]
   ├─ 80Hz 二阶巴特沃斯高通滤波（切电源低频嗡嗡声、敲桌震动）
   ├─ 噪声门（迟滞 + 平滑 Attack/Release）
   ├─ 3 段参数 EQ（预设：自然原声 / 通透播音 / 竞技清晰）
   └─ 防炸麦硬限幅器（软削波 + 硬顶 -1.5 dBFS）
   │
   ▼  (V2 开启时降采样至 16kHz；关闭时 48kHz 原样直通)
[V2 AI 隔离链 - 16kHz CPU 独立线程，无锁 SPSC 队列通信]
   ├─ Silero VAD（静音自动休眠下游）
   ├─ GTCRN（流式去底噪，可开关）
   └─ VoxLock（基于本地 3 秒声纹，只留自己声音、滤除室友）
   │  (升采样回 48kHz)
   ▼
[V3 变声槽位 - VoiceConverter trait，V1/V2 默认 Bypass 直通]
   │
   ▼
[时钟漂移补偿层 drift.rs]（防止物理麦与虚拟声卡晶振误差导致长时间爆音）
   ├─ 主输出 → CABLE Input (VB-CABLE)
   └─ 副输出 → 物理耳机（实时耳返，默认关闭防啸叫，一键试听）
```

## 4. UI 布局与交互规范（严格按 `apple-design` 技能实现）
- 紧凑单窗（约 `420 x 640`，自适应系统明暗模式），关闭窗口最小化到系统托盘（托盘右键：快速静音 / 模式切换 / 检查更新 / 退出），支持 Windows 开机静默自启。
- 一屏核心布局：顶部状态栏（总开关 + 双排丝滑电平条 + 延迟/CPU 微标 + 动态版本号 `getVersion()`）→ 三段式模式切换（`原声调音` / `仅留我声` / `自然女声`）→ 设备路由与耳返卡 → 声纹 6 秒建档卡 → 可折叠调音抽屉 → 底部更新轻提示与检查更新按钮。

## 5. Mac 与云端离线 WAV 测试工具（免硬件验收）
内置 `crates/audio-core` 独立二进制 `offline_test`：支持 `--mode dsp`（V1）和 `--mode full --profile <3s.wav>`（V2），输出处理后 WAV 并在终端打印处理前后 RMS/Peak（确认峰值严格不超过 -1.5 dBFS）、平均帧耗时与实时率 RTF（低于 0.5）。

## 6. GitHub Actions + VPS 全自动发布规范（`.github/workflows/release.yml`）
触发条件：推送 `v*` 标签或手动 `workflow_dispatch`。
1. `verify-macos`：在 `macos-latest` 跑前端构建 + `cargo test -p audio-core` + `cargo check --bins`。
2. `build-and-deploy-windows`：依赖前序任务，在 `windows-latest` 同步 Tag 版本号并断言三处一致 → 使用 `TAURI_SIGNING_PRIVATE_KEY` 构建签名 NSIS 安装包 → 生成指向 `https://${{ secrets.VPS_DOMAIN }}/${{ secrets.VPS_APP_PATH }}/<安装包>` 的 `latest.json` → 通过 SSH/SCP 原子上传并覆盖到 `VPS_STATIC_DIR`。
