use audio_core::ai::{
    check_models_status, load_manifest_from_dir_or_embedded, verify_file_sha256,
    ModelsStatusSnapshot,
};
use serde::Serialize;
use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDownloadProgress {
    pub group: String, // "v2" | "v3"
    pub phase: String, // "starting" | "downloading" | "verifying" | "done" | "error"
    pub current_model: String,
    pub completed_files: usize,
    pub total_files: usize,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: f32,
    pub message: String,
}

pub struct ModelDownloader {
    in_progress: Arc<AtomicBool>,
}

impl Default for ModelDownloader {
    fn default() -> Self {
        Self {
            in_progress: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl ModelDownloader {
    pub fn download_missing_models(
        &self,
        app: AppHandle,
        models_dir: PathBuf,
        bundled_res_dir: Option<PathBuf>,
        group: String,
        on_finished: impl FnOnce() + Send + 'static,
    ) -> Result<ModelsStatusSnapshot, String> {
        if self
            .in_progress
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("模型正在下载中，请稍候。".into());
        }

        let flag = self.in_progress.clone();
        let dir_clone = models_dir.clone();
        let group_clone = group.clone();

        std::thread::Builder::new()
            .name("voiceclean-model-dl".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_download_loop(&app, &dir_clone, bundled_res_dir.as_deref(), &group_clone)
                }))
                .unwrap_or_else(|_| Err("下载线程发生意外异常，请重试。".into()));
                flag.store(false, Ordering::SeqCst);
                match result {
                    Ok(()) => {
                        on_finished();
                        let snap = check_models_status(&dir_clone);
                        let (total_b, done_msg) = if group_clone == "all" {
                            (
                                snap.total_bytes + snap.v3_total_bytes,
                                "全部 V2 + V3 AI 引擎已就绪并保存至所选磁盘目录",
                            )
                        } else if group_clone == "v3" {
                            (
                                snap.v3_total_bytes,
                                "V3 RVC 基础引擎（ContentVec + RMVPE）已就绪并通过 SHA256 校验",
                            )
                        } else {
                            (
                                snap.total_bytes,
                                "全部 V2 AI 模型已就绪并通过 SHA256 校验",
                            )
                        };
                        let count = snap
                            .models
                            .iter()
                            .filter(|m| group_clone == "all" || m.group == group_clone)
                            .count();
                        let _ = app.emit(
                            "model-download-progress",
                            ModelDownloadProgress {
                                group: group_clone,
                                phase: "done".into(),
                                current_model: String::new(),
                                completed_files: count,
                                total_files: count,
                                downloaded_bytes: total_b,
                                total_bytes: total_b,
                                percent: 100.0,
                                message: done_msg.into(),
                            },
                        );
                    }
                    Err(err) => {
                        let _ = app.emit(
                            "model-download-progress",
                            ModelDownloadProgress {
                                group: group_clone,
                                phase: "error".into(),
                                current_model: String::new(),
                                completed_files: 0,
                                total_files: 0,
                                downloaded_bytes: 0,
                                total_bytes: 0,
                                percent: 0.0,
                                message: err,
                            },
                        );
                    }
                }
            })
            .map_err(|e| {
                self.in_progress.store(false, Ordering::SeqCst);
                format!("无法启动下载线程: {e}")
            })?;

        Ok(check_models_status(&models_dir))
    }
}

pub fn detect_system_proxy() -> Option<ureq::Proxy> {
    if let Some(proxy) = ureq::Proxy::try_from_env() {
        return Some(proxy);
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(proxy_uri) = read_windows_registry_proxy() {
            if let Ok(proxy) = ureq::Proxy::new(&proxy_uri) {
                return Some(proxy);
            }
        }
    }

    None
}

#[cfg(target_os = "windows")]
fn read_windows_registry_proxy() -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const REG_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";

    let enable_out = std::process::Command::new("reg")
        .args(["query", REG_KEY, "/v", "ProxyEnable"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !enable_out.status.success() {
        return None;
    }
    let enable_text = String::from_utf8_lossy(&enable_out.stdout);
    let enabled = enable_text.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.contains("proxyenable") && (lower.ends_with("0x1") || lower.ends_with(" 1"))
    });
    if !enabled {
        return None;
    }

    let server_out = std::process::Command::new("reg")
        .args(["query", REG_KEY, "/v", "ProxyServer"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !server_out.status.success() {
        return None;
    }
    let server_text = String::from_utf8_lossy(&server_out.stdout);
    let raw_server = server_text.lines().find_map(|line| {
        if let Some(pos) = line.find("REG_SZ") {
            let val = line[pos + "REG_SZ".len()..].trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
        None
    })?;

    let selected = if raw_server.contains('=') {
        let mut https_val = None;
        let mut http_val = None;
        let mut first_val = None;
        for part in raw_server.split(';') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            if let Some((k, v)) = part.split_once('=') {
                let k = k.trim().to_ascii_lowercase();
                let v = v.trim();
                if v.is_empty() {
                    continue;
                }
                if first_val.is_none() {
                    first_val = Some(v.to_string());
                }
                if k == "https" {
                    https_val = Some(v.to_string());
                } else if k == "http" {
                    http_val = Some(v.to_string());
                }
            }
        }
        https_val.or(http_val).or(first_val)?
    } else {
        raw_server
    };

    if selected.is_empty() {
        return None;
    }
    if selected.contains("://") {
        Some(selected)
    } else {
        Some(format!("http://{selected}"))
    }
}

pub fn build_http_agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let mut builder = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(std::time::Duration::from_secs(20)))
        .timeout_recv_response(Some(std::time::Duration::from_secs(30)))
        .timeout_recv_body(Some(std::time::Duration::from_secs(600)));
    if let Some(proxy) = detect_system_proxy() {
        builder = builder.proxy(Some(proxy));
    }
    builder.build().into()
}

pub fn build_direct_http_agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .proxy(None)
        .timeout_connect(Some(std::time::Duration::from_secs(20)))
        .timeout_recv_response(Some(std::time::Duration::from_secs(30)))
        .timeout_recv_body(Some(std::time::Duration::from_secs(600)))
        .build()
        .into()
}

pub fn build_candidate_urls(primary_url: &str) -> Vec<String> {
    let mut urls = vec![primary_url.to_string()];
    if let Some(rest) = primary_url.strip_prefix("https://huggingface.co/") {
        urls.push(format!("https://hf-mirror.com/{rest}"));
    } else if primary_url.starts_with("https://raw.githubusercontent.com/") {
        urls.push(format!("https://ghfast.top/{primary_url}"));
    }
    urls
}

pub fn format_ureq_error(err: &ureq::Error) -> String {
    match err {
        ureq::Error::StatusCode(code) => format!("HTTP 状态码 {code}"),
        ureq::Error::Timeout(kind) => format!("请求超时 ({kind:?})"),
        ureq::Error::HostNotFound => "DNS 解析失败 (HostNotFound)".to_string(),
        ureq::Error::ConnectionFailed => "TCP 连接失败 (ConnectionFailed)".to_string(),
        ureq::Error::NativeTls(e) => format!("NativeTls 错误: {e}"),
        ureq::Error::Tls(msg) => format!("TLS 错误: {msg}"),
        ureq::Error::Io(e) => format!("I/O 错误: {e}"),
        other => format!("{other}"),
    }
}

fn run_download_loop(
    app: &AppHandle,
    models_dir: &PathBuf,
    bundled_res_dir: Option<&std::path::Path>,
    group: &str,
) -> Result<(), String> {
    std::fs::create_dir_all(models_dir)
        .map_err(|e| format!("无法创建模型目录 {}: {e}", models_dir.display()))?;

    let agent = build_http_agent();
    let direct_agent = build_direct_http_agent();
    let manifest = load_manifest_from_dir_or_embedded(models_dir);
    let targets: Vec<_> = manifest
        .models
        .into_iter()
        .filter(|m| group == "all" || m.group == group)
        .collect();
    let total_bytes: u64 = targets.iter().map(|m| m.bytes).sum();
    let total_files = targets.len();

    let mut base_downloaded = 0u64;
    let mut completed_files = 0usize;

    for entry in &targets {
        let target_dir = if entry.role == "vc_voice" {
            let d = models_dir.join("voices");
            let _ = std::fs::create_dir_all(&d);
            d
        } else {
            models_dir.clone()
        };
        let target_path = target_dir.join(&entry.filename);
        if let Ok(meta) = std::fs::metadata(&target_path) {
            if meta.is_file() && meta.len() == entry.bytes {
                if verify_file_sha256(&target_path, &entry.sha256).is_ok() {
                    if entry.role == "vc_voice" {
                        ensure_voice_sidecar(&target_path, &entry.name);
                    }
                    base_downloaded += entry.bytes;
                    completed_files += 1;
                    continue;
                }
            }
        }

        // Fast path: if this model is bundled inside the installer package, copy locally (zero download!)
        if let Some(res_dir) = bundled_res_dir {
            let bundled_path = res_dir.join("models").join(&entry.filename);
            if let Ok(meta) = std::fs::metadata(&bundled_path) {
                if meta.is_file() && meta.len() == entry.bytes {
                    let _ = app.emit(
                        "model-download-progress",
                        ModelDownloadProgress {
                            group: group.to_string(),
                            phase: "downloading".into(),
                            current_model: entry.name.clone(),
                            completed_files,
                            total_files,
                            downloaded_bytes: base_downloaded,
                            total_bytes,
                            percent: (base_downloaded as f32 / total_bytes.max(1) as f32 * 100.0)
                                .min(99.0),
                            message: format!("正在释放内置引擎 {}...", entry.name),
                        },
                    );
                    let tmp_path = target_dir.join(format!("{}.tmp", entry.filename));
                    if std::fs::copy(&bundled_path, &tmp_path).is_ok()
                        && verify_file_sha256(&tmp_path, &entry.sha256).is_ok()
                        && std::fs::rename(&tmp_path, &target_path).is_ok()
                    {
                        base_downloaded += entry.bytes;
                        completed_files += 1;
                        continue;
                    }
                    let _ = std::fs::remove_file(&tmp_path);
                }
            }
        }

        let _ = app.emit(
            "model-download-progress",
            ModelDownloadProgress {
                group: group.to_string(),
                phase: "downloading".into(),
                current_model: entry.name.clone(),
                completed_files,
                total_files,
                downloaded_bytes: base_downloaded,
                total_bytes,
                percent: (base_downloaded as f32 / total_bytes.max(1) as f32 * 100.0).min(99.0),
                message: format!("正在下载 {}...", entry.name),
            },
        );

        const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

        let candidates: Vec<(&ureq::Agent, String)> =
            if let Some(rest) = entry.url.strip_prefix("https://huggingface.co/") {
                vec![
                    (&direct_agent, format!("https://hf-mirror.com/{rest}")),
                    (&agent, entry.url.clone()),
                    (&agent, format!("https://hf-mirror.com/{rest}")),
                ]
            } else if entry.url.starts_with("https://raw.githubusercontent.com/") {
                vec![
                    (&agent, entry.url.clone()),
                    (&direct_agent, format!("https://ghfast.top/{}", entry.url)),
                ]
            } else {
                build_candidate_urls(&entry.url)
                    .into_iter()
                    .map(|u| (&agent, u))
                    .collect()
            };

        let tmp_path = target_dir.join(format!("{}.tmp", entry.filename));
        let mut mirror_errors: Vec<String> = Vec::new();
        let mut downloaded_ok = false;

        for (idx, (candidate_agent, url)) in candidates.iter().enumerate() {
            eprintln!(
                "[models] 尝试下载 {} (镜像 {}/{}): {}",
                entry.filename,
                idx + 1,
                candidates.len(),
                url
            );

            let mut call_result = candidate_agent
                .get(url)
                .header("User-Agent", BROWSER_USER_AGENT)
                .call();
            if let Err(ureq::Error::StatusCode(429)) = &call_result {
                eprintln!(
                    "[models] 镜像 {} 返回 HTTP 429 ({})，等待 2 秒后重试一次...",
                    url, entry.filename
                );
                std::thread::sleep(std::time::Duration::from_secs(2));
                call_result = candidate_agent
                    .get(url)
                    .header("User-Agent", BROWSER_USER_AGENT)
                    .call();
            }

            let resp = match call_result {
                Ok(r) => {
                    eprintln!(
                        "[models] 镜像 {} 响应状态码 {} ({})",
                        url,
                        r.status(),
                        entry.filename
                    );
                    r
                }
                Err(e) => {
                    let detail = format_ureq_error(&e);
                    eprintln!(
                        "[models] 镜像 {} 请求失败 ({}): {}",
                        url, entry.filename, detail
                    );
                    mirror_errors.push(format!("{url} -> {detail}"));
                    let _ = std::fs::remove_file(&tmp_path);
                    continue;
                }
            };

            let mut out_file = File::create(&tmp_path)
                .map_err(|e| format!("无法创建临时文件 {}: {e}", tmp_path.display()))?;

            let mut reader = resp.into_body().into_reader();
            let mut buf = [0u8; 64 * 1024];
            let mut file_downloaded = 0u64;
            let mut last_emit_bytes = 0u64;
            let mut stream_err: Option<String> = None;

            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if let Err(e) = out_file.write_all(&buf[..n]) {
                            stream_err = Some(format!("写入 {} 失败: {e}", tmp_path.display()));
                            break;
                        }
                        file_downloaded += n as u64;

                        if file_downloaded - last_emit_bytes >= 512 * 1024 {
                            last_emit_bytes = file_downloaded;
                            let agg = base_downloaded + file_downloaded;
                            let pct = (agg as f32 / total_bytes.max(1) as f32 * 100.0).min(99.0);
                            let _ = app.emit(
                                "model-download-progress",
                                ModelDownloadProgress {
                                    group: group.to_string(),
                                    phase: "downloading".into(),
                                    current_model: entry.name.clone(),
                                    completed_files,
                                    total_files,
                                    downloaded_bytes: agg,
                                    total_bytes,
                                    percent: pct,
                                    message: format!(
                                        "正在下载 {} ({:.1}/{:.1} MB)",
                                        entry.name,
                                        agg as f64 / (1024.0 * 1024.0),
                                        total_bytes as f64 / (1024.0 * 1024.0)
                                    ),
                                },
                            );
                        }
                    }
                    Err(e) => {
                        stream_err = Some(format!("读取 {} 数据流中断: {e}", entry.filename));
                        break;
                    }
                }
            }

            if let Some(detail) = stream_err {
                drop(out_file);
                let _ = std::fs::remove_file(&tmp_path);
                eprintln!(
                    "[models] 镜像 {} 下载流中断 ({}): {}",
                    url, entry.filename, detail
                );
                mirror_errors.push(format!("{url} -> {detail}"));
                continue;
            }

            if let Err(e) = out_file.flush() {
                drop(out_file);
                let _ = std::fs::remove_file(&tmp_path);
                let detail = format!("刷新 {} 缓存失败: {e}", tmp_path.display());
                eprintln!(
                    "[models] 镜像 {} 写入刷新失败 ({}): {}",
                    url, entry.filename, detail
                );
                mirror_errors.push(format!("{url} -> {detail}"));
                continue;
            }
            drop(out_file);

            let _ = app.emit(
                "model-download-progress",
                ModelDownloadProgress {
                    group: group.to_string(),
                    phase: "verifying".into(),
                    current_model: entry.name.clone(),
                    completed_files,
                    total_files,
                    downloaded_bytes: base_downloaded + file_downloaded,
                    total_bytes,
                    percent: ((base_downloaded + file_downloaded) as f32
                        / total_bytes.max(1) as f32
                        * 100.0)
                        .min(99.0),
                    message: format!("正在校验 {} SHA256...", entry.name),
                },
            );

            if let Err(err) = verify_file_sha256(&tmp_path, &entry.sha256) {
                let _ = std::fs::remove_file(&tmp_path);
                eprintln!(
                    "[models] 镜像 {} SHA256 校验失败 ({}): {}",
                    url, entry.filename, err
                );
                mirror_errors.push(format!("{url} -> SHA256 校验失败: {err}"));
                continue;
            }

            std::fs::rename(&tmp_path, &target_path)
                .map_err(|e| format!("保存模型 {} 失败: {e}", target_path.display()))?;

            if entry.role == "vc_voice" {
                ensure_voice_sidecar(&target_path, &entry.name);
            }

            downloaded_ok = true;
            break;
        }

        if !downloaded_ok {
            return Err(format!(
                "下载 {} 失败，所有镜像均不可用:\n{}",
                entry.filename,
                mirror_errors.join("\n")
            ));
        }

        base_downloaded += entry.bytes;
        completed_files += 1;
    }

    Ok(())
}

fn ensure_voice_sidecar(onnx_path: &std::path::Path, display_name: &str) {
    let json_path = onnx_path.with_extension("json");
    if json_path.is_file() {
        return;
    }
    let meta = serde_json::json!({
        "displayName": display_name,
        "defaultPitch": 12.0,
        "sampleRate": 40000,
    });
    if let Ok(text) = serde_json::to_string_pretty(&meta) {
        let _ = std::fs::write(&json_path, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_agent_uses_native_tls_without_panicking() {
        let agent = build_http_agent();
        // Verify HTTPS HEAD request succeeds with NativeTls (never panics on missing rustls)
        let res = agent
            .head("https://raw.githubusercontent.com/snakers4/silero-vad/master/src/silero_vad/data/silero_vad.onnx")
            .header("User-Agent", "VoiceClean-Test")
            .call();
        assert!(res.is_ok(), "HTTPS HEAD with NativeTls should succeed: {:?}", res.err());
    }
}
