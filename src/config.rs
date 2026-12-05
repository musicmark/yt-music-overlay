use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub overlay_x: Option<i32>,
    pub overlay_y: Option<i32>,
    #[serde(default = "default_true")]
    pub always_on_top: bool,
    #[serde(default)]
    pub position_locked: bool,
    #[serde(default)]
    pub click_through_bg: bool,
    #[serde(default = "default_size")]
    pub overlay_size: String,
    #[serde(default = "default_bg_style")]
    pub bg_style: String,
    #[serde(default = "default_ytm_width")]
    pub ytm_width: u32,
    #[serde(default = "default_ytm_height")]
    pub ytm_height: u32,
}

fn default_true() -> bool {
    true
}

fn default_size() -> String {
    "normal".to_string()
}

fn default_bg_style() -> String {
    "transparent".to_string()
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
            overlay_x: None,
            overlay_y: None,
            always_on_top: true,
            position_locked: false,
            click_through_bg: false,
            overlay_size: default_size(),
            bg_style: default_bg_style(),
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
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<AppConfig>(&text) {
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let dir = Self::app_data_dir();
        if fs::create_dir_all(&dir).is_ok() {
            if let Ok(json) = serde_json::to_string_pretty(self) {
                let _ = fs::write(Self::config_path(), json);
            }
        }
    }

    pub fn overlay_dimensions(&self) -> (f64, f64) {
        match self.overlay_size.as_str() {
            "compact" => (500.0, 92.0),
            "large" => (720.0, 120.0),
            _ => (600.0, 108.0),
        }
    }
}
