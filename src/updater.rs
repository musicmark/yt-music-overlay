use crate::config::APP_VERSION;
use serde::Deserialize;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;
use windows::core::{w, HSTRING};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const GITHUB_RELEASES_API: &str =
    "https://api.github.com/repos/musicmark/yt-music-overlay/releases/latest";
const ALLOWED_RELEASE_URL_PREFIX: &str =
    "https://github.com/musicmark/yt-music-overlay/releases/";
const ALLOWED_ASSET_URL_PREFIX: &str =
    "https://github.com/musicmark/yt-music-overlay/releases/download/";
const DEFAULT_RELEASES_URL: &str =
    "https://github.com/musicmark/yt-music-overlay/releases/latest";
const TARGET_EXE_ASSET_NAME: &str = "yt-music-overlay.exe";
const MAX_RELEASE_BODY_BYTES: u64 = 256 * 1024;
const MIN_UPDATE_EXE_BYTES: u64 = 100 * 1024;
const MAX_UPDATE_EXE_BYTES: u64 = 50 * 1024 * 1024;
pub const POST_UPDATE_ARG: &str = "--post-update";

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub version: String,
    pub release_url: String,
    pub exe_download_url: Option<String>,
    pub exe_size: u64,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

pub fn check_latest_release() -> Option<UpdateInfo> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(8)))
        .build()
        .into();

    let mut resp = agent
        .get(GITHUB_RELEASES_API)
        .header("User-Agent", &format!("yt-music-overlay/{APP_VERSION}"))
        .header("Accept", "application/vnd.github+json")
        .call()
        .ok()?;

    let body = resp
        .body_mut()
        .with_config()
        .limit(MAX_RELEASE_BODY_BYTES)
        .read_to_string()
        .ok()?;
    let release: GitHubRelease = serde_json::from_str(&body).ok()?;
    if release.draft || release.prerelease {
        return None;
    }

    let latest = normalize_version(&release.tag_name);
    if !is_newer_version(APP_VERSION, latest) {
        return None;
    }

    let release_url = if is_safe_release_url(&release.html_url) {
        release.html_url
    } else {
        DEFAULT_RELEASES_URL.to_string()
    };

    let exe_asset = release.assets.iter().find(|a| {
        a.name.eq_ignore_ascii_case(TARGET_EXE_ASSET_NAME)
            && is_safe_asset_url(&a.browser_download_url)
    });

    Some(UpdateInfo {
        version: latest.to_string(),
        release_url,
        exe_download_url: exe_asset.map(|a| a.browser_download_url.clone()),
        exe_size: exe_asset.map(|a| a.size).unwrap_or(0),
    })
}

fn sibling_with_suffix(exe_path: &Path, suffix: &str) -> PathBuf {
    let mut os = exe_path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// Cleans up leftover `.old` / `.new` files from a previous self-update.
/// When launched with `--post-update`, waits briefly for the previous process to exit
/// so its binary and WebView2 locks are completely released before UI initialization.
pub fn handle_post_update_startup() {
    let Ok(exe_path) = std::env::current_exe() else {
        return;
    };
    let old_path = sibling_with_suffix(&exe_path, ".old");
    let new_path = sibling_with_suffix(&exe_path, ".new");
    let _ = fs::remove_file(&new_path);

    let is_post_update = std::env::args().any(|a| a == POST_UPDATE_ARG);
    if !old_path.exists() {
        return;
    }

    if is_post_update {
        for _ in 0..40 {
            if fs::remove_file(&old_path).is_ok() {
                // Give the old process's WebView2 child processes a moment to settle
                thread::sleep(Duration::from_millis(180));
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
    } else {
        let _ = fs::remove_file(&old_path);
    }
}

/// Downloads the release binary, validates it, and atomically swaps it with the running executable.
/// Returns the executable path to spawn on success.
pub fn download_and_replace_self<F>(info: &UpdateInfo, mut on_progress: F) -> Result<PathBuf, String>
where
    F: FnMut(u8),
{
    let download_url = info
        .exe_download_url
        .as_deref()
        .filter(|u| is_safe_asset_url(u))
        .ok_or_else(|| "릴리즈에 자동 업데이트용 exe 파일이 없습니다.".to_string())?;

    let current_exe = std::env::current_exe().map_err(|e| format!("실행 경로 확인 실패: {e}"))?;
    let new_path = sibling_with_suffix(&current_exe, ".new");
    let old_path = sibling_with_suffix(&current_exe, ".old");
    let _ = fs::remove_file(&new_path);

    on_progress(1);

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(90)))
        .max_redirects(5)
        .build()
        .into();

    let mut resp = agent
        .get(download_url)
        .header("User-Agent", &format!("yt-music-overlay/{APP_VERSION}"))
        .call()
        .map_err(|e| format!("다운로드 연결 실패: {e}"))?;

    let total_bytes = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .or((info.exe_size > 0).then_some(info.exe_size));

    if let Some(total) = total_bytes
        && total > MAX_UPDATE_EXE_BYTES
    {
        return Err("다운로드 파일 크기가 허용 한도를 초과했습니다.".to_string());
    }

    let download_result = (|| -> Result<(), String> {
        let mut out = File::create(&new_path)
            .map_err(|e| format!("임시 파일 생성 실패 (권한 확인 필요): {e}"))?;
        let mut reader = resp.body_mut().as_reader();
        let mut buf = [0u8; 32 * 1024];
        let mut downloaded: u64 = 0;
        let mut last_pct: u8 = 1;
        let mut header_checked = false;

        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("다운로드 중 오류: {e}"))?;
            if n == 0 {
                break;
            }
            if !header_checked {
                if n < 2 || &buf[..2] != b"MZ" {
                    return Err("유효한 Windows 실행 파일(PE)이 아닙니다.".to_string());
                }
                header_checked = true;
            }
            downloaded = downloaded.saturating_add(n as u64);
            if downloaded > MAX_UPDATE_EXE_BYTES {
                return Err("다운로드 파일 크기가 허용 한도를 초과했습니다.".to_string());
            }
            out.write_all(&buf[..n])
                .map_err(|e| format!("파일 쓰기 실패: {e}"))?;

            if let Some(total) = total_bytes
                && total > 0
            {
                let pct = ((downloaded.saturating_mul(95)) / total).clamp(1, 95) as u8;
                if pct > last_pct {
                    last_pct = pct;
                    on_progress(pct);
                }
            }
        }

        if downloaded < MIN_UPDATE_EXE_BYTES {
            return Err("다운로드된 파일이 손상되었습니다.".to_string());
        }
        out.sync_all()
            .map_err(|e| format!("파일 동기화 실패: {e}"))?;
        Ok(())
    })();

    if let Err(err) = download_result {
        let _ = fs::remove_file(&new_path);
        return Err(err);
    }

    on_progress(98);

    // Atomic swap on Windows: rename running exe -> .old, rename .new -> current exe
    let _ = fs::remove_file(&old_path);
    if let Err(e) = fs::rename(&current_exe, &old_path) {
        let _ = fs::remove_file(&new_path);
        return Err(format!("기존 파일 백업 실패: {e}"));
    }

    if let Err(e) = fs::rename(&new_path, &current_exe) {
        // Rollback so the app never ends up missing its binary
        let _ = fs::rename(&old_path, &current_exe);
        let _ = fs::remove_file(&new_path);
        return Err(format!("새 버전 교체 실패: {e}"));
    }

    on_progress(100);
    Ok(current_exe)
}

pub fn spawn_updated_binary(exe_path: &Path) -> Result<(), String> {
    Command::new(exe_path)
        .arg(POST_UPDATE_ARG)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("재시작 실패: {e}"))
}

fn is_safe_release_url(url: &str) -> bool {
    url.starts_with(ALLOWED_RELEASE_URL_PREFIX)
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn is_safe_asset_url(url: &str) -> bool {
    url.starts_with(ALLOWED_ASSET_URL_PREFIX)
        && url.to_ascii_lowercase().ends_with(".exe")
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

pub fn open_url_in_browser(url: &str) {
    if !url.starts_with("https://")
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return;
    }
    let h_url = HSTRING::from(url);
    unsafe {
        ShellExecuteW(None, w!("open"), &h_url, None, None, SW_SHOWNORMAL);
    }
}

fn normalize_version(v: &str) -> &str {
    v.trim().trim_start_matches(['v', 'V'])
}

fn parse_semver_tuple(v: &str) -> Option<(u64, u64, u64)> {
    let core = normalize_version(v).split(['-', '+']).next()?.trim();
    if core.is_empty() {
        return None;
    }
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts
        .next()
        .map(|s| s.parse::<u64>())
        .transpose()
        .ok()?
        .unwrap_or(0);
    let patch = parts
        .next()
        .map(|s| s.parse::<u64>())
        .transpose()
        .ok()?
        .unwrap_or(0);
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver_tuple(current), parse_semver_tuple(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{is_newer_version, is_safe_asset_url, is_safe_release_url};

    #[test]
    fn compares_semver_versions() {
        assert!(is_newer_version("0.1.0", "0.1.1"));
        assert!(is_newer_version("0.1.0", "v0.2.0"));
        assert!(is_newer_version("0.1.0", "V1.0.0"));
        assert!(!is_newer_version("0.1.0", "0.1.0"));
        assert!(!is_newer_version("0.1.0", "v0.1.0"));
        assert!(!is_newer_version("0.2.0", "0.1.9"));
        assert!(!is_newer_version("0.1.0", "invalid"));
    }

    #[test]
    fn validates_release_urls() {
        assert!(is_safe_release_url(
            "https://github.com/musicmark/yt-music-overlay/releases/tag/v0.2.0"
        ));
        assert!(!is_safe_release_url(
            "https://github.com/other/repo/releases/tag/v1.0.0"
        ));
        assert!(!is_safe_release_url(
            "http://github.com/musicmark/yt-music-overlay/releases/tag/v0.2.0"
        ));
        assert!(!is_safe_release_url(
            "https://github.com/musicmark/yt-music-overlay/releases/tag/v0.2.0\nfoo"
        ));
    }

    #[test]
    fn validates_asset_urls() {
        assert!(is_safe_asset_url(
            "https://github.com/musicmark/yt-music-overlay/releases/download/v0.2.0/yt-music-overlay.exe"
        ));
        assert!(!is_safe_asset_url(
            "https://github.com/other/repo/releases/download/v0.2.0/yt-music-overlay.exe"
        ));
        assert!(!is_safe_asset_url(
            "https://github.com/musicmark/yt-music-overlay/releases/download/v0.2.0/script.bat"
        ));
    }
}
