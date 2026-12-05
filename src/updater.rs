use crate::config::APP_VERSION;
use serde::Deserialize;
use std::time::Duration;
use windows::core::{w, HSTRING};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const GITHUB_RELEASES_API: &str =
    "https://api.github.com/repos/musicmark/yt-music-overlay/releases/latest";
const ALLOWED_RELEASE_URL_PREFIX: &str =
    "https://github.com/musicmark/yt-music-overlay/releases/";
const DEFAULT_RELEASES_URL: &str =
    "https://github.com/musicmark/yt-music-overlay/releases/latest";
const MAX_RELEASE_BODY_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub version: String,
    pub release_url: String,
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

    Some(UpdateInfo {
        version: latest.to_string(),
        release_url,
    })
}

fn is_safe_release_url(url: &str) -> bool {
    url.starts_with(ALLOWED_RELEASE_URL_PREFIX)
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
    use super::{is_newer_version, is_safe_release_url};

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
        assert!(!is_safe_release_url("https://github.com/other/repo/releases/tag/v1.0.0"));
        assert!(!is_safe_release_url("http://github.com/musicmark/yt-music-overlay/releases/tag/v0.2.0"));
        assert!(!is_safe_release_url("https://github.com/musicmark/yt-music-overlay/releases/tag/v0.2.0\nfoo"));
    }
}
