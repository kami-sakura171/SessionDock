//! 应用内自动更新：
//!   - 仅查询 GitHub Releases API 对比版本与获取更新日志，绝不替用户擅自决定更新
//!   - 支持可选镜像/代理前缀（方便国内网络环境）
//!   - 支持便携版原地自替换重启（SessionDock.exe -> .old -> 新版重启）与安装版静默更新

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

const REPO_API_LATEST: &str = "https://api.github.com/repos/kami-sakura171/SessionDock/releases/latest";
const ALLOWED_GITHUB_PREFIXES: &[&str] = &[
    "https://github.com/kami-sakura171/SessionDock/",
    "https://objects.githubusercontent.com/",
    "https://release-assets.githubusercontent.com/",
];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_name: String,
    pub notes: String,
    pub published_at: Option<String>,
    pub html_url: String,
    pub mode: String,
    pub asset_name: Option<String>,
    pub asset_size: Option<u64>,
    pub download_url: Option<String>,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgress {
    pub stage: String,
    pub downloaded: u64,
    pub total: Option<u64>,
}

fn parse_semver(v: &str) -> Option<(u64, u64, u64)> {
    let trimmed = v.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?.trim();
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(c), Some(l)) => l > c,
        _ => false,
    }
}

pub fn apply_mirror(raw_url: &str, mirror: Option<&str>) -> String {
    let Some(m) = mirror.map(str::trim).filter(|s| !s.is_empty()) else {
        return raw_url.to_string();
    };
    if m.ends_with('/') || m.ends_with('=') {
        format!("{m}{raw_url}")
    } else {
        format!("{m}/{raw_url}")
    }
}

fn validate_download_url(url: &str, mirror: Option<&str>) -> Result<(), String> {
    let raw = if let Some(m) = mirror.map(str::trim).filter(|s| !s.is_empty()) {
        let with_slash = if m.ends_with('/') || m.ends_with('=') {
            m.to_string()
        } else {
            format!("{m}/")
        };
        url.strip_prefix(m)
            .or_else(|| url.strip_prefix(&with_slash))
            .unwrap_or(url)
    } else {
        url
    };
    if ALLOWED_GITHUB_PREFIXES.iter().any(|p| raw.starts_with(p)) {
        Ok(())
    } else {
        Err("仅允许从 SessionDock 官方 GitHub Releases 下载更新".to_string())
    }
}

fn detect_install_mode() -> String {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let has_uninstaller = dir.join("uninstall.exe").exists()
                || dir.join("Uninstall SessionDock.exe").exists();
            if has_uninstaller {
                return "nsis".to_string();
            }
        }
    }
    "portable".to_string()
}

fn pick_asset<'a>(assets: &'a [Value], mode: &str) -> Option<&'a Value> {
    let is_portable = |name: &str| {
        let low = name.to_ascii_lowercase();
        low == "sessiondock.exe" || (low.contains("portable") && low.ends_with(".exe"))
    };
    let is_setup = |name: &str| {
        let low = name.to_ascii_lowercase();
        low.contains("setup") && low.ends_with(".exe")
    };

    let find_by = |pred: &dyn Fn(&str) -> bool| -> Option<&'a Value> {
        assets.iter().find(|a| {
            a.get("name")
                .and_then(Value::as_str)
                .is_some_and(pred)
        })
    };

    if mode == "portable" {
        find_by(&is_portable).or_else(|| find_by(&is_setup))
    } else {
        find_by(&is_setup).or_else(|| find_by(&is_portable))
    }
}

fn build_client(timeout_secs: u64) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent(format!("SessionDock/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("初始化网络客户端失败：{e}"))
}

/// 启动时清理上次便携版原地更新留下的 .old 与临时安装包
pub fn cleanup_old_files() {
    if let Ok(exe) = std::env::current_exe() {
        let old = PathBuf::from(format!("{}.old", exe.to_string_lossy()));
        if old.exists() {
            let _ = fs::remove_file(&old);
        }
    }
    let tmp_dir = std::env::temp_dir().join("SessionDock-update");
    if tmp_dir.exists() {
        let _ = fs::remove_dir_all(&tmp_dir);
    }
}

#[tauri::command(async)]
pub fn update_check(mirror: Option<String>) -> Result<UpdateCheckResult, String> {
    let client = build_client(15)?;
    let mirror_ref = mirror.as_deref();

    // 优先直连 GitHub API；若失败且配置了镜像前缀，回退通过镜像请求 GitHub API
    let direct = client
        .get(REPO_API_LATEST)
        .header("Accept", "application/vnd.github+json")
        .send();

    let resp = match direct {
        Ok(r) if r.status().is_success() => r,
        other => {
            if let Some(m) = mirror_ref.map(str::trim).filter(|s| !s.is_empty()) {
                let proxied = apply_mirror(REPO_API_LATEST, Some(m));
                client
                    .get(&proxied)
                    .header("Accept", "application/vnd.github+json")
                    .send()
                    .map_err(|e| format!("检查更新失败：{e}"))?
            } else {
                match other {
                    Ok(r) => return Err(format!("GitHub API 返回状态 {}", r.status())),
                    Err(e) => return Err(format!("检查更新失败：{e}")),
                }
            }
        }
    };

    if !resp.status().is_success() {
        return Err(format!("检查更新失败：HTTP {}", resp.status()));
    }

    let json: Value = resp
        .json()
        .map_err(|e| format!("解析版本信息失败：{e}"))?;

    let current_version = env!("CARGO_PKG_VERSION").to_string();
    let tag_name = json
        .get("tag_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let latest_version = tag_name.trim_start_matches(['v', 'V']).to_string();
    let release_name = json
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&tag_name)
        .to_string();
    let notes = json
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let published_at = json
        .get("published_at")
        .and_then(Value::as_str)
        .map(|s| s.to_string());
    let html_url = json
        .get("html_url")
        .and_then(Value::as_str)
        .unwrap_or("https://github.com/kami-sakura171/SessionDock/releases")
        .to_string();

    let mode = detect_install_mode();
    let assets = json
        .get("assets")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let chosen = pick_asset(assets, &mode);
    let asset_name = chosen
        .and_then(|a| a.get("name"))
        .and_then(Value::as_str)
        .map(|s| s.to_string());
    let asset_size = chosen.and_then(|a| a.get("size")).and_then(Value::as_u64);
    let raw_dl = chosen
        .and_then(|a| a.get("browser_download_url"))
        .and_then(Value::as_str)
        .map(|s| s.to_string());
    let download_url = raw_dl.map(|u| apply_mirror(&u, mirror_ref));
    let sha256 = chosen
        .and_then(|a| a.get("digest"))
        .and_then(Value::as_str)
        .and_then(|d| d.strip_prefix("sha256:"))
        .map(|s| s.to_ascii_lowercase());

    let has_update = is_newer_version(&current_version, &latest_version);

    Ok(UpdateCheckResult {
        current_version,
        latest_version,
        has_update,
        release_name,
        notes,
        published_at,
        html_url,
        mode,
        asset_name,
        asset_size,
        download_url,
        sha256,
    })
}

fn emit_progress(app: &AppHandle, stage: &str, downloaded: u64, total: Option<u64>) {
    let _ = app.emit(
        "update:progress",
        UpdateProgress {
            stage: stage.to_string(),
            downloaded,
            total,
        },
    );
}

fn spawn_detached(exe: &Path, args: &[&str]) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        Command::new(exe)
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("启动更新程序失败：{e}"))?;
        return Ok(());
    }
    #[cfg(not(windows))]
    {
        Command::new(exe)
            .args(args)
            .spawn()
            .map_err(|e| format!("启动更新程序失败：{e}"))?;
        Ok(())
    }
}

#[tauri::command(async)]
pub fn update_download_and_apply(
    app: AppHandle,
    download_url: String,
    asset_name: String,
    expected_sha256: Option<String>,
    mirror: Option<String>,
) -> Result<(), String> {
    validate_download_url(&download_url, mirror.as_deref())?;

    let client = build_client(300)?;
    let mut resp = client
        .get(&download_url)
        .send()
        .map_err(|e| format!("下载更新失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("下载更新失败：HTTP {}", resp.status()));
    }

    let total = resp.content_length();
    emit_progress(&app, "downloading", 0, total);

    let tmp_dir = std::env::temp_dir().join("SessionDock-update");
    fs::create_dir_all(&tmp_dir).map_err(|e| e.to_string())?;
    let safe_asset = Path::new(&asset_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("SessionDock-update.exe");
    let tmp_file = tmp_dir.join(safe_asset);

    let mut out = Vec::with_capacity(total.unwrap_or(6 * 1024 * 1024) as usize);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now();

    loop {
        let n = resp
            .read(&mut buf)
            .map_err(|e| format!("读取下载流失败：{e}"))?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        hasher.update(&buf[..n]);
        downloaded += n as u64;
        if last_emit.elapsed() >= Duration::from_millis(80) {
            emit_progress(&app, "downloading", downloaded, total);
            last_emit = Instant::now();
        }
    }
    emit_progress(&app, "verifying", downloaded, Some(downloaded));

    if let Some(expected) = expected_sha256
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
    {
        let actual: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if actual != expected {
            return Err(format!(
                "文件 SHA-256 校验失败，已中止更新（预期 {expected}，实际 {actual}）"
            ));
        }
    }

    emit_progress(&app, "applying", downloaded, Some(downloaded));

    let is_setup_exe = safe_asset.to_ascii_lowercase().contains("setup");
    let current_exe = std::env::current_exe().map_err(|e| e.to_string())?;

    if !is_setup_exe {
        // 便携版：写到同目录 .new，重命名运行中的 exe 为 .old，再改名并重启
        let exe_dir = current_exe.parent().ok_or("无法定位程序目录")?;
        let new_exe = exe_dir.join("SessionDock.exe.new");
        let old_exe = PathBuf::from(format!("{}.old", current_exe.to_string_lossy()));
        fs::write(&new_exe, &out).map_err(|e| format!("写入新程序失败：{e}"))?;
        if old_exe.exists() {
            let _ = fs::remove_file(&old_exe);
        }
        fs::rename(&current_exe, &old_exe).map_err(|e| format!("备份旧程序失败：{e}"))?;
        if let Err(e) = fs::rename(&new_exe, &current_exe) {
            let _ = fs::rename(&old_exe, &current_exe);
            return Err(format!("替换新程序失败：{e}"));
        }
        Command::new(&current_exe)
            .spawn()
            .map_err(|e| format!("重启新版失败：{e}"))?;
        app.exit(0);
        return Ok(());
    }

    // 安装版：落地到临时目录；已安装过则静默覆盖升级并自动重启，便携版回退到安装包时弹出向导让用户选目录
    fs::write(&tmp_file, &out).map_err(|e| format!("写入安装包失败：{e}"))?;
    let install_mode = detect_install_mode();
    let cmd_line = if install_mode == "nsis" {
        format!(
            "start /wait \"\" \"{}\" /S & start \"\" \"{}\"",
            tmp_file.to_string_lossy(),
            current_exe.to_string_lossy()
        )
    } else {
        format!("start \"\" \"{}\"", tmp_file.to_string_lossy())
    };
    spawn_detached(Path::new("cmd.exe"), &["/C", &cmd_line])?;
    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison() {
        assert!(is_newer_version("0.2.0", "0.2.1"));
        assert!(is_newer_version("0.2.0", "v0.3.0"));
        assert!(is_newer_version("0.2.9", "0.10.0"));
        assert!(!is_newer_version("0.2.0", "0.2.0"));
        assert!(!is_newer_version("0.2.1", "0.2.0"));
    }

    #[test]
    fn mirror_prefix_formatting() {
        assert_eq!(
            apply_mirror("https://github.com/a/b", None),
            "https://github.com/a/b"
        );
        assert_eq!(
            apply_mirror("https://github.com/a/b", Some("https://gh-proxy.com/")),
            "https://gh-proxy.com/https://github.com/a/b"
        );
        assert_eq!(
            apply_mirror("https://github.com/a/b", Some("https://gh-proxy.com")),
            "https://gh-proxy.com/https://github.com/a/b"
        );
    }
}
