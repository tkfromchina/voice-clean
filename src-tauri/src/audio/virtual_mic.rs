//! One-click virtual microphone (WHQL-signed VB-CABLE) installer & Windows default-mic switcher.
//!
//! - Downloads official Microsoft WHQL-signed VB-CABLE Driver Pack (1.3 MB) via NativeTls.
//! - Launches elevated silent installer (`VBCABLE_Setup_x64.exe -i -h`) with a single UAC prompt.
//! - Provides 1-click Windows default recording device switching (`IPolicyConfig::SetDefaultEndpoint`)
//!   so Discord / WeChat / Games automatically receive VoiceClean's processed audio.

use crate::models::build_http_agent;
use serde::Serialize;
use std::io::Write;
use std::path::{Path, PathBuf};

#[cfg(target_os = "windows")]
pub const VBCABLE_URL: &str = "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack45.zip";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VirtualMicStatus {
    pub installed: bool,
    pub is_system_default_mic: bool,
    pub virtual_output_id: Option<String>,
    pub virtual_output_name: Option<String>,
    pub virtual_input_id: Option<String>,
    pub virtual_input_name: Option<String>,
}

/// Install the official WHQL-signed VB-CABLE driver on Windows.
/// Uses the bundled installer archive inside the app package first (zero download),
/// and extracts into `data_dir/.tmp-vbcable` (e.g. on D: drive) to avoid C: drive temp bloat.
pub fn install_virtual_mic_driver(
    bundled_res_dir: Option<&Path>,
    data_dir: &Path,
) -> Result<String, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (bundled_res_dir, data_dir);
        return Err("一键安装虚拟麦克风驱动仅支持 Windows 11/10；macOS 请使用 BlackHole 2ch。".into());
    }

    #[cfg(target_os = "windows")]
    {
        let work_dir = data_dir.join(".tmp-vbcable");
        let _ = std::fs::remove_dir_all(&work_dir);
        std::fs::create_dir_all(&work_dir)
            .map_err(|e| format!("无法创建临时安装目录 ({}): {e}", work_dir.display()))?;

        let zip_path = work_dir.join("VBCABLE_Driver_Pack45.zip");

        // Prefer bundled archive inside the NSIS installer (100% offline, instant)
        let bundled_zip = bundled_res_dir
            .map(|d| d.join("vbcable").join("VBCABLE_Driver_Pack45.zip"))
            .filter(|p| p.is_file());

        if let Some(src_zip) = bundled_zip {
            std::fs::copy(&src_zip, &zip_path)
                .map_err(|e| format!("读取内置虚拟声卡驱动包失败: {e}"))?;
        } else {
            download_to_file(VBCABLE_URL, &zip_path)?;
        }

        let extract_dir = work_dir.join("extracted");
        std::fs::create_dir_all(&extract_dir)
            .map_err(|e| format!("无法创建解压目录: {e}"))?;

        // Extract zip using built-in Windows PowerShell Expand-Archive
        let expand_cmd = format!(
            "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
            escape_ps(&zip_path),
            escape_ps(&extract_dir)
        );
        let expand_status = std::process::Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &expand_cmd])
            .status()
            .map_err(|e| format!("解压驱动包失败: {e}"))?;
        if !expand_status.success() {
            return Err("解压虚拟麦克风驱动包失败，请重试。".into());
        }

        let setup_exe = extract_dir.join("VBCABLE_Setup_x64.exe");
        if !setup_exe.is_file() {
            return Err("驱动包内未找到 VBCABLE_Setup_x64.exe。".into());
        }

        // Launch elevated silent install (-i -h) via UAC and wait for completion
        let install_cmd = format!(
            "$p = Start-Process -FilePath '{}' -ArgumentList '-i','-h' -WorkingDirectory '{}' -Verb RunAs -PassThru -Wait; exit $p.ExitCode",
            escape_ps(&setup_exe),
            escape_ps(&extract_dir)
        );
        let install_status = std::process::Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &install_cmd])
            .status()
            .map_err(|e| format!("启动管理员安装程序失败（请确认点击了 UAC 允许）: {e}"))?;

        let _ = std::fs::remove_dir_all(&work_dir);

        if !install_status.success() {
            return Err(
                "虚拟麦克风安装未完成（可能取消了管理员授权），请重试并点击「是」。".into(),
            );
        }

        Ok("虚拟麦克风驱动安装成功！已自动连接路由。".into())
    }
}

#[cfg(target_os = "windows")]
fn escape_ps(path: &PathBuf) -> String {
    path.to_string_lossy().replace('\'', "''")
}

#[allow(dead_code)]
fn download_to_file(url: &str, dst: &PathBuf) -> Result<(), String> {
    let agent = build_http_agent();
    let resp = agent
        .get(url)
        .header("User-Agent", "VoiceClean-Desktop")
        .call()
        .map_err(|e| format!("下载虚拟麦克风驱动包失败（网络错误）: {e}"))?;

    let mut reader = resp.into_body().into_reader();
    let mut file =
        std::fs::File::create(dst).map_err(|e| format!("创建驱动临时文件失败: {e}"))?;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = std::io::Read::read(&mut reader, &mut buf)
            .map_err(|e| format!("读取驱动包数据中断: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("写入驱动包失败: {e}"))?;
    }
    file.flush().map_err(|e| format!("刷新缓存失败: {e}"))?;
    Ok(())
}

/// Set the Windows system default audio endpoint (Console + Multimedia + Communications roles)
/// using Windows `IPolicyConfig::SetDefaultEndpoint` COM interface.
pub fn set_system_default_endpoint(device_id: &str) -> Result<(), String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = device_id;
        return Err("一键设为系统默认麦克风仅支持 Windows 11/10。".into());
    }

    #[cfg(target_os = "windows")]
    {
        use std::ffi::c_void;
        use windows::core::{GUID, HRESULT};
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
        };

        // CLSID_CPolicyConfigClient: {870af99c-171d-4f9e-af0d-e63df40c2bc9}
        const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
        // IID_IPolicyConfig: {f8679f50-850a-41cf-9c72-430f290290c8}
        const IID_POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

        type SetDefaultEndpointFn = unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32;
        type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;

        let wide: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();

        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

            // Create raw COM object via IUnknown, then QueryInterface for IID_POLICY_CONFIG
            let unk: windows::core::IUnknown =
                CoCreateInstance(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL)
                    .map_err(|e| format!("初始化 Windows 音频策略服务失败: {e}"))?;

            let mut raw_ptr: *mut c_void = std::ptr::null_mut();
            let qi_hr: HRESULT = windows::core::Interface::query(&unk, &IID_POLICY_CONFIG, &mut raw_ptr);
            if qi_hr.is_err() || raw_ptr.is_null() {
                CoUninitialize();
                return Err(format!("当前 Windows 版本不支持自动切换默认麦克风 ({qi_hr:?})"));
            }

            let vtable = *(raw_ptr as *const *const *const c_void);
            // IPolicyConfig vtable slot 13 = SetDefaultEndpoint(PCWSTR, ERole)
            let set_default: SetDefaultEndpointFn = std::mem::transmute(*vtable.add(13));
            // IUnknown vtable slot 2 = Release()
            let release: ReleaseFn = std::mem::transmute(*vtable.add(2));

            // Apply to all 3 roles: eConsole (0), eMultimedia (1), eCommunications (2)
            let mut last_hr = 0i32;
            for role in 0..=2 {
                let hr = set_default(raw_ptr, wide.as_ptr(), role);
                if hr < 0 {
                    last_hr = hr;
                }
            }

            release(raw_ptr);
            CoUninitialize();

            if last_hr < 0 {
                return Err(format!("设置系统默认麦克风失败 (HRESULT 0x{:08X})", last_hr as u32));
            }
            Ok(())
        }
    }
}
