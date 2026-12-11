use crate::config::CustomStyle;
use serde::Deserialize;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING};
use windows_numerics::{Matrix3x2, Vector2};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED,
    D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1Factory, ID2D1Layer,
    ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_ELLIPSE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_LAYER_OPTIONS_NONE, D2D1_LAYER_PARAMETERS,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_EXTRA_BOLD, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, ScreenToClient, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowLongPtrW, GetWindowRect, SetWindowLongPtrW, UpdateLayeredWindow,
    GWL_EXSTYLE, ULW_ALPHA, WS_EX_LAYERED, WS_EX_TRANSPARENT,
};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackState {
    #[serde(default)]
    pub has_track: bool,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub artwork: String,
    #[serde(default = "default_zero_time")]
    pub current_time: String,
    #[serde(default = "default_zero_time")]
    pub total_time: String,
    #[serde(default)]
    pub progress_percent: f64,
    #[serde(default)]
    pub is_playing: bool,
    #[serde(default = "default_vol")]
    pub volume: f32,
    #[serde(default)]
    pub muted: bool,
}

fn default_zero_time() -> String {
    "0:00".to_string()
}

fn default_vol() -> f32 {
    50.0
}

impl Default for TrackState {
    fn default() -> Self {
        Self {
            has_track: false,
            title: String::new(),
            artist: String::new(),
            artwork: String::new(),
            current_time: "0:00".to_string(),
            total_time: "0:00".to_string(),
            progress_percent: 0.0,
            is_playing: false,
            volume: 50.0,
            muted: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitRegion {
    None,
    CardBackground,
    AlbumArt,
    BtnPrev,
    BtnPlay,
    BtnNext,
    BtnMute,
    VolumeSlider,
    ProgressBar,
    BtnLogin,
    BtnUpdate,
    BtnSkipUpdate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayPrompt {
    None,
    Login,
    Update,
    Updating,
}

impl HitRegion {
    /// Returns true for interactive controls (buttons, volume slider, progress seek bar).
    pub fn is_interactive(self) -> bool {
        matches!(
            self,
            HitRegion::BtnPrev
                | HitRegion::BtnPlay
                | HitRegion::BtnNext
                | HitRegion::BtnMute
                | HitRegion::VolumeSlider
                | HitRegion::ProgressBar
                | HitRegion::BtnLogin
                | HitRegion::BtnUpdate
                | HitRegion::BtnSkipUpdate
        )
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LayoutRects {
    pub card: D2D_RECT_F,
    pub art: D2D_RECT_F,
    pub title_box: D2D_RECT_F,
    pub artist_box: D2D_RECT_F,
    pub prev_btn: D2D_RECT_F,
    pub play_btn: D2D_RECT_F,
    pub next_btn: D2D_RECT_F,
    pub time_box: D2D_RECT_F,
    pub mute_btn: D2D_RECT_F,
    pub vol_hit: D2D_RECT_F,
    pub vol_row: D2D_RECT_F,
    pub vol_label: D2D_RECT_F,
    pub prog_hit: D2D_RECT_F,
    pub login_text_box: D2D_RECT_F,
    pub login_btn: D2D_RECT_F,
    pub update_btn: D2D_RECT_F,
    pub skip_update_btn: D2D_RECT_F,
    pub compact: bool,
    pub large: bool,
}

impl LayoutRects {
    pub fn compute(
        w: f32,
        h: f32,
        size_mode: &str,
        custom_thumb: Option<f32>,
        custom_ratio: (u32, u32),
    ) -> Self {
        let is_custom = size_mode == "custom";
        let compact = size_mode == "compact" || (is_custom && (w < 540.0 || h < 98.0));
        let large = size_mode == "large" || (is_custom && w >= 680.0 && h >= 116.0);
        let card = rect(6.0, 6.0, (w - 6.0).max(20.0), (h - 6.0).max(20.0));
        let pad_x = if compact { 12.0 } else { 16.0 };
        let pad_top = if compact { 8.0 } else { 10.0 };
        let prog_band_h = 16.0;

        let content = rect(
            card.left + pad_x,
            card.top + pad_top,
            card.right - pad_x,
            card.bottom - prog_band_h - 2.0,
        );
        let content_w = (content.right - content.left).max(20.0);
        let content_h = (content.bottom - content.top).max(20.0);

        let base_panel_w: f32 = if compact { 184.0 } else { 206.0 };
        let panel_w = base_panel_w.min((content_w * 0.54).max(150.0));

        let raw_art_sz = if is_custom {
            custom_thumb.unwrap_or(62.0)
        } else if compact {
            50.0
        } else if large {
            72.0
        } else {
            62.0
        };
        let ratio = if is_custom {
            (custom_ratio.0.max(1) as f32) / (custom_ratio.1.max(1) as f32)
        } else {
            1.0
        };
        let max_art_h = content_h.max(24.0);
        let max_art_w = (content_w - panel_w - 48.0).max(24.0);
        let mut art_h = raw_art_sz.clamp(24.0, max_art_h);
        let mut art_w = art_h * ratio;
        if art_w > max_art_w {
            let scale = max_art_w / art_w;
            art_w = max_art_w;
            art_h = (art_h * scale).max(20.0);
        }
        let cy = (content.top + content.bottom) * 0.5;
        let art = rect(
            content.left,
            cy - art_h * 0.5,
            content.left + art_w,
            cy + art_h * 0.5,
        );

        let panel = rect(
            content.right - panel_w,
            content.top,
            content.right,
            content.bottom,
        );
        let top_y = panel.top + (panel.bottom - panel.top) * 0.30;
        let bot_y = panel.top + (panel.bottom - panel.top) * 0.76;

        let btn_sm = 26.0;
        let btn_lg = 32.0;
        let prev_btn = centered_rect(panel.left + btn_sm * 0.5, top_y, btn_sm, btn_sm);
        let play_btn = centered_rect(prev_btn.right + 5.0 + btn_lg * 0.5, top_y, btn_lg, btn_lg);
        let next_btn = centered_rect(play_btn.right + 5.0 + btn_sm * 0.5, top_y, btn_sm, btn_sm);

        let time_box = rect(next_btn.right + 4.0, top_y - 12.0, panel.right, top_y + 12.0);

        let mute_btn = centered_rect(panel.left + 11.0, bot_y, 22.0, 22.0);
        let vol_pct_w = 34.0;
        let vol_hit = rect(
            mute_btn.right + 6.0,
            bot_y - 11.0,
            panel.right - vol_pct_w - 4.0,
            bot_y + 11.0,
        );
        let vol_label = rect(panel.right - vol_pct_w, bot_y - 10.0, panel.right, bot_y + 10.0);
        let vol_row = rect(panel.left, bot_y - 12.0, panel.right, bot_y + 12.0);

        let info_left = art.right + 13.0;
        let info_right = (panel.left - 14.0).max(info_left + 10.0);
        let info_mid = content.top + (content.bottom - content.top) * 0.58;
        let title_box = rect(info_left, content.top + 1.0, info_right, info_mid);
        let artist_box = rect(info_left, info_mid, info_right, content.bottom);

        let prog_hit = rect(
            card.left + pad_x,
            card.bottom - prog_band_h,
            card.right - pad_x,
            card.bottom - 2.0,
        );

        let card_cx = (card.left + card.right) * 0.5;
        let card_cy = (card.top + card.bottom) * 0.5;
        let login_text_h = if compact {
            22.0
        } else if large {
            28.0
        } else {
            25.0
        };
        let login_gap = if compact {
            6.0
        } else if large {
            10.0
        } else {
            8.0
        };
        let login_btn_w = if compact {
            104.0
        } else if large {
            132.0
        } else {
            118.0
        };
        let login_btn_h = if compact {
            28.0
        } else if large {
            34.0
        } else {
            31.0
        };
        let login_total_h = login_text_h + login_gap + login_btn_h;
        let login_top = card_cy - login_total_h * 0.5;
        let login_text_box = rect(
            card.left + pad_x,
            login_top,
            card.right - pad_x,
            login_top + login_text_h,
        );
        let login_btn = rect(
            card_cx - login_btn_w * 0.5,
            login_text_box.bottom + login_gap,
            card_cx + login_btn_w * 0.5,
            login_text_box.bottom + login_gap + login_btn_h,
        );
        let update_btn_gap = if compact {
            12.0
        } else if large {
            16.0
        } else {
            14.0
        };
        let update_btn_top = login_text_box.bottom + login_gap;
        let update_btn_bottom = update_btn_top + login_btn_h;
        let update_btn = rect(
            card_cx - update_btn_gap * 0.5 - login_btn_w,
            update_btn_top,
            card_cx - update_btn_gap * 0.5,
            update_btn_bottom,
        );
        let skip_update_btn = rect(
            card_cx + update_btn_gap * 0.5,
            update_btn_top,
            card_cx + update_btn_gap * 0.5 + login_btn_w,
            update_btn_bottom,
        );

        Self {
            card,
            art,
            title_box,
            artist_box,
            prev_btn,
            play_btn,
            next_btn,
            time_box,
            mute_btn,
            vol_hit,
            vol_row,
            vol_label,
            prog_hit,
            login_text_box,
            login_btn,
            update_btn,
            skip_update_btn,
            compact,
            large,
        }
    }

    pub fn hit_test(&self, x: f32, y: f32, prompt: OverlayPrompt) -> HitRegion {
        match prompt {
            OverlayPrompt::Login => {
                if contains(self.login_btn, x, y) {
                    return HitRegion::BtnLogin;
                }
                if contains(self.card, x, y) {
                    return HitRegion::CardBackground;
                }
                return HitRegion::None;
            }
            OverlayPrompt::Update => {
                if contains(self.update_btn, x, y) {
                    return HitRegion::BtnUpdate;
                }
                if contains(self.skip_update_btn, x, y) {
                    return HitRegion::BtnSkipUpdate;
                }
                if contains(self.card, x, y) {
                    return HitRegion::CardBackground;
                }
                return HitRegion::None;
            }
            OverlayPrompt::Updating => {
                if contains(self.card, x, y) {
                    return HitRegion::CardBackground;
                }
                return HitRegion::None;
            }
            OverlayPrompt::None => {}
        }
        if contains(self.prev_btn, x, y) {
            return HitRegion::BtnPrev;
        }
        if contains(self.play_btn, x, y) {
            return HitRegion::BtnPlay;
        }
        if contains(self.next_btn, x, y) {
            return HitRegion::BtnNext;
        }
        if contains(self.mute_btn, x, y) {
            return HitRegion::BtnMute;
        }
        if contains(self.vol_hit, x, y) {
            return HitRegion::VolumeSlider;
        }
        if contains(self.prog_hit, x, y) {
            return HitRegion::ProgressBar;
        }
        if contains(self.art, x, y) {
            return HitRegion::AlbumArt;
        }
        if contains(self.card, x, y) {
            return HitRegion::CardBackground;
        }
        HitRegion::None
    }

    pub fn vol_ratio_at(&self, x: f32) -> f32 {
        let w = (self.vol_hit.right - self.vol_hit.left).max(1.0);
        ((x - self.vol_hit.left) / w).clamp(0.0, 1.0)
    }

    pub fn prog_ratio_at(&self, x: f32) -> f32 {
        let w = (self.prog_hit.right - self.prog_hit.left).max(1.0);
        ((x - self.prog_hit.left) / w).clamp(0.0, 1.0)
    }
}

fn pt(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: l,
        top: t,
        right: r,
        bottom: b,
    }
}

fn centered_rect(cx: f32, cy: f32, w: f32, h: f32) -> D2D_RECT_F {
    rect(cx - w * 0.5, cy - h * 0.5, cx + w * 0.5, cy + h * 0.5)
}

fn contains(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn cover_crop_rect(sw: f32, sh: f32, dw: f32, dh: f32) -> D2D_RECT_F {
    let sw = sw.max(1.0);
    let sh = sh.max(1.0);
    let dst_aspect = (dw / dh.max(1.0)).max(0.05);
    let src_aspect = sw / sh;
    if (src_aspect - dst_aspect).abs() <= 1e-3 {
        rect(0.0, 0.0, sw, sh)
    } else if src_aspect > dst_aspect {
        // Source is wider than destination: crop horizontally only, keep full height.
        let crop_w = (sh * dst_aspect).min(sw);
        let x0 = (sw - crop_w) * 0.5;
        rect(x0, 0.0, x0 + crop_w, sh)
    } else {
        // Source is taller than destination: crop only bottom (keep top anchored), keep full width.
        let crop_h = (sw / dst_aspect).min(sh);
        rect(0.0, 0.0, sw, crop_h)
    }
}

fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

fn parse_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let h = hex.trim().trim_start_matches('#');
    if h.len() == 6 {
        let r = u8::from_str_radix(&h[0..2], 16).ok()?;
        let g = u8::from_str_radix(&h[2..4], 16).ok()?;
        let b = u8::from_str_radix(&h[4..6], 16).ok()?;
        Some((r, g, b))
    } else if h.len() == 3 {
        let r = u8::from_str_radix(&h[0..1], 16).ok()? * 17;
        let g = u8::from_str_radix(&h[1..2], 16).ok()? * 17;
        let b = u8::from_str_radix(&h[2..3], 16).ok()? * 17;
        Some((r, g, b))
    } else {
        None
    }
}

struct Theme {
    bg: D2D1_COLOR_F,
    bg_hover: D2D1_COLOR_F,
    border: D2D1_COLOR_F,
    border_hover: D2D1_COLOR_F,
    title: D2D1_COLOR_F,
    artist: D2D1_COLOR_F,
    accent: D2D1_COLOR_F,
    btn_bg: D2D1_COLOR_F,
    btn_bg_hover: D2D1_COLOR_F,
    btn_fg: D2D1_COLOR_F,
    play_bg: D2D1_COLOR_F,
    play_bg_hover: D2D1_COLOR_F,
    play_fg: D2D1_COLOR_F,
    track_bg: D2D1_COLOR_F,
    track_fill: D2D1_COLOR_F,
    thumb_fill: D2D1_COLOR_F,
    thumb_stroke: D2D1_COLOR_F,
    text_shadow: bool,
}

fn theme_for(bg_style: &str, custom: &CustomStyle) -> Theme {
    match bg_style {
        "custom" => {
            let (br, bg, bb) = parse_hex_rgb(&custom.bg_color).unwrap_or((18, 18, 22));
            let (tr, tg, tb) = parse_hex_rgb(&custom.text_color).unwrap_or((255, 255, 255));
            let alpha = (custom.bg_opacity as f32 / 100.0).clamp(0.0, 1.0);
            let lum = (0.299 * tr as f32 + 0.587 * tg as f32 + 0.114 * tb as f32) / 255.0;
            let light_text = lum > 0.55;
            let is_transparent = alpha < 0.02;

            let bg_col = rgba(br, bg, bb, alpha.max(0.005));
            let bg_hover = if is_transparent {
                rgba(br, bg, bb, 0.22)
            } else {
                rgba(br, bg, bb, (alpha + 0.12).min(1.0))
            };
            let border = if is_transparent {
                rgba(0, 0, 0, 0.0)
            } else {
                rgba(tr, tg, tb, 0.18)
            };
            let border_hover = rgba(tr, tg, tb, if is_transparent { 0.20 } else { 0.32 });
            let (btn_bg, btn_bg_hover) = if alpha < 0.25 && light_text {
                (rgba(0, 0, 0, 0.42), rgba(0, 0, 0, 0.68))
            } else {
                (rgba(tr, tg, tb, 0.16), rgba(tr, tg, tb, 0.30))
            };

            Theme {
                bg: bg_col,
                bg_hover,
                border,
                border_hover,
                title: rgba(tr, tg, tb, 1.0),
                artist: rgba(tr, tg, tb, 0.86),
                accent: rgba(tr, tg, tb, 0.92),
                btn_bg,
                btn_bg_hover,
                btn_fg: rgba(tr, tg, tb, 1.0),
                play_bg: rgba(tr, tg, tb, 0.95),
                play_bg_hover: rgba(tr, tg, tb, 1.0),
                play_fg: if light_text {
                    rgba(20, 20, 24, 1.0)
                } else {
                    rgba(255, 255, 255, 1.0)
                },
                track_bg: rgba(tr, tg, tb, 0.24),
                track_fill: rgba(tr, tg, tb, 1.0),
                thumb_fill: if light_text {
                    rgba(255, 255, 255, 1.0)
                } else {
                    rgba(tr, tg, tb, 1.0)
                },
                thumb_stroke: if light_text {
                    rgba(30, 30, 34, 0.90)
                } else {
                    rgba(255, 255, 255, 0.90)
                },
                text_shadow: alpha < 0.45,
            }
        }
        "dark" => Theme {
            bg: rgba(18, 18, 22, 0.66),
            bg_hover: rgba(22, 22, 28, 0.78),
            border: rgba(255, 255, 255, 0.16),
            border_hover: rgba(255, 255, 255, 0.28),
            title: rgba(255, 255, 255, 1.0),
            artist: rgba(235, 235, 240, 0.90),
            accent: rgba(235, 235, 240, 0.92),
            btn_bg: rgba(255, 255, 255, 0.14),
            btn_bg_hover: rgba(255, 255, 255, 0.28),
            btn_fg: rgba(255, 255, 255, 1.0),
            play_bg: rgba(255, 255, 255, 1.0),
            play_bg_hover: rgba(232, 232, 232, 1.0),
            play_fg: rgba(20, 20, 24, 1.0),
            track_bg: rgba(255, 255, 255, 0.22),
            track_fill: rgba(255, 255, 255, 1.0),
            thumb_fill: rgba(255, 255, 255, 1.0),
            thumb_stroke: rgba(30, 30, 34, 1.0),
            text_shadow: false,
        },
        "light" => Theme {
            bg: rgba(153, 153, 153, 0.46),
            bg_hover: rgba(153, 153, 153, 0.58),
            border: rgba(255, 255, 255, 0.28),
            border_hover: rgba(255, 255, 255, 0.44),
            title: rgba(255, 255, 255, 1.0),
            artist: rgba(255, 255, 255, 0.92),
            accent: rgba(45, 45, 45, 1.0),
            btn_bg: rgba(45, 45, 45, 0.28),
            btn_bg_hover: rgba(45, 45, 45, 0.52),
            btn_fg: rgba(255, 255, 255, 1.0),
            play_bg: rgba(51, 51, 51, 1.0),
            play_bg_hover: rgba(30, 30, 30, 1.0),
            play_fg: rgba(255, 255, 255, 1.0),
            track_bg: rgba(0, 0, 0, 0.22),
            track_fill: rgba(51, 51, 51, 1.0),
            thumb_fill: rgba(255, 255, 255, 1.0),
            thumb_stroke: rgba(51, 51, 51, 1.0),
            text_shadow: true,
        },
        // "transparent" default — alpha 0.005 inside card keeps mouse hit-testing alive while visually 100% transparent!
        _ => Theme {
            bg: rgba(0, 0, 0, 0.005),
            bg_hover: rgba(0, 0, 0, 0.24),
            border: rgba(0, 0, 0, 0.0),
            border_hover: rgba(255, 255, 255, 0.18),
            title: rgba(255, 255, 255, 1.0),
            artist: rgba(245, 245, 245, 0.94),
            accent: rgba(255, 255, 255, 0.95),
            btn_bg: rgba(0, 0, 0, 0.45),
            btn_bg_hover: rgba(0, 0, 0, 0.72),
            btn_fg: rgba(255, 255, 255, 1.0),
            play_bg: rgba(255, 255, 255, 0.94),
            play_bg_hover: rgba(255, 255, 255, 1.0),
            play_fg: rgba(20, 20, 20, 1.0),
            track_bg: rgba(255, 255, 255, 0.28),
            track_fill: rgba(255, 255, 255, 1.0),
            thumb_fill: rgba(255, 255, 255, 1.0),
            thumb_stroke: rgba(0, 0, 0, 0.65),
            text_shadow: true,
        },
    }
}

pub struct OverlayRenderState<'a> {
    pub track: &'a TrackState,
    pub bg_style: &'a str,
    pub size_mode: &'a str,
    pub custom_style: &'a CustomStyle,
    pub hover: HitRegion,
    pub pointer_in_card: bool,
    pub click_through_bg: bool,
    pub needs_login: bool,
    pub update_version: Option<&'a str>,
    pub update_progress: Option<u8>,
    pub update_failed: bool,
    pub display_volume: f32,
    pub display_muted: bool,
    pub display_progress: f32, // 0..100
    pub seeking: bool,
    pub dragging_vol: bool,
}

pub struct D2DOverlay {
    hwnd: HWND,
    d2d_factory: ID2D1Factory,
    dwrite_factory: IDWriteFactory,
    rt: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    art_layer: ID2D1Layer,

    mem_dc: HDC,
    dib: HBITMAP,
    old_obj: HGDIOBJ,
    phys_w: i32,
    phys_h: i32,
    scale: f32,

    art_bitmap: Option<ID2D1Bitmap>,
    art_url_loaded: String,

    marquee_title: String,
    marquee_start: Instant,
    pub marquee_active: bool,
}

impl Drop for D2DOverlay {
    fn drop(&mut self) {
        unsafe {
            if !self.mem_dc.is_invalid() {
                if !self.old_obj.is_invalid() {
                    SelectObject(self.mem_dc, self.old_obj);
                }
                if !self.dib.is_invalid() {
                    let _ = DeleteObject(self.dib.into());
                }
                let _ = DeleteDC(self.mem_dc);
            }
        }
    }
}

pub fn enable_layered_window(hwnd_raw: isize) {
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut c_void);
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | (WS_EX_LAYERED.0 as isize));
    }
}

/// Toggle WS_EX_TRANSPARENT on the layered overlay window for true cross-process click-through.
pub fn set_click_through(hwnd_raw: isize, enabled: bool) {
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut c_void);
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let bit = WS_EX_TRANSPARENT.0 as isize;
        let next = if enabled { ex | bit } else { ex & !bit };
        if next != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
        }
    }
}

/// Returns current global mouse cursor coordinates in overlay logical DIPs if inside the window bounds.
pub fn cursor_pos_in_window_dip(hwnd_raw: isize, scale: f32) -> Option<(f32, f32)> {
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut c_void);
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_err() {
            return None;
        }
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return None;
        }
        if pt.x < wr.left || pt.x > wr.right || pt.y < wr.top || pt.y > wr.bottom {
            return None;
        }
        if !ScreenToClient(hwnd, &mut pt).as_bool() {
            return None;
        }
        let s = if scale > 0.0 { scale } else { 1.0 };
        Some((pt.x as f32 / s, pt.y as f32 / s))
    }
}

impl D2DOverlay {
    pub fn new(hwnd_raw: isize, phys_w: i32, phys_h: i32, scale: f32) -> Result<Self, String> {
        enable_layered_window(hwnd_raw);
        let hwnd = HWND(hwnd_raw as *mut c_void);

        unsafe {
            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|e| format!("D2D1CreateFactory failed: {e}"))?;

            let dwrite_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("DWriteCreateFactory failed: {e}"))?;

            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0 * scale,
                dpiY: 96.0 * scale,
                ..Default::default()
            };

            let rt = d2d_factory
                .CreateDCRenderTarget(&rt_props)
                .map_err(|e| format!("CreateDCRenderTarget failed: {e}"))?;

            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

            let brush = rt
                .CreateSolidColorBrush(&rgba(255, 255, 255, 1.0), None)
                .map_err(|e| format!("CreateSolidColorBrush failed: {e}"))?;

            let art_layer = rt
                .CreateLayer(None)
                .map_err(|e| format!("CreateLayer failed: {e}"))?;

            let (mem_dc, dib, old_obj) = create_dib_surface(phys_w.max(1), phys_h.max(1))?;

            Ok(Self {
                hwnd,
                d2d_factory,
                dwrite_factory,
                rt,
                brush,
                art_layer,
                mem_dc,
                dib,
                old_obj,
                phys_w: phys_w.max(1),
                phys_h: phys_h.max(1),
                scale,
                art_bitmap: None,
                art_url_loaded: String::new(),
                marquee_title: String::new(),
                marquee_start: Instant::now(),
                marquee_active: false,
            })
        }
    }

    pub fn resize(&mut self, phys_w: i32, phys_h: i32, scale: f32) {
        let pw = phys_w.max(1);
        let ph = phys_h.max(1);
        if pw == self.phys_w && ph == self.phys_h && (scale - self.scale).abs() < 0.001 {
            return;
        }
        unsafe {
            if !self.old_obj.is_invalid() {
                SelectObject(self.mem_dc, self.old_obj);
            }
            if !self.dib.is_invalid() {
                let _ = DeleteObject(self.dib.into());
            }
            let _ = DeleteDC(self.mem_dc);

            if let Ok((dc, dib, old)) = create_dib_surface(pw, ph) {
                self.mem_dc = dc;
                self.dib = dib;
                self.old_obj = old;
                self.phys_w = pw;
                self.phys_h = ph;
                self.scale = scale;
                self.rt.SetDpi(96.0 * scale, 96.0 * scale);
            }
        }
    }

    pub fn set_art_bitmap(&mut self, url: String, bgra_premul: &[u8], w: u32, h: u32) {
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        unsafe {
            if let Ok(bmp) = self.rt.CreateBitmap(
                D2D_SIZE_U {
                    width: w,
                    height: h,
                },
                Some(bgra_premul.as_ptr() as *const c_void),
                w * 4,
                &props,
            ) {
                self.art_bitmap = Some(bmp);
                self.art_url_loaded = url;
            }
        }
    }

    pub fn clear_art(&mut self) {
        self.art_bitmap = None;
        self.art_url_loaded.clear();
    }

    pub fn art_url_loaded(&self) -> &str {
        &self.art_url_loaded
    }

    pub fn layout(&self, size_mode: &str, custom: &CustomStyle) -> LayoutRects {
        let lw = self.phys_w as f32 / self.scale;
        let lh = self.phys_h as f32 / self.scale;
        LayoutRects::compute(
            lw,
            lh,
            size_mode,
            Some(custom.thumb_size as f32),
            (custom.thumb_ratio_w, custom.thumb_ratio_h),
        )
    }

    pub fn render(&mut self, st: &OverlayRenderState<'_>) {
        let lay = self.layout(st.size_mode, st.custom_style);
        let theme = theme_for(st.bg_style, st.custom_style);

        let title_str = if st.track.has_track && !st.track.title.is_empty() {
            st.track.title.as_str()
        } else {
            "YT Music"
        };
        let artist_str = if st.track.has_track {
            st.track.artist.as_str()
        } else {
            "우클릭 → YT Music 열기"
        };

        if st.update_version.is_none() && !st.needs_login && self.marquee_title != title_str {
            self.marquee_title = title_str.to_string();
            self.marquee_start = Instant::now();
        }

        let bind_rect = RECT {
            left: 0,
            top: 0,
            right: self.phys_w,
            bottom: self.phys_h,
        };

        unsafe {
            if self.rt.BindDC(self.mem_dc, &bind_rect).is_err() {
                return;
            }
            self.rt.BeginDraw();
            self.rt.Clear(Some(&rgba(0, 0, 0, 0.0)));

            // 1. Card background & border
            let rad = if lay.compact { 13.0 } else { 16.0 };
            let card_rr = D2D1_ROUNDED_RECT {
                rect: lay.card,
                radiusX: rad,
                radiusY: rad,
            };
            let show_card_hover = if st.click_through_bg {
                st.hover.is_interactive()
            } else {
                st.pointer_in_card
            };
            let bg_col = if show_card_hover {
                theme.bg_hover
            } else {
                theme.bg
            };
            if bg_col.a > 0.0 {
                self.brush.SetColor(&bg_col);
                self.rt.FillRoundedRectangle(&card_rr, &self.brush);
            }
            let border_col = if show_card_hover {
                theme.border_hover
            } else {
                theme.border
            };
            if border_col.a > 0.0 {
                self.brush.SetColor(&border_col);
                self.rt
                    .DrawRoundedRectangle(&card_rr, &self.brush, 1.0, None);
            }

            if let Some(pct) = st.update_progress {
                self.marquee_active = false;
                self.draw_updating_progress(&lay, &theme, pct);
            } else if let Some(new_ver) = st.update_version {
                self.marquee_active = false;
                self.draw_update_prompt(&lay, &theme, new_ver, st.update_failed, st.hover);
            } else if st.needs_login {
                self.marquee_active = false;
                self.draw_login_prompt(&lay, &theme, st.hover == HitRegion::BtnLogin);
            } else {
                self.draw_player(&lay, &theme, st, title_str, artist_str);
            }

            let _ = self.rt.EndDraw(None, None);

            // Present premultiplied BGRA DIB to Win32 Layered Window
            let sz = SIZE {
                cx: self.phys_w,
                cy: self.phys_h,
            };
            let pt_src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                None,
                Some(&sz),
                Some(self.mem_dc),
                Some(&pt_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }

    unsafe fn draw_prompt_title(&self, lay: &LayoutRects, theme: &Theme, message: &str) {
        unsafe {
            let msg_size = if lay.compact {
                16.0
            } else if lay.large {
                20.0
            } else {
                18.0
            };
            if let Ok(fmt) = self.make_text_format(
                msg_size,
                DWRITE_FONT_WEIGHT_EXTRA_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            ) {
                let htext = HSTRING::from(message);
                let w = (lay.login_text_box.right - lay.login_text_box.left).max(1.0);
                let h = (lay.login_text_box.bottom - lay.login_text_box.top).max(1.0);
                if let Ok(layout) = self
                    .dwrite_factory
                    .CreateTextLayout(&htext, &fmt, w, h)
                {
                    self.draw_layout_shadowed(
                        &layout,
                        lay.login_text_box.left,
                        lay.login_text_box.top,
                        theme.title,
                        theme.text_shadow,
                    );
                }
            }
        }
    }

    unsafe fn draw_pill_button(
        &self,
        lay: &LayoutRects,
        btn_rect: D2D_RECT_F,
        label: &str,
        bg: D2D1_COLOR_F,
        border: D2D1_COLOR_F,
        fg: D2D1_COLOR_F,
    ) {
        unsafe {
            let btn_h = (btn_rect.bottom - btn_rect.top).max(1.0);
            let btn_rad = btn_h * 0.5;
            let btn_rr = D2D1_ROUNDED_RECT {
                rect: btn_rect,
                radiusX: btn_rad,
                radiusY: btn_rad,
            };
            self.brush.SetColor(&bg);
            self.rt.FillRoundedRectangle(&btn_rr, &self.brush);

            self.brush.SetColor(&border);
            self.rt
                .DrawRoundedRectangle(&btn_rr, &self.brush, 1.0, None);

            let btn_font_size = if lay.compact {
                12.5
            } else if lay.large {
                14.5
            } else {
                13.5
            };
            if let Ok(fmt) = self.make_text_format(
                btn_font_size,
                DWRITE_FONT_WEIGHT_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            ) {
                let htext = HSTRING::from(label);
                let w = (btn_rect.right - btn_rect.left).max(1.0);
                if let Ok(layout) = self
                    .dwrite_factory
                    .CreateTextLayout(&htext, &fmt, w, btn_h)
                {
                    self.draw_layout_shadowed(&layout, btn_rect.left, btn_rect.top, fg, false);
                }
            }
        }
    }

    unsafe fn draw_login_prompt(&self, lay: &LayoutRects, theme: &Theme, hovered: bool) {
        unsafe {
            self.draw_prompt_title(lay, theme, "로그인이 필요합니다.");
            let btn_bg = if hovered {
                rgba(68, 68, 68, 1.0)
            } else {
                rgba(51, 51, 51, 0.96)
            };
            self.draw_pill_button(
                lay,
                lay.login_btn,
                "로그인",
                btn_bg,
                rgba(102, 102, 102, 1.0),
                rgba(255, 255, 255, 1.0),
            );
        }
    }

    unsafe fn draw_update_prompt(
        &self,
        lay: &LayoutRects,
        theme: &Theme,
        new_version: &str,
        failed: bool,
        hover: HitRegion,
    ) {
        unsafe {
            let msg = if failed {
                format!("업데이트 실패 (v{new_version}) — 다시 시도해 주세요.")
            } else {
                format!("새로운 버전(v{new_version})이 나왔습니다.")
            };
            self.draw_prompt_title(lay, theme, &msg);

            let update_bg = if hover == HitRegion::BtnUpdate {
                rgba(68, 68, 68, 1.0)
            } else {
                rgba(51, 51, 51, 0.96)
            };
            self.draw_pill_button(
                lay,
                lay.update_btn,
                if failed { "다시 시도" } else { "업데이트" },
                update_bg,
                rgba(102, 102, 102, 1.0),
                rgba(255, 255, 255, 1.0),
            );

            let skip_bg = if hover == HitRegion::BtnSkipUpdate {
                rgba(68, 68, 68, 0.84)
            } else {
                rgba(51, 51, 51, 0.56)
            };
            self.draw_pill_button(
                lay,
                lay.skip_update_btn,
                "넘기기",
                skip_bg,
                rgba(128, 128, 128, 0.85),
                rgba(240, 240, 245, 0.95),
            );
        }
    }

    unsafe fn draw_updating_progress(&self, lay: &LayoutRects, theme: &Theme, pct: u8) {
        unsafe {
            let msg = if pct >= 98 {
                "업데이트 적용 및 재시작 중...".to_string()
            } else {
                format!("업데이트 다운로드 중... ({pct}%)")
            };
            self.draw_prompt_title(lay, theme, &msg);

            let card_w = (lay.card.right - lay.card.left).max(80.0);
            let bar_w = (card_w * 0.56).clamp(160.0, 320.0);
            let bar_h = 8.0_f32;
            let bar_cx = (lay.card.left + lay.card.right) * 0.5;
            let bar_cy = (lay.update_btn.top + lay.update_btn.bottom) * 0.5;
            let bar_rect = rect(
                bar_cx - bar_w * 0.5,
                bar_cy - bar_h * 0.5,
                bar_cx + bar_w * 0.5,
                bar_cy + bar_h * 0.5,
            );
            let bar_rr = D2D1_ROUNDED_RECT {
                rect: bar_rect,
                radiusX: bar_h * 0.5,
                radiusY: bar_h * 0.5,
            };
            self.brush.SetColor(&theme.track_bg);
            self.rt.FillRoundedRectangle(&bar_rr, &self.brush);

            let ratio = (pct.min(100) as f32) / 100.0;
            let fill_x = bar_rect.left + bar_w * ratio;
            if fill_x > bar_rect.left + 1.0 {
                let fill_rr = D2D1_ROUNDED_RECT {
                    rect: rect(bar_rect.left, bar_rect.top, fill_x, bar_rect.bottom),
                    radiusX: bar_h * 0.5,
                    radiusY: bar_h * 0.5,
                };
                self.brush.SetColor(&theme.track_fill);
                self.rt.FillRoundedRectangle(&fill_rr, &self.brush);
            }
        }
    }

    unsafe fn draw_player(
        &mut self,
        lay: &LayoutRects,
        theme: &Theme,
        st: &OverlayRenderState<'_>,
        title_str: &str,
        artist_str: &str,
    ) {
        unsafe {
            // 2. Album Art (object-fit: cover + rounded-rect clip)
            let art_w = (lay.art.right - lay.art.left).max(1.0);
            let art_h = (lay.art.bottom - lay.art.top).max(1.0);
            let art_rad = (art_w.min(art_h) * 0.14).clamp(4.0, 14.0);
            let art_rr = D2D1_ROUNDED_RECT {
                rect: lay.art,
                radiusX: art_rad,
                radiusY: art_rad,
            };
            if let Some(ref bmp) = self.art_bitmap {
                let bmp_sz = bmp.GetSize();
                let src_rect = cover_crop_rect(bmp_sz.width, bmp_sz.height, art_w, art_h);
                if let Ok(geo) = self.d2d_factory.CreateRoundedRectangleGeometry(&art_rr) {
                    let mut params = D2D1_LAYER_PARAMETERS {
                        contentBounds: lay.art,
                        geometricMask: ManuallyDrop::new(Some(geo.into())),
                        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                        maskTransform: Matrix3x2::identity(),
                        opacity: 1.0,
                        opacityBrush: ManuallyDrop::new(None),
                        layerOptions: D2D1_LAYER_OPTIONS_NONE,
                    };
                    self.rt.PushLayer(&params, &self.art_layer);
                    self.rt.DrawBitmap(
                        bmp,
                        Some(&lay.art),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        Some(&src_rect),
                    );
                    self.rt.PopLayer();
                    ManuallyDrop::drop(&mut params.geometricMask);
                    ManuallyDrop::drop(&mut params.opacityBrush);
                } else {
                    self.rt.DrawBitmap(
                        bmp,
                        Some(&lay.art),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        Some(&src_rect),
                    );
                }
            } else {
                self.brush.SetColor(&rgba(24, 24, 28, 0.72));
                self.rt.FillRoundedRectangle(&art_rr, &self.brush);

                let cx = (lay.art.left + lay.art.right) * 0.5;
                let cy = (lay.art.top + lay.art.bottom) * 0.5;
                let r = art_w.min(art_h) * 0.28;
                self.brush.SetColor(&rgba(242, 18, 46, 1.0));
                self.rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: pt(cx, cy),
                        radiusX: r,
                        radiusY: r,
                    },
                    &self.brush,
                );
                self.fill_triangle(
                    pt(cx - r * 0.28, cy - r * 0.42),
                    pt(cx + r * 0.48, cy),
                    pt(cx - r * 0.28, cy + r * 0.42),
                    rgba(255, 255, 255, 1.0),
                );
            }

            // 3. Title (with seamless marquee scrolling if wider than box)
            let base_title_size: f32 = if lay.compact {
                20.0
            } else if lay.large {
                26.0
            } else {
                23.5
            };
            let title_box_h = (lay.title_box.bottom - lay.title_box.top).max(14.0);
            let title_size = base_title_size.min(title_box_h * 0.78).max(12.0);
            if let Ok(fmt) = self.make_text_format(
                title_size,
                DWRITE_FONT_WEIGHT_EXTRA_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            ) {
                let htext = HSTRING::from(title_str);
                if let Ok(layout) = self.dwrite_factory.CreateTextLayout(
                    &htext,
                    &fmt,
                    10000.0,
                    lay.title_box.bottom - lay.title_box.top,
                ) {
                    let mut metrics = DWRITE_TEXT_METRICS::default();
                    let _ = layout.GetMetrics(&mut metrics);
                    let box_w = (lay.title_box.right - lay.title_box.left).max(1.0);

                    self.rt
                        .PushAxisAlignedClip(&lay.title_box, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

                    if metrics.width > box_w {
                        self.marquee_active = true;
                        let gap = 72.0;
                        let cycle = metrics.width + gap;
                        let speed = 52.0;
                        let pause_sec = 2.0_f64;
                        let total_sec = pause_sec + (cycle / speed) as f64;
                        let t = self.marquee_start.elapsed().as_secs_f64() % total_sec;
                        let offset = if t < pause_sec {
                            0.0
                        } else {
                            ((t - pause_sec) as f32) * speed
                        };

                        let x1 = lay.title_box.left - offset;
                        self.draw_layout_shadowed(
                            &layout,
                            x1,
                            lay.title_box.top,
                            theme.title,
                            theme.text_shadow,
                        );
                        self.draw_layout_shadowed(
                            &layout,
                            x1 + cycle,
                            lay.title_box.top,
                            theme.title,
                            theme.text_shadow,
                        );
                    } else {
                        self.marquee_active = false;
                        self.draw_layout_shadowed(
                            &layout,
                            lay.title_box.left,
                            lay.title_box.top,
                            theme.title,
                            theme.text_shadow,
                        );
                    }

                    self.rt.PopAxisAlignedClip();
                }
            }

            // 4. Artist
            let base_artist_size: f32 = if lay.compact { 13.0 } else { 14.5 };
            let artist_box_h = (lay.artist_box.bottom - lay.artist_box.top).max(12.0);
            let artist_size = base_artist_size.min(artist_box_h * 0.72).max(10.0);
            if let Ok(fmt) = self.make_text_format(
                artist_size,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            ) {
                let htext = HSTRING::from(artist_str);
                let box_w = (lay.artist_box.right - lay.artist_box.left).max(1.0);
                let box_h = (lay.artist_box.bottom - lay.artist_box.top).max(1.0);
                if let Ok(layout) =
                    self.dwrite_factory
                        .CreateTextLayout(&htext, &fmt, box_w, box_h)
                {
                    self.rt
                        .PushAxisAlignedClip(&lay.artist_box, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    self.draw_layout_shadowed(
                        &layout,
                        lay.artist_box.left,
                        lay.artist_box.top,
                        theme.artist,
                        theme.text_shadow,
                    );
                    self.rt.PopAxisAlignedClip();
                }
            }

            // 5. Transport Buttons (Prev, Play/Pause, Next)
            self.draw_circle_btn(
                lay.prev_btn,
                if st.hover == HitRegion::BtnPrev {
                    theme.btn_bg_hover
                } else {
                    theme.btn_bg
                },
            );
            self.draw_prev_icon(lay.prev_btn, theme.btn_fg);

            self.draw_circle_btn(
                lay.play_btn,
                if st.hover == HitRegion::BtnPlay {
                    theme.play_bg_hover
                } else {
                    theme.play_bg
                },
            );
            self.draw_play_pause_icon(lay.play_btn, st.track.is_playing, theme.play_fg);

            self.draw_circle_btn(
                lay.next_btn,
                if st.hover == HitRegion::BtnNext {
                    theme.btn_bg_hover
                } else {
                    theme.btn_bg
                },
            );
            self.draw_next_icon(lay.next_btn, theme.btn_fg);

            // 6. Time Text
            let time_str = format!("{} / {}", st.track.current_time, st.track.total_time);
            if let Ok(fmt) = self.make_text_format(
                if lay.compact { 12.5 } else { 13.5 },
                DWRITE_FONT_WEIGHT_BOLD,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            ) {
                let htext = HSTRING::from(time_str.as_str());
                let w = (lay.time_box.right - lay.time_box.left).max(1.0);
                let h = (lay.time_box.bottom - lay.time_box.top).max(1.0);
                if let Ok(layout) =
                    self.dwrite_factory
                        .CreateTextLayout(&htext, &fmt, w, h)
                {
                    self.draw_layout_shadowed(
                        &layout,
                        lay.time_box.left,
                        lay.time_box.top,
                        theme.accent,
                        theme.text_shadow,
                    );
                }
            }

            // 7. Volume Mute Button + Slider + % Label
            if st.hover == HitRegion::BtnMute {
                self.brush.SetColor(&theme.btn_bg);
                self.rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: lay.mute_btn,
                        radiusX: 5.0,
                        radiusY: 5.0,
                    },
                    &self.brush,
                );
            }
            self.draw_speaker_icon(
                lay.mute_btn,
                st.display_volume,
                st.display_muted,
                theme.accent,
            );

            let vol_cy = (lay.vol_hit.top + lay.vol_hit.bottom) * 0.5;
            let bar_h = 5.0;
            let vol_bar = rect(
                lay.vol_hit.left,
                vol_cy - bar_h * 0.5,
                lay.vol_hit.right,
                vol_cy + bar_h * 0.5,
            );
            self.brush.SetColor(&theme.track_bg);
            self.rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: vol_bar,
                    radiusX: 2.5,
                    radiusY: 2.5,
                },
                &self.brush,
            );

            let eff_vol = if st.display_muted {
                0.0
            } else {
                st.display_volume.clamp(0.0, 100.0)
            };
            let fill_x = vol_bar.left + (vol_bar.right - vol_bar.left) * (eff_vol / 100.0);
            if fill_x > vol_bar.left + 0.5 {
                self.brush.SetColor(&theme.track_fill);
                self.rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: rect(vol_bar.left, vol_bar.top, fill_x, vol_bar.bottom),
                        radiusX: 2.5,
                        radiusY: 2.5,
                    },
                    &self.brush,
                );
            }

            let thumb_r = if st.hover == HitRegion::VolumeSlider || st.dragging_vol {
                7.0
            } else {
                6.0
            };
            let thumb_ell = D2D1_ELLIPSE {
                point: pt(fill_x, vol_cy),
                radiusX: thumb_r,
                radiusY: thumb_r,
            };
            self.brush.SetColor(&theme.thumb_fill);
            self.rt.FillEllipse(&thumb_ell, &self.brush);
            self.brush.SetColor(&theme.thumb_stroke);
            self.rt.DrawEllipse(&thumb_ell, &self.brush, 1.8, None);

            let vol_txt = format!("{}%", eff_vol.round() as i32);
            if let Ok(fmt) = self.make_text_format(
                12.0,
                DWRITE_FONT_WEIGHT_BOLD,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            ) {
                let htext = HSTRING::from(vol_txt.as_str());
                let w = (lay.vol_label.right - lay.vol_label.left).max(1.0);
                let h = (lay.vol_label.bottom - lay.vol_label.top).max(1.0);
                if let Ok(layout) =
                    self.dwrite_factory
                        .CreateTextLayout(&htext, &fmt, w, h)
                {
                    self.draw_layout_shadowed(
                        &layout,
                        lay.vol_label.left,
                        lay.vol_label.top,
                        theme.accent,
                        theme.text_shadow,
                    );
                }
            }

            // 8. Seekable Progress Bar
            let pb_h = if st.hover == HitRegion::ProgressBar || st.seeking {
                6.5
            } else {
                4.5
            };
            let pb_cy = (lay.prog_hit.top + lay.prog_hit.bottom) * 0.5;
            let pb_rect = rect(
                lay.prog_hit.left,
                pb_cy - pb_h * 0.5,
                lay.prog_hit.right,
                pb_cy + pb_h * 0.5,
            );
            self.brush.SetColor(&theme.track_bg);
            self.rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: pb_rect,
                    radiusX: pb_h * 0.5,
                    radiusY: pb_h * 0.5,
                },
                &self.brush,
            );

            let prog_ratio = (st.display_progress / 100.0).clamp(0.0, 1.0);
            let prog_x = pb_rect.left + (pb_rect.right - pb_rect.left) * prog_ratio;
            if prog_x > pb_rect.left + 0.5 {
                self.brush.SetColor(&theme.track_fill);
                self.rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: rect(pb_rect.left, pb_rect.top, prog_x, pb_rect.bottom),
                        radiusX: pb_h * 0.5,
                        radiusY: pb_h * 0.5,
                    },
                    &self.brush,
                );
            }
        }
    }

    unsafe fn make_text_format(
        &self,
        size: f32,
        weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
        align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
    ) -> windows::core::Result<IDWriteTextFormat> {
        let fmt = unsafe {
            self.dwrite_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("ko-KR"),
            )?
        };
        unsafe {
            let _ = fmt.SetTextAlignment(align);
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        Ok(fmt)
    }

    unsafe fn draw_layout_shadowed(
        &self,
        layout: &IDWriteTextLayout,
        x: f32,
        y: f32,
        color: D2D1_COLOR_F,
        shadow: bool,
    ) {
        unsafe {
            if shadow {
                self.brush.SetColor(&rgba(0, 0, 0, 0.80));
                self.rt.DrawTextLayout(
                    pt(x + 1.0, y + 1.5),
                    layout,
                    &self.brush,
                    Default::default(),
                );
            }
            self.brush.SetColor(&color);
            self.rt
                .DrawTextLayout(pt(x, y), layout, &self.brush, Default::default());
        }
    }

    unsafe fn draw_circle_btn(&self, r: D2D_RECT_F, color: D2D1_COLOR_F) {
        unsafe {
            let cx = (r.left + r.right) * 0.5;
            let cy = (r.top + r.bottom) * 0.5;
            let rad = (r.right - r.left) * 0.5;
            self.brush.SetColor(&color);
            self.rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: pt(cx, cy),
                    radiusX: rad,
                    radiusY: rad,
                },
                &self.brush,
            );
        }
    }

    unsafe fn fill_triangle(&self, p1: Vector2, p2: Vector2, p3: Vector2, color: D2D1_COLOR_F) {
        unsafe {
            if let Ok(geo) = self.d2d_factory.CreatePathGeometry()
                && let Ok(sink) = geo.Open()
            {
                sink.BeginFigure(p1, D2D1_FIGURE_BEGIN_FILLED);
                sink.AddLine(p2);
                sink.AddLine(p3);
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                if sink.Close().is_ok() {
                    self.brush.SetColor(&color);
                    self.rt.FillGeometry(&geo, &self.brush, None);
                }
            }
        }
    }

    unsafe fn draw_prev_icon(&self, r: D2D_RECT_F, color: D2D1_COLOR_F) {
        unsafe {
            let cx = (r.left + r.right) * 0.5;
            let cy = (r.top + r.bottom) * 0.5;
            let s = 5.5;
            self.brush.SetColor(&color);
            self.rt.FillRectangle(
                &rect(cx - s * 0.85, cy - s * 0.72, cx - s * 0.45, cy + s * 0.72),
                &self.brush,
            );
            self.fill_triangle(
                pt(cx - s * 0.35, cy),
                pt(cx + s * 0.85, cy - s * 0.75),
                pt(cx + s * 0.85, cy + s * 0.75),
                color,
            );
        }
    }

    unsafe fn draw_next_icon(&self, r: D2D_RECT_F, color: D2D1_COLOR_F) {
        unsafe {
            let cx = (r.left + r.right) * 0.5;
            let cy = (r.top + r.bottom) * 0.5;
            let s = 5.5;
            self.brush.SetColor(&color);
            self.rt.FillRectangle(
                &rect(cx + s * 0.45, cy - s * 0.72, cx + s * 0.85, cy + s * 0.72),
                &self.brush,
            );
            self.fill_triangle(
                pt(cx + s * 0.35, cy),
                pt(cx - s * 0.85, cy - s * 0.75),
                pt(cx - s * 0.85, cy + s * 0.75),
                color,
            );
        }
    }

    unsafe fn draw_play_pause_icon(&self, r: D2D_RECT_F, is_playing: bool, color: D2D1_COLOR_F) {
        unsafe {
            let cx = (r.left + r.right) * 0.5;
            let cy = (r.top + r.bottom) * 0.5;
            let s = 6.5;
            if is_playing {
                let w = s * 0.42;
                let h = s * 0.82;
                let gap = s * 0.28;
                self.brush.SetColor(&color);
                self.rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: rect(cx - gap - w, cy - h, cx - gap, cy + h),
                        radiusX: 1.0,
                        radiusY: 1.0,
                    },
                    &self.brush,
                );
                self.rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: rect(cx + gap, cy - h, cx + gap + w, cy + h),
                        radiusX: 1.0,
                        radiusY: 1.0,
                    },
                    &self.brush,
                );
            } else {
                self.fill_triangle(
                    pt(cx - s * 0.46, cy - s * 0.80),
                    pt(cx + s * 0.86, cy),
                    pt(cx - s * 0.46, cy + s * 0.80),
                    color,
                );
            }
        }
    }

    unsafe fn draw_speaker_icon(&self, r: D2D_RECT_F, vol: f32, muted: bool, color: D2D1_COLOR_F) {
        unsafe {
            let cx = (r.left + r.right) * 0.5;
            let cy = (r.top + r.bottom) * 0.5;
            self.brush.SetColor(&color);
            self.rt.FillRectangle(
                &rect(cx - 6.5, cy - 2.4, cx - 3.2, cy + 2.4),
                &self.brush,
            );
            self.fill_triangle(
                pt(cx - 3.5, cy - 2.4),
                pt(cx + 0.6, cy - 5.4),
                pt(cx + 0.6, cy + 5.4),
                color,
            );
            self.fill_triangle(
                pt(cx - 3.5, cy - 2.4),
                pt(cx + 0.6, cy + 5.4),
                pt(cx - 3.5, cy + 2.4),
                color,
            );

            self.brush.SetColor(&color);
            if muted || vol <= 0.5 {
                self.rt.DrawLine(
                    pt(cx + 2.5, cy - 2.8),
                    pt(cx + 7.2, cy + 2.8),
                    &self.brush,
                    1.6,
                    None,
                );
                self.rt.DrawLine(
                    pt(cx + 7.2, cy - 2.8),
                    pt(cx + 2.5, cy + 2.8),
                    &self.brush,
                    1.6,
                    None,
                );
            } else {
                self.rt.DrawLine(
                    pt(cx + 2.8, cy - 2.5),
                    pt(cx + 3.8, cy),
                    &self.brush,
                    1.5,
                    None,
                );
                self.rt.DrawLine(
                    pt(cx + 3.8, cy),
                    pt(cx + 2.8, cy + 2.5),
                    &self.brush,
                    1.5,
                    None,
                );
                if vol >= 45.0 {
                    self.rt.DrawLine(
                        pt(cx + 5.2, cy - 4.4),
                        pt(cx + 6.6, cy),
                        &self.brush,
                        1.5,
                        None,
                    );
                    self.rt.DrawLine(
                        pt(cx + 6.6, cy),
                        pt(cx + 5.2, cy + 4.4),
                        &self.brush,
                        1.5,
                        None,
                    );
                }
            }
        }
    }
}

unsafe fn create_dib_surface(w: i32, h: i32) -> Result<(HDC, HBITMAP, HGDIOBJ), String> {
    unsafe {
        let mem_dc = CreateCompatibleDC(None);
        if mem_dc.is_invalid() {
            return Err("CreateCompatibleDC failed".to_string());
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            .map_err(|e| format!("CreateDIBSection failed: {e}"))?;

        let old = SelectObject(mem_dc, dib.into());
        Ok((mem_dc, dib, old))
    }
}

const MAX_ARTWORK_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ARTWORK_DIM: u32 = 4096;

pub fn is_trusted_artwork_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    if rest.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = match authority.split_once(':') {
        Some((h, "443")) => h,
        Some(_) => return false,
        None => authority,
    };
    let host = host.to_ascii_lowercase();
    const ALLOWED_SUFFIXES: [&str; 3] = ["googleusercontent.com", "ggpht.com", "ytimg.com"];
    ALLOWED_SUFFIXES
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// Download thumbnail image and convert to premultiplied BGRA8 for Direct2D
/// (rounded-corner clipping and aspect-ratio cover crop are applied at render time).
pub fn fetch_rounded_bgra_art(url: &str) -> Option<(Vec<u8>, u32, u32)> {
    if !is_trusted_artwork_url(url) {
        return None;
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .max_redirects(3)
        .build()
        .into();
    let mut resp = agent
        .get(url)
        .header("User-Agent", "Mozilla/5.0")
        .call()
        .ok()?;
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(MAX_ARTWORK_BYTES)
        .read_to_vec()
        .ok()?;
    let img = image::load_from_memory(&bytes).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 || w > MAX_ARTWORK_DIM || h > MAX_ARTWORK_DIM {
        return None;
    }
    let raw = rgba.into_raw();

    let mut bgra = vec![0u8; raw.len()];
    for px in (0..raw.len()).step_by(4) {
        let a = raw[px + 3] as f32 / 255.0;
        bgra[px] = (raw[px + 2] as f32 * a).round() as u8; // B
        bgra[px + 1] = (raw[px + 1] as f32 * a).round() as u8; // G
        bgra[px + 2] = (raw[px] as f32 * a).round() as u8; // R
        bgra[px + 3] = raw[px + 3]; // A
    }

    Some((bgra, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_crop_crops_single_vertical_edge_only() {
        // Same ratio (1:1 -> 1:1): no crop on any side
        let r_same = cover_crop_rect(544.0, 544.0, 62.0, 62.0);
        assert_eq!((r_same.left, r_same.top, r_same.right, r_same.bottom), (0.0, 0.0, 544.0, 544.0));

        // Taller source into wider box (1:1 -> 16:9): full width, top kept (0.0), only bottom cropped
        let r_wide = cover_crop_rect(544.0, 544.0, 160.0, 90.0);
        assert_eq!(r_wide.left, 0.0);
        assert_eq!(r_wide.right, 544.0);
        assert_eq!(r_wide.top, 0.0);
        assert!((r_wide.bottom - 306.0).abs() < 0.01);

        // Wider source into square box (16:9 -> 1:1): full height, left/right cropped only
        let r_sq = cover_crop_rect(1280.0, 720.0, 62.0, 62.0);
        assert_eq!(r_sq.top, 0.0);
        assert_eq!(r_sq.bottom, 720.0);
        assert!((r_sq.left - 280.0).abs() < 0.01);
        assert!((r_sq.right - 1000.0).abs() < 0.01);
    }

    #[test]
    fn validates_artwork_hosts() {
        assert!(is_trusted_artwork_url(
            "https://lh3.googleusercontent.com/abc=w544-h544-l90-rj"
        ));
        assert!(is_trusted_artwork_url(
            "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg"
        ));
        assert!(is_trusted_artwork_url(
            "https://yt3.ggpht.com/test/photo.jpg"
        ));
        assert!(!is_trusted_artwork_url("http://lh3.googleusercontent.com/abc"));
        assert!(!is_trusted_artwork_url("https://127.0.0.1/secret"));
        assert!(!is_trusted_artwork_url("https://i.ytimg.com@evil.com/a.jpg"));
        assert!(!is_trusted_artwork_url("https://evil-ytimg.com/a.jpg"));
    }
}
