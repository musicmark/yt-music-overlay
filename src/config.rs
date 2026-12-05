use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomStyle {
    #[serde(default = "default_custom_bg_color")]
    pub bg_color: String,
    #[serde(default = "default_custom_bg_opacity")]
    pub bg_opacity: u8,
    #[serde(default = "default_custom_text_color")]
    pub text_color: String,
    #[serde(default = "default_custom_thumb_size")]
    pub thumb_size: u32,
    #[serde(default = "default_custom_thumb_ratio_w")]
    pub thumb_ratio_w: u32,
    #[serde(default = "default_custom_thumb_ratio_h")]
    pub thumb_ratio_h: u32,
    #[serde(default = "default_custom_width")]
    pub width: u32,
    #[serde(default = "default_custom_height")]
    pub height: u32,
}

fn default_custom_bg_color() -> String {
    "#121216".to_string()
}

fn default_custom_bg_opacity() -> u8 {
    72
}

fn default_custom_text_color() -> String {
    "#FFFFFF".to_string()
}

fn default_custom_thumb_size() -> u32 {
    62
}

fn default_custom_thumb_ratio_w() -> u32 {
    1
}

fn default_custom_thumb_ratio_h() -> u32 {
    1
}

fn default_custom_width() -> u32 {
    600
}

fn default_custom_height() -> u32 {
    108
}

impl Default for CustomStyle {
    fn default() -> Self {
        Self {
            bg_color: default_custom_bg_color(),
            bg_opacity: default_custom_bg_opacity(),
            text_color: default_custom_text_color(),
            thumb_size: default_custom_thumb_size(),
            thumb_ratio_w: default_custom_thumb_ratio_w(),
            thumb_ratio_h: default_custom_thumb_ratio_h(),
            width: default_custom_width(),
            height: default_custom_height(),
        }
    }
}

impl CustomStyle {
    pub fn sanitize(&mut self) {
        self.bg_opacity = self.bg_opacity.min(100);
        self.thumb_size = self.thumb_size.clamp(32, 120);
        self.thumb_ratio_w = self.thumb_ratio_w.clamp(1, 32);
        self.thumb_ratio_h = self.thumb_ratio_h.clamp(1, 32);
        self.width = self.width.clamp(380, 1000);
        self.height = self.height.clamp(76, 180);
        self.bg_color = normalize_hex_color(&self.bg_color).unwrap_or_else(default_custom_bg_color);
        self.text_color =
            normalize_hex_color(&self.text_color).unwrap_or_else(default_custom_text_color);
    }
}

fn normalize_hex_color(s: &str) -> Option<String> {
    let h = s.trim().trim_start_matches('#');
    if !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    if h.len() == 6 {
        Some(format!("#{}", h.to_ascii_uppercase()))
    } else if h.len() == 3 {
        let mut out = String::with_capacity(7);
        out.push('#');
        for ch in h.chars() {
            let up = ch.to_ascii_uppercase();
            out.push(up);
            out.push(up);
        }
        Some(out)
    } else {
        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_app_version")]
    pub app_version: String,
    pub overlay_x: Option<i32>,
    pub overlay_y: Option<i32>,
    #[serde(default = "default_true")]
    pub always_on_top: bool,
    #[serde(default)]
    pub position_locked: bool,
    #[serde(default)]
    pub click_through_bg: bool,
    #[serde(default)]
    pub auto_start: bool,
    #[serde(default = "default_size")]
    pub overlay_size: String,
    #[serde(default = "default_bg_style")]
    pub bg_style: String,
    #[serde(default)]
    pub custom_style: CustomStyle,
    #[serde(default = "default_ytm_width")]
    pub ytm_width: u32,
    #[serde(default = "default_ytm_height")]
    pub ytm_height: u32,
}

// overlay_size: "compact", "normal", "large", "custom"
// bg_style: "transparent", "dark", "light", "custom"

fn default_app_version() -> String {
    APP_VERSION.to_string()
}

fn default_true() -> bool {
    true
}

fn default_size() -> String {
    "compact".to_string()
}

fn default_bg_style() -> String {
    "dark".to_string()
}

fn default_ytm_width() -> u32 {
    1200
}

fn default_ytm_height() -> u32 {
    800
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            app_version: default_app_version(),
            overlay_x: None,
            overlay_y: None,
            always_on_top: true,
            position_locked: false,
            click_through_bg: false,
            auto_start: false,
            overlay_size: default_size(),
            bg_style: default_bg_style(),
            custom_style: CustomStyle::default(),
            ytm_width: default_ytm_width(),
            ytm_height: default_ytm_height(),
        }
    }
}

impl AppConfig {
    pub fn app_data_dir() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join("YTMusicOverlay")
    }

    pub fn webview_data_dir() -> PathBuf {
        Self::app_data_dir().join("webview2")
    }

    fn config_path() -> PathBuf {
        Self::app_data_dir().join("config.json")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(text) = fs::read_to_string(&path)
            && let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&text)
        {
            cfg.custom_style.sanitize();
            if cfg.app_version != APP_VERSION {
                cfg.app_version = APP_VERSION.to_string();
                cfg.save();
            }
            return cfg;
        }
        let cfg = Self::default();
        cfg.save();
        cfg
    }

    pub fn save(&self) {
        let dir = Self::app_data_dir();
        if fs::create_dir_all(&dir).is_ok()
            && let Ok(json) = serde_json::to_string_pretty(self)
        {
            let _ = fs::write(Self::config_path(), json);
        }
    }

    pub fn overlay_dimensions(&self) -> (f64, f64) {
        match self.overlay_size.as_str() {
            "compact" => (500.0, 92.0),
            "large" => (720.0, 120.0),
            "custom" => (
                self.custom_style.width.clamp(380, 1000) as f64,
                self.custom_style.height.clamp(76, 180) as f64,
            ),
            _ => (600.0, 108.0),
        }
    }

    pub fn is_custom_style(&self) -> bool {
        self.bg_style == "custom" || self.overlay_size == "custom"
    }
}
