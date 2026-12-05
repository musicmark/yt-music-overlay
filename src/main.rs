#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod config;
mod icon;
mod overlay_d2d;
mod updater;

use config::{AppConfig, CustomStyle};
use overlay_d2d::{
    cursor_pos_in_window_dip, fetch_rounded_bgra_art, set_click_through, D2DOverlay, HitRegion,
    OverlayPrompt, OverlayRenderState, TrackState,
};
use updater::UpdateInfo;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::Deserialize;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{ElementState, Event, MouseButton as TaoMouseButton, MouseScrollDelta, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::windows::WindowBuilderExtWindows;
use tao::window::{Icon as WindowIcon, Theme as WindowTheme, Window, WindowBuilder};
use tray_icon::menu::{
    CheckMenuItem, ContextMenu, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu,
};
use tray_icon::{
    Icon as TrayIconImage, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent,
};
use wry::{
    MemoryUsageLevel, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows,
    WebViewExtWindows,
};

const YTM_BRIDGE_JS: &str = include_str!("assets/ytm_bridge.js");
const CUSTOM_STYLE_HTML: &str = include_str!("assets/custom_style.html");
const YTM_URL: &str = "https://music.youtube.com";
const DEFAULT_SIGN_IN_URL: &str =
    "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F";

// Memory-diet flags for the single YouTube Music WebView2 while keeping audio uninterrupted
const BROWSER_ARGS: &str = "--autoplay-policy=no-user-gesture-required \
    --disable-background-timer-throttling \
    --disable-renderer-backgrounding \
    --disable-backgrounding-occluded-windows \
    --disable-extensions \
    --disable-background-networking \
    --js-flags=--max-old-space-size=192";

#[derive(Debug)]
enum UserEvent {
    YtmIpc(String),
    CustomStyleIpc(String),
    Menu(MenuEvent),
    Tray(TrayIconEvent),
    ArtLoaded {
        url: String,
        bgra: Vec<u8>,
        width: u32,
        height: u32,
    },
    UpdateAvailable(UpdateInfo),
    UpdateProgress(u8),
    UpdateReadyToRestart(PathBuf),
    UpdateFailed(String),
    Ticker,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthPayload {
    logged_in: bool,
    #[serde(default)]
    sign_in_url: String,
}

#[derive(Debug, Deserialize)]
struct PageUrlPayload {
    #[serde(default)]
    host: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
enum YtmMessage {
    TrackState(TrackState),
    AuthStatus(AuthPayload),
    PageUrl(PageUrlPayload),
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum CustomStyleMessage {
    Update { style: CustomStyle },
    Close,
}

struct MenuIds {
    ctx_toggle_ytm: MenuId,
    ctx_play_pause: MenuId,
    ctx_prev: MenuId,
    ctx_next: MenuId,
    ctx_always_on_top: MenuId,
    ctx_lock_pos: MenuId,
    ctx_click_through: MenuId,
    ctx_auto_start: MenuId,
    ctx_bg_transparent: MenuId,
    ctx_bg_dark: MenuId,
    ctx_bg_light: MenuId,
    ctx_size_compact: MenuId,
    ctx_size_normal: MenuId,
    ctx_size_large: MenuId,
    ctx_style_custom: MenuId,
    ctx_reset_pos: MenuId,
    ctx_reload_ytm: MenuId,
    ctx_quit: MenuId,

    tray_toggle_ytm: MenuId,
    tray_toggle_overlay: MenuId,
    tray_click_through: MenuId,
    tray_auto_start: MenuId,
    tray_reset_pos: MenuId,
    tray_play_pause: MenuId,
    tray_prev: MenuId,
    tray_next: MenuId,
    tray_quit: MenuId,
}

fn get_hwnd(window: &Window) -> Option<isize> {
    let handle = window.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
        _ => None,
    }
}

fn is_position_on_any_monitor(window: &Window, x: i32, y: i32) -> bool {
    for m in window.available_monitors() {
        let pos = m.position();
        let size = m.size();
        let min_x = pos.x - 100;
        let max_x = pos.x + size.width as i32 - 60;
        let min_y = pos.y - 20;
        let max_y = pos.y + size.height as i32 - 40;
        if x >= min_x && x <= max_x && y >= min_y && y <= max_y {
            return true;
        }
    }
    false
}

fn default_overlay_position(window: &Window) -> PhysicalPosition<i32> {
    if let Some(monitor) = window.current_monitor().or_else(|| window.primary_monitor()) {
        let pos = monitor.position();
        let scale = monitor.scale_factor();
        let margin = (24.0 * scale).round() as i32;
        return PhysicalPosition::new(pos.x + margin, pos.y + margin);
    }
    PhysicalPosition::new(24, 24)
}

fn is_trusted_sign_in_url(url: &str) -> bool {
    url.starts_with("https://accounts.google.com/")
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn current_prompt(
    update_progress: Option<u8>,
    has_update: bool,
    needs_login: bool,
) -> OverlayPrompt {
    if update_progress.is_some() {
        OverlayPrompt::Updating
    } else if has_update {
        OverlayPrompt::Update
    } else if needs_login {
        OverlayPrompt::Login
    } else {
        OverlayPrompt::None
    }
}

fn send_ytm_control(ytm_webview: &WebView, action: &str, value: Option<f64>) {
    let cmd = match value {
        Some(v) => serde_json::json!({ "action": action, "value": v }),
        None => serde_json::json!({ "action": action }),
    };
    let js = format!("window.__ytmControl && window.__ytmControl({});", cmd);
    let _ = ytm_webview.evaluate_script(&js);
}

fn main() {
    updater::handle_post_update_startup();
    let mut cfg = AppConfig::load();
    let reg_auto_start = autostart::sync_if_enabled();
    if cfg.auto_start != reg_auto_start {
        cfg.auto_start = reg_auto_start;
        cfg.save();
    }
    let webview_dir = AppConfig::webview_data_dir();
    let _ = fs::create_dir_all(&webview_dir);

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    {
        let p = proxy.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |ev| {
            let _ = p.send_event(UserEvent::Menu(ev));
        })));
    }
    {
        let p = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |ev| {
            let _ = p.send_event(UserEvent::Tray(ev));
        }));
    }

    let (icon_rgba, icon_w, icon_h) = icon::generate_rgba_icon();
    let win_icon = WindowIcon::from_rgba(icon_rgba.clone(), icon_w, icon_h).ok();
    let tray_icon_img = TrayIconImage::from_rgba(icon_rgba, icon_w, icon_h)
        .expect("Failed to create tray icon image");

    // 1. Pure Win32 Layered Overlay Window (ZERO WebView2, ZERO OpenGL!)
    let (ov_w, ov_h) = cfg.overlay_dimensions();
    let overlay_window = WindowBuilder::new()
        .with_title("YT Music Overlay")
        .with_inner_size(LogicalSize::new(ov_w, ov_h))
        .with_decorations(false)
        .with_undecorated_shadow(false)
        .with_always_on_top(cfg.always_on_top)
        .with_resizable(false)
        .with_skip_taskbar(true)
        .build(&event_loop)
        .expect("Failed to create overlay window");

    if let (Some(x), Some(y)) = (cfg.overlay_x, cfg.overlay_y) {
        if is_position_on_any_monitor(&overlay_window, x, y) {
            overlay_window.set_outer_position(PhysicalPosition::new(x, y));
        } else {
            overlay_window.set_outer_position(default_overlay_position(&overlay_window));
        }
    } else {
        overlay_window.set_outer_position(default_overlay_position(&overlay_window));
    }

    let overlay_hwnd = get_hwnd(&overlay_window).expect("Overlay HWND");
    let init_size = overlay_window.inner_size();
    let init_scale = overlay_window.scale_factor() as f32;
    let mut overlay_d2d = D2DOverlay::new(
        overlay_hwnd,
        init_size.width as i32,
        init_size.height as i32,
        init_scale,
    )
    .expect("Failed to initialize Direct2D overlay");

    if cfg.click_through_bg {
        set_click_through(overlay_hwnd, true);
    }

    // 2. Single Diet WebView2 for REAL YouTube Music (full Google login & recommendations)
    let ytm_window = WindowBuilder::new()
        .with_title("YouTube Music")
        .with_inner_size(LogicalSize::new(cfg.ytm_width as f64, cfg.ytm_height as f64))
        .with_visible(false)
        .with_theme(Some(WindowTheme::Dark))
        .with_window_icon(win_icon.clone())
        .build(&event_loop)
        .expect("Failed to create YouTube Music window");

    let mut web_context = WebContext::new(Some(webview_dir));
    let ytm_proxy = proxy.clone();
    let ytm_webview = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_url(YTM_URL)
        .with_autoplay(true)
        .with_initialization_script(YTM_BRIDGE_JS)
        .with_additional_browser_args(BROWSER_ARGS)
        .with_ipc_handler(move |req| {
            let _ = ytm_proxy.send_event(UserEvent::YtmIpc(req.into_body()));
        })
        .build(&ytm_window)
        .expect("Failed to create YouTube Music WebView");

    // Start in Low memory usage level while YT Music window is hidden
    let _ = ytm_webview.set_memory_usage_level(MemoryUsageLevel::Low);

    // 2b. Pre-create hidden Custom Style window reusing the exact same WebView2 environment
    //     (must be created before event_loop.run to avoid re-entrant message pump panic in tao)
    let custom_window = WindowBuilder::new()
        .with_title("오버레이 커스텀 스타일")
        .with_inner_size(LogicalSize::new(444.0, 540.0))
        .with_visible(false)
        .with_resizable(false)
        .with_theme(Some(WindowTheme::Dark))
        .with_window_icon(win_icon)
        .build(&event_loop)
        .expect("Failed to create custom style window");

    let init_custom_json =
        serde_json::to_string(&cfg.custom_style).unwrap_or_else(|_| "{}".to_string());
    let custom_html = CUSTOM_STYLE_HTML.replace("__INITIAL_STYLE_JSON__", &init_custom_json);
    let custom_proxy = proxy.clone();
    let custom_webview = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_environment(ytm_webview.environment())
        .with_background_color((13, 13, 17, 255))
        .with_html(&custom_html)
        .with_ipc_handler(move |req| {
            let _ = custom_proxy.send_event(UserEvent::CustomStyleIpc(req.into_body()));
        })
        .build(&custom_window)
        .expect("Failed to create custom style WebView");
    let _ = custom_webview.set_memory_usage_level(MemoryUsageLevel::Low);

    let mut ytm_visible = false;
    let mut overlay_visible = true;

    // 3. Single shared lightweight ticker for marquee animation & selective click-through hit-test
    let marquee_needed = Arc::new(AtomicBool::new(false));
    let click_through_flag = Arc::new(AtomicBool::new(cfg.click_through_bg));
    {
        let m_flag = Arc::clone(&marquee_needed);
        let ct_flag = Arc::clone(&click_through_flag);
        let tick_proxy = proxy.clone();
        thread::spawn(move || loop {
            let ct = ct_flag.load(Ordering::Relaxed);
            let mq = m_flag.load(Ordering::Relaxed);
            if ct {
                thread::sleep(Duration::from_millis(18));
                if tick_proxy.send_event(UserEvent::Ticker).is_err() {
                    break;
                }
            } else if mq {
                thread::sleep(Duration::from_millis(33));
                if tick_proxy.send_event(UserEvent::Ticker).is_err() {
                    break;
                }
            } else {
                thread::sleep(Duration::from_millis(250));
            }
        });
    }

    // 4. Native Right-Click Context Menu for Overlay
    let ctx_toggle_ytm = MenuItem::new("YT Music 열기", true, None);
    let ctx_play_pause = MenuItem::new("재생 / 일시정지", true, None);
    let ctx_prev = MenuItem::new("이전 곡", true, None);
    let ctx_next = MenuItem::new("다음 곡", true, None);
    let ctx_always_on_top = CheckMenuItem::new("항상 위에 표시", true, cfg.always_on_top, None);
    let ctx_lock_pos = CheckMenuItem::new("위치 잠금", true, cfg.position_locked, None);
    let ctx_click_through =
        CheckMenuItem::new("버튼 외 입력 투과", true, cfg.click_through_bg, None);
    let ctx_auto_start =
        CheckMenuItem::new("Windows 시작 시 자동 실행", true, cfg.auto_start, None);

    let ctx_bg_transparent = CheckMenuItem::new(
        "완전 투명",
        true,
        cfg.bg_style == "transparent"
            || (cfg.bg_style != "dark" && cfg.bg_style != "light" && cfg.bg_style != "custom"),
        None,
    );
    let ctx_bg_dark = CheckMenuItem::new("반투명 다크", true, cfg.bg_style == "dark", None);
    let ctx_bg_light = CheckMenuItem::new("반투명 라이트", true, cfg.bg_style == "light", None);

    let ctx_size_compact =
        CheckMenuItem::new("작게 (Compact)", true, cfg.overlay_size == "compact", None);
    let ctx_size_normal = CheckMenuItem::new(
        "기본 (Normal)",
        true,
        cfg.overlay_size == "normal"
            || (cfg.overlay_size != "compact"
                && cfg.overlay_size != "large"
                && cfg.overlay_size != "custom"),
        None,
    );
    let ctx_size_large =
        CheckMenuItem::new("크게 (Large)", true, cfg.overlay_size == "large", None);
    let ctx_style_custom =
        CheckMenuItem::new("커스텀...", true, cfg.is_custom_style(), None);
    let ctx_style_submenu = Submenu::with_items(
        "오버레이 스타일",
        true,
        &[
            &ctx_bg_transparent,
            &ctx_bg_dark,
            &ctx_bg_light,
            &PredefinedMenuItem::separator(),
            &ctx_size_compact,
            &ctx_size_normal,
            &ctx_size_large,
            &PredefinedMenuItem::separator(),
            &ctx_style_custom,
        ],
    )
    .expect("Failed to build overlay style submenu");

    let ctx_reset_pos = MenuItem::new("오버레이 위치 초기화", true, None);
    let ctx_reload_ytm = MenuItem::new("YT Music 새로고침", true, None);
    let ctx_quit = MenuItem::new("종료", true, None);

    let context_menu = Menu::with_items(&[
        &ctx_toggle_ytm,
        &PredefinedMenuItem::separator(),
        &ctx_play_pause,
        &ctx_prev,
        &ctx_next,
        &PredefinedMenuItem::separator(),
        &ctx_always_on_top,
        &ctx_lock_pos,
        &ctx_click_through,
        &ctx_auto_start,
        &ctx_style_submenu,
        &ctx_reset_pos,
        &ctx_reload_ytm,
        &PredefinedMenuItem::separator(),
        &ctx_quit,
    ])
    .expect("Failed to build context menu");

    // 5. System Tray Menu & Icon
    let tray_toggle_ytm = MenuItem::new("YT Music 열기", true, None);
    let tray_toggle_overlay = MenuItem::new("오버레이 숨기기", true, None);
    let tray_click_through =
        CheckMenuItem::new("버튼 외 입력 투과", true, cfg.click_through_bg, None);
    let tray_auto_start =
        CheckMenuItem::new("Windows 시작 시 자동 실행", true, cfg.auto_start, None);
    let tray_reset_pos = MenuItem::new("오버레이 위치 초기화", true, None);
    let tray_play_pause = MenuItem::new("재생 / 일시정지", true, None);
    let tray_prev = MenuItem::new("이전 곡", true, None);
    let tray_next = MenuItem::new("다음 곡", true, None);
    let tray_quit = MenuItem::new("종료", true, None);

    let tray_menu = Menu::with_items(&[
        &tray_toggle_ytm,
        &tray_toggle_overlay,
        &tray_click_through,
        &tray_auto_start,
        &tray_reset_pos,
        &PredefinedMenuItem::separator(),
        &tray_play_pause,
        &tray_prev,
        &tray_next,
        &PredefinedMenuItem::separator(),
        &tray_quit,
    ])
    .expect("Failed to build tray menu");

    let _tray_icon = TrayIconBuilder::new()
        .with_menu(Box::new(tray_menu))
        .with_tooltip("YT Music Overlay")
        .with_icon(tray_icon_img)
        .build()
        .expect("Failed to create tray icon");

    let ids = MenuIds {
        ctx_toggle_ytm: ctx_toggle_ytm.id().clone(),
        ctx_play_pause: ctx_play_pause.id().clone(),
        ctx_prev: ctx_prev.id().clone(),
        ctx_next: ctx_next.id().clone(),
        ctx_always_on_top: ctx_always_on_top.id().clone(),
        ctx_lock_pos: ctx_lock_pos.id().clone(),
        ctx_click_through: ctx_click_through.id().clone(),
        ctx_auto_start: ctx_auto_start.id().clone(),
        ctx_bg_transparent: ctx_bg_transparent.id().clone(),
        ctx_bg_dark: ctx_bg_dark.id().clone(),
        ctx_bg_light: ctx_bg_light.id().clone(),
        ctx_size_compact: ctx_size_compact.id().clone(),
        ctx_size_normal: ctx_size_normal.id().clone(),
        ctx_size_large: ctx_size_large.id().clone(),
        ctx_style_custom: ctx_style_custom.id().clone(),
        ctx_reset_pos: ctx_reset_pos.id().clone(),
        ctx_reload_ytm: ctx_reload_ytm.id().clone(),
        ctx_quit: ctx_quit.id().clone(),

        tray_toggle_ytm: tray_toggle_ytm.id().clone(),
        tray_toggle_overlay: tray_toggle_overlay.id().clone(),
        tray_click_through: tray_click_through.id().clone(),
        tray_auto_start: tray_auto_start.id().clone(),
        tray_reset_pos: tray_reset_pos.id().clone(),
        tray_play_pause: tray_play_pause.id().clone(),
        tray_prev: tray_prev.id().clone(),
        tray_next: tray_next.id().clone(),
        tray_quit: tray_quit.id().clone(),
    };

    let overlay_id = overlay_window.id();
    let ytm_id = ytm_window.id();
    let custom_id = custom_window.id();

    // Live UI & auth interaction state
    let mut track = TrackState::default();
    let mut cursor_dip: Option<(f32, f32)> = None;
    let mut hover_region = HitRegion::None;
    let mut dragging_vol = false;
    let mut vol_lock_until = Instant::now();
    let mut last_vol_send = Instant::now() - Duration::from_secs(1);
    let mut local_vol: f32 = 50.0;
    let mut local_muted = false;
    let mut seeking = false;
    let mut seek_preview_pct: f32 = 0.0;
    let mut seek_lock_until = Instant::now();
    let mut last_art_click: Option<Instant> = None;
    let mut requested_art_url = String::new();
    let mut last_marquee_draw = Instant::now();

    // Login prompt, update prompt & post-login refresh state
    let mut needs_login = false;
    let mut login_url = DEFAULT_SIGN_IN_URL.to_string();
    let mut awaiting_login_completion = false;
    let mut login_refreshed = false;
    let mut available_update: Option<UpdateInfo> = None;
    let mut update_progress: Option<u8> = None;
    let mut update_failed = false;

    {
        let update_proxy = proxy.clone();
        thread::spawn(move || {
            if let Some(info) = updater::check_latest_release() {
                let _ = update_proxy.send_event(UserEvent::UpdateAvailable(info));
            }
        });
    }

    let set_ytm_visibility = |visible: bool,
                              ytm_visible_flag: &mut bool,
                              ytm_win: &Window,
                              ytm_wv: &WebView,
                              ctx_item: &MenuItem,
                              tray_item: &MenuItem| {
        *ytm_visible_flag = visible;
        ytm_win.set_visible(visible);
        if visible {
            let _ = ytm_wv.set_memory_usage_level(MemoryUsageLevel::Normal);
            ytm_win.set_minimized(false);
            ytm_win.set_focus();
            ctx_item.set_text("YT Music 숨기기");
            tray_item.set_text("YT Music 숨기기");
        } else {
            let _ = ytm_wv.set_memory_usage_level(MemoryUsageLevel::Low);
            ctx_item.set_text("YT Music 열기");
            tray_item.set_text("YT Music 열기");
        }
    };

    // Initial render
    overlay_d2d.render(&OverlayRenderState {
        track: &track,
        bg_style: &cfg.bg_style,
        size_mode: &cfg.overlay_size,
        custom_style: &cfg.custom_style,
        hover: hover_region,
        pointer_in_card: false,
        click_through_bg: cfg.click_through_bg,
        needs_login,
        update_version: available_update.as_ref().map(|u| u.version.as_str()),
        update_progress,
        update_failed,
        display_volume: local_vol,
        display_muted: local_muted,
        display_progress: 0.0,
        seeking: false,
        dragging_vol: false,
    });
    marquee_needed.store(overlay_d2d.marquee_active, Ordering::Relaxed);

    let art_proxy = proxy.clone();
    let update_action_proxy = proxy.clone();

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        let mut needs_redraw = false;

        let sync_style_checks = |c: &AppConfig| {
            ctx_bg_transparent.set_checked(
                c.bg_style == "transparent"
                    || (c.bg_style != "dark" && c.bg_style != "light" && c.bg_style != "custom"),
            );
            ctx_bg_dark.set_checked(c.bg_style == "dark");
            ctx_bg_light.set_checked(c.bg_style == "light");
            ctx_size_compact.set_checked(c.overlay_size == "compact");
            ctx_size_normal.set_checked(
                c.overlay_size == "normal"
                    || (c.overlay_size != "compact"
                        && c.overlay_size != "large"
                        && c.overlay_size != "custom"),
            );
            ctx_size_large.set_checked(c.overlay_size == "large");
            ctx_style_custom.set_checked(c.is_custom_style());
        };

        match event {
            Event::WindowEvent {
                window_id,
                event: win_event,
                ..
            } => match win_event {
                WindowEvent::CloseRequested => {
                    if window_id == custom_id {
                        custom_window.set_visible(false);
                        let _ = custom_webview.set_memory_usage_level(MemoryUsageLevel::Low);
                    } else if window_id == ytm_id {
                        set_ytm_visibility(
                            false,
                            &mut ytm_visible,
                            &ytm_window,
                            &ytm_webview,
                            &ctx_toggle_ytm,
                            &tray_toggle_ytm,
                        );
                    } else if window_id == overlay_id {
                        cfg.save();
                        *control_flow = ControlFlow::Exit;
                    }
                }
                WindowEvent::Moved(pos) => {
                    if window_id == overlay_id {
                        cfg.overlay_x = Some(pos.x);
                        cfg.overlay_y = Some(pos.y);
                    }
                }
                WindowEvent::Focused(false) => {
                    if window_id == overlay_id {
                        dragging_vol = false;
                        seeking = false;
                        cfg.save();
                        needs_redraw = true;
                    }
                }
                WindowEvent::Resized(size) => {
                    if window_id == overlay_id && size.width > 0 && size.height > 0 {
                        let scale = overlay_window.scale_factor() as f32;
                        overlay_d2d.resize(size.width as i32, size.height as i32, scale);
                        needs_redraw = true;
                    } else if window_id == ytm_id && size.width > 200 && size.height > 200 {
                        let scale = ytm_window.scale_factor();
                        cfg.ytm_width = ((size.width as f64) / scale).round() as u32;
                        cfg.ytm_height = ((size.height as f64) / scale).round() as u32;
                    }
                }
                WindowEvent::ScaleFactorChanged {
                    scale_factor,
                    new_inner_size,
                } => {
                    if window_id == overlay_id {
                        overlay_d2d.resize(
                            new_inner_size.width as i32,
                            new_inner_size.height as i32,
                            scale_factor as f32,
                        );
                        needs_redraw = true;
                    }
                }
                WindowEvent::CursorMoved { position, .. } if window_id == overlay_id => {
                    let scale = overlay_window.scale_factor() as f32;
                    let x = position.x as f32 / scale;
                    let y = position.y as f32 / scale;
                    cursor_dip = Some((x, y));

                    let prompt =
                        current_prompt(update_progress, available_update.is_some(), needs_login);
                    let lay = overlay_d2d.layout(&cfg.overlay_size, &cfg.custom_style);
                    let new_hover = lay.hit_test(x, y, prompt);
                    if new_hover != hover_region {
                        hover_region = new_hover;
                        needs_redraw = true;
                    }

                    if dragging_vol {
                        let v = (lay.vol_ratio_at(x) * 100.0).round();
                        local_vol = v;
                        local_muted = v <= 0.5;
                        vol_lock_until = Instant::now() + Duration::from_millis(800);
                        if last_vol_send.elapsed() >= Duration::from_millis(35) {
                            send_ytm_control(&ytm_webview, "set_volume", Some(v as f64));
                            last_vol_send = Instant::now();
                        }
                        needs_redraw = true;
                    } else if seeking {
                        seek_preview_pct = lay.prog_ratio_at(x) * 100.0;
                        needs_redraw = true;
                    }
                }
                WindowEvent::CursorLeft { .. } if window_id == overlay_id => {
                    cursor_dip = None;
                    hover_region = HitRegion::None;
                    needs_redraw = true;
                }
                WindowEvent::MouseWheel { delta, .. }
                    if window_id == overlay_id
                        && current_prompt(
                            update_progress,
                            available_update.is_some(),
                            needs_login,
                        ) == OverlayPrompt::None =>
                {
                    if let Some((x, y)) = cursor_dip {
                        let lay = overlay_d2d.layout(&cfg.overlay_size, &cfg.custom_style);
                        let vr = lay.vol_row;
                        if x >= vr.left && x <= vr.right && y >= vr.top && y <= vr.bottom {
                            let dy = match delta {
                                MouseScrollDelta::LineDelta(_, y) => y,
                                MouseScrollDelta::PixelDelta(p) => p.y as f32,
                                _ => 0.0,
                            };
                            if dy.abs() > 0.01 {
                                let step = if dy > 0.0 { 5.0 } else { -5.0 };
                                let cur = if local_muted { 0.0 } else { local_vol };
                                let next = (cur + step).clamp(0.0, 100.0).round();
                                local_vol = next;
                                local_muted = next <= 0.5;
                                vol_lock_until = Instant::now() + Duration::from_millis(750);
                                send_ytm_control(&ytm_webview, "set_volume", Some(next as f64));
                                needs_redraw = true;
                            }
                        }
                    }
                }
                WindowEvent::MouseInput { state, button, .. } if window_id == overlay_id => {
                    match (button, state) {
                        (TaoMouseButton::Right, ElementState::Released) => {
                            unsafe {
                                let _ = context_menu
                                    .show_context_menu_for_hwnd(overlay_hwnd, None);
                            }
                        }
                        (TaoMouseButton::Left, ElementState::Pressed) => {
                            if let Some((x, y)) = cursor_dip {
                                let prompt = current_prompt(
                                    update_progress,
                                    available_update.is_some(),
                                    needs_login,
                                );
                                let lay = overlay_d2d.layout(&cfg.overlay_size, &cfg.custom_style);
                                match lay.hit_test(x, y, prompt) {
                                    HitRegion::BtnUpdate if update_progress.is_none() => {
                                        if let Some(info) = available_update.clone() {
                                            if info.exe_download_url.is_some() {
                                                update_progress = Some(0);
                                                update_failed = false;
                                                hover_region = HitRegion::None;
                                                needs_redraw = true;
                                                let p = update_action_proxy.clone();
                                                thread::spawn(move || {
                                                    let p_prog = p.clone();
                                                    match updater::download_and_replace_self(
                                                        &info,
                                                        move |pct| {
                                                            let _ = p_prog.send_event(
                                                                UserEvent::UpdateProgress(pct),
                                                            );
                                                        },
                                                    ) {
                                                        Ok(exe_path) => {
                                                            let _ = p.send_event(
                                                                UserEvent::UpdateReadyToRestart(
                                                                    exe_path,
                                                                ),
                                                            );
                                                        }
                                                        Err(err) => {
                                                            let _ = p.send_event(
                                                                UserEvent::UpdateFailed(err),
                                                            );
                                                        }
                                                    }
                                                });
                                            } else {
                                                updater::open_url_in_browser(&info.release_url);
                                                available_update = None;
                                                update_failed = false;
                                                hover_region = HitRegion::None;
                                                needs_redraw = true;
                                            }
                                        }
                                    }
                                    HitRegion::BtnSkipUpdate if update_progress.is_none() => {
                                        available_update = None;
                                        update_failed = false;
                                        hover_region = HitRegion::None;
                                        needs_redraw = true;
                                    }
                                    HitRegion::BtnLogin => {
                                        awaiting_login_completion = true;
                                        login_refreshed = false;
                                        set_ytm_visibility(
                                            true,
                                            &mut ytm_visible,
                                            &ytm_window,
                                            &ytm_webview,
                                            &ctx_toggle_ytm,
                                            &tray_toggle_ytm,
                                        );
                                        let target = if login_url.is_empty() {
                                            DEFAULT_SIGN_IN_URL
                                        } else {
                                            login_url.as_str()
                                        };
                                        let _ = ytm_webview.load_url(target);
                                    }
                                    HitRegion::BtnPrev => {
                                        send_ytm_control(&ytm_webview, "prev", None);
                                    }
                                    HitRegion::BtnPlay => {
                                        send_ytm_control(&ytm_webview, "play_pause", None);
                                    }
                                    HitRegion::BtnNext => {
                                        send_ytm_control(&ytm_webview, "next", None);
                                    }
                                    HitRegion::BtnMute => {
                                        vol_lock_until =
                                            Instant::now() + Duration::from_millis(500);
                                        local_muted = !local_muted;
                                        send_ytm_control(&ytm_webview, "toggle_mute", None);
                                        needs_redraw = true;
                                    }
                                    HitRegion::VolumeSlider => {
                                        dragging_vol = true;
                                        let v = (lay.vol_ratio_at(x) * 100.0).round();
                                        local_vol = v;
                                        local_muted = v <= 0.5;
                                        vol_lock_until =
                                            Instant::now() + Duration::from_millis(900);
                                        send_ytm_control(
                                            &ytm_webview,
                                            "set_volume",
                                            Some(v as f64),
                                        );
                                        last_vol_send = Instant::now();
                                        needs_redraw = true;
                                    }
                                    HitRegion::ProgressBar => {
                                        seeking = true;
                                        seek_preview_pct = lay.prog_ratio_at(x) * 100.0;
                                        needs_redraw = true;
                                    }
                                    HitRegion::AlbumArt if !cfg.click_through_bg => {
                                        let now = Instant::now();
                                        if let Some(prev) = last_art_click
                                            && now.duration_since(prev)
                                                <= Duration::from_millis(420)
                                        {
                                            last_art_click = None;
                                            set_ytm_visibility(
                                                true,
                                                &mut ytm_visible,
                                                &ytm_window,
                                                &ytm_webview,
                                                &ctx_toggle_ytm,
                                                &tray_toggle_ytm,
                                            );
                                            return;
                                        }
                                        last_art_click = Some(now);
                                        if !cfg.position_locked {
                                            let _ = overlay_window.drag_window();
                                            if let Ok(pos) = overlay_window.outer_position() {
                                                cfg.overlay_x = Some(pos.x);
                                                cfg.overlay_y = Some(pos.y);
                                                cfg.save();
                                            }
                                        }
                                    }
                                    HitRegion::CardBackground if !cfg.click_through_bg => {
                                        if !cfg.position_locked {
                                            let _ = overlay_window.drag_window();
                                            if let Ok(pos) = overlay_window.outer_position() {
                                                cfg.overlay_x = Some(pos.x);
                                                cfg.overlay_y = Some(pos.y);
                                                cfg.save();
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        (TaoMouseButton::Left, ElementState::Released) => {
                            if dragging_vol {
                                dragging_vol = false;
                                vol_lock_until = Instant::now() + Duration::from_millis(800);
                                send_ytm_control(
                                    &ytm_webview,
                                    "set_volume",
                                    Some(local_vol as f64),
                                );
                                needs_redraw = true;
                            }
                            if seeking {
                                seeking = false;
                                seek_lock_until = Instant::now() + Duration::from_millis(450);
                                send_ytm_control(
                                    &ytm_webview,
                                    "seek",
                                    Some(seek_preview_pct as f64),
                                );
                                needs_redraw = true;
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            },

            Event::UserEvent(user_event) => match user_event {
                UserEvent::YtmIpc(body) => {
                    if let Ok(msg) = serde_json::from_str::<YtmMessage>(&body) {
                        match msg {
                            YtmMessage::TrackState(next_state) => {
                                if !dragging_vol && Instant::now() >= vol_lock_until {
                                    local_vol = next_state.volume;
                                    local_muted = next_state.muted;
                                }

                                if next_state.artwork.is_empty() {
                                    if !overlay_d2d.art_url_loaded().is_empty() {
                                        overlay_d2d.clear_art();
                                    }
                                    requested_art_url.clear();
                                } else if next_state.artwork != requested_art_url {
                                    requested_art_url = next_state.artwork.clone();
                                    let url = next_state.artwork.clone();
                                    let p = art_proxy.clone();
                                    thread::spawn(move || {
                                        if let Some((bgra, w, h)) = fetch_rounded_bgra_art(&url) {
                                            let _ = p.send_event(UserEvent::ArtLoaded {
                                                url,
                                                bgra,
                                                width: w,
                                                height: h,
                                            });
                                        }
                                    });
                                }

                                track = next_state;
                                needs_redraw = true;
                            }

                            YtmMessage::AuthStatus(auth) => {
                                if !auth.logged_in {
                                    if is_trusted_sign_in_url(&auth.sign_in_url) {
                                        login_url = auth.sign_in_url;
                                    } else {
                                        login_url = DEFAULT_SIGN_IN_URL.to_string();
                                    }
                                    if !needs_login {
                                        needs_login = true;
                                        dragging_vol = false;
                                        seeking = false;
                                        hover_region = HitRegion::None;
                                    }
                                    needs_redraw = true;
                                } else {
                                    if needs_login {
                                        needs_login = false;
                                        hover_region = HitRegion::None;
                                    }
                                    needs_redraw = true;
                                    if awaiting_login_completion && !login_refreshed {
                                        awaiting_login_completion = false;
                                        login_refreshed = true;
                                        // Refresh cleanly onto YouTube Music home with the new logged-in session
                                        let _ = ytm_webview.load_url(YTM_URL);
                                    }
                                }
                            }

                            YtmMessage::PageUrl(page) => {
                                if awaiting_login_completion
                                    && matches!(
                                        page.host.as_str(),
                                        "www.youtube.com"
                                            | "youtube.com"
                                            | "myaccount.google.com"
                                    )
                                {
                                    let _ = ytm_webview.load_url(YTM_URL);
                                }
                            }
                        }
                    }
                }

                UserEvent::CustomStyleIpc(body) => {
                    if let Ok(msg) = serde_json::from_str::<CustomStyleMessage>(&body) {
                        match msg {
                            CustomStyleMessage::Update { mut style } => {
                                style.sanitize();
                                let size_changed = cfg.overlay_size != "custom"
                                    || cfg.custom_style.width != style.width
                                    || cfg.custom_style.height != style.height;
                                cfg.custom_style = style;
                                cfg.bg_style = "custom".to_string();
                                cfg.overlay_size = "custom".to_string();
                                if size_changed {
                                    let (w, h) = cfg.overlay_dimensions();
                                    overlay_window.set_inner_size(LogicalSize::new(w, h));
                                }
                                sync_style_checks(&cfg);
                                cfg.save();
                                needs_redraw = true;
                            }
                            CustomStyleMessage::Close => {
                                custom_window.set_visible(false);
                                let _ =
                                    custom_webview.set_memory_usage_level(MemoryUsageLevel::Low);
                            }
                        }
                    }
                }

                UserEvent::ArtLoaded {
                    url,
                    bgra,
                    width,
                    height,
                } => {
                    if url == requested_art_url {
                        overlay_d2d.set_art_bitmap(url, &bgra, width, height);
                        needs_redraw = true;
                    }
                }

                UserEvent::UpdateAvailable(info) => {
                    available_update = Some(info);
                    update_failed = false;
                    dragging_vol = false;
                    seeking = false;
                    hover_region = HitRegion::None;
                    needs_redraw = true;
                }

                UserEvent::UpdateProgress(pct) => {
                    update_progress = Some(pct);
                    needs_redraw = true;
                }

                UserEvent::UpdateReadyToRestart(exe_path) => {
                    cfg.save();
                    if updater::spawn_updated_binary(&exe_path).is_ok() {
                        *control_flow = ControlFlow::Exit;
                    } else {
                        update_progress = None;
                        update_failed = true;
                        hover_region = HitRegion::None;
                        needs_redraw = true;
                    }
                }

                UserEvent::UpdateFailed(_err) => {
                    update_progress = None;
                    update_failed = true;
                    hover_region = HitRegion::None;
                    needs_redraw = true;
                }

                UserEvent::Ticker => {
                    if overlay_visible {
                        // 1. Dynamic cross-process click-through outside interactive controls
                        if cfg.click_through_bg {
                            if dragging_vol || seeking {
                                set_click_through(overlay_hwnd, false);
                            } else {
                                let scale = overlay_window.scale_factor() as f32;
                                if let Some((x, y)) =
                                    cursor_pos_in_window_dip(overlay_hwnd, scale)
                                {
                                    let prompt = current_prompt(
                                        update_progress,
                                        available_update.is_some(),
                                        needs_login,
                                    );
                                    let lay =
                                        overlay_d2d.layout(&cfg.overlay_size, &cfg.custom_style);
                                    let hit = lay.hit_test(x, y, prompt);
                                    let in_vol_row = prompt == OverlayPrompt::None
                                        && x >= lay.vol_row.left
                                        && x <= lay.vol_row.right
                                        && y >= lay.vol_row.top
                                        && y <= lay.vol_row.bottom;
                                    if hit.is_interactive() || in_vol_row {
                                        set_click_through(overlay_hwnd, false);
                                        cursor_dip = Some((x, y));
                                        if hover_region != hit {
                                            hover_region = hit;
                                            needs_redraw = true;
                                        }
                                    } else {
                                        set_click_through(overlay_hwnd, true);
                                        cursor_dip = None;
                                        if hover_region != HitRegion::None {
                                            hover_region = HitRegion::None;
                                            needs_redraw = true;
                                        }
                                    }
                                } else {
                                    set_click_through(overlay_hwnd, true);
                                    cursor_dip = None;
                                    if hover_region != HitRegion::None {
                                        hover_region = HitRegion::None;
                                        needs_redraw = true;
                                    }
                                }
                            }
                        }

                        // 2. Smooth marquee animation (~30fps only while scrolling)
                        if overlay_d2d.marquee_active
                            && last_marquee_draw.elapsed() >= Duration::from_millis(30)
                        {
                            needs_redraw = true;
                        }
                    }
                }

                UserEvent::Menu(ev) => {
                    let id = ev.id();
                    if id == &ids.ctx_toggle_ytm || id == &ids.tray_toggle_ytm {
                        let next = !ytm_visible;
                        set_ytm_visibility(
                            next,
                            &mut ytm_visible,
                            &ytm_window,
                            &ytm_webview,
                            &ctx_toggle_ytm,
                            &tray_toggle_ytm,
                        );
                    } else if id == &ids.tray_toggle_overlay {
                        overlay_visible = !overlay_visible;
                        overlay_window.set_visible(overlay_visible);
                        if overlay_visible {
                            tray_toggle_overlay.set_text("오버레이 숨기기");
                            needs_redraw = true;
                        } else {
                            tray_toggle_overlay.set_text("오버레이 표시");
                        }
                    } else if id == &ids.ctx_play_pause || id == &ids.tray_play_pause {
                        send_ytm_control(&ytm_webview, "play_pause", None);
                    } else if id == &ids.ctx_prev || id == &ids.tray_prev {
                        send_ytm_control(&ytm_webview, "prev", None);
                    } else if id == &ids.ctx_next || id == &ids.tray_next {
                        send_ytm_control(&ytm_webview, "next", None);
                    } else if id == &ids.ctx_always_on_top {
                        cfg.always_on_top = ctx_always_on_top.is_checked();
                        overlay_window.set_always_on_top(cfg.always_on_top);
                        cfg.save();
                    } else if id == &ids.ctx_lock_pos {
                        cfg.position_locked = ctx_lock_pos.is_checked();
                        cfg.save();
                    } else if id == &ids.ctx_click_through || id == &ids.tray_click_through {
                        let enabled = if id == &ids.ctx_click_through {
                            ctx_click_through.is_checked()
                        } else {
                            tray_click_through.is_checked()
                        };
                        cfg.click_through_bg = enabled;
                        ctx_click_through.set_checked(enabled);
                        tray_click_through.set_checked(enabled);
                        click_through_flag.store(enabled, Ordering::Relaxed);
                        set_click_through(overlay_hwnd, enabled);
                        cfg.save();
                        needs_redraw = true;
                    } else if id == &ids.ctx_auto_start || id == &ids.tray_auto_start {
                        let enabled = if id == &ids.ctx_auto_start {
                            ctx_auto_start.is_checked()
                        } else {
                            tray_auto_start.is_checked()
                        };
                        let actual = match autostart::set_enabled(enabled) {
                            Ok(()) => enabled,
                            Err(_) => autostart::is_enabled(),
                        };
                        cfg.auto_start = actual;
                        ctx_auto_start.set_checked(actual);
                        tray_auto_start.set_checked(actual);
                        cfg.save();
                    } else if id == &ids.ctx_bg_transparent
                        || id == &ids.ctx_bg_dark
                        || id == &ids.ctx_bg_light
                    {
                        let style = if id == &ids.ctx_bg_dark {
                            "dark"
                        } else if id == &ids.ctx_bg_light {
                            "light"
                        } else {
                            "transparent"
                        };
                        cfg.bg_style = style.to_string();
                        sync_style_checks(&cfg);
                        cfg.save();
                        needs_redraw = true;
                    } else if id == &ids.ctx_size_compact
                        || id == &ids.ctx_size_normal
                        || id == &ids.ctx_size_large
                    {
                        let sz = if id == &ids.ctx_size_compact {
                            "compact"
                        } else if id == &ids.ctx_size_large {
                            "large"
                        } else {
                            "normal"
                        };
                        cfg.overlay_size = sz.to_string();
                        let (w, h) = cfg.overlay_dimensions();
                        overlay_window.set_inner_size(LogicalSize::new(w, h));
                        sync_style_checks(&cfg);
                        cfg.save();
                        needs_redraw = true;
                    } else if id == &ids.ctx_style_custom {
                        let size_changed = cfg.overlay_size != "custom";
                        cfg.bg_style = "custom".to_string();
                        cfg.overlay_size = "custom".to_string();
                        if size_changed {
                            let (w, h) = cfg.overlay_dimensions();
                            overlay_window.set_inner_size(LogicalSize::new(w, h));
                        }
                        sync_style_checks(&cfg);
                        cfg.save();
                        needs_redraw = true;

                        let _ = custom_webview.set_memory_usage_level(MemoryUsageLevel::Normal);
                        if let Ok(json) = serde_json::to_string(&cfg.custom_style) {
                            let js = format!(
                                "window.__applyCustomStyle && window.__applyCustomStyle({});",
                                json
                            );
                            let _ = custom_webview.evaluate_script(&js);
                        }
                        custom_window.set_visible(true);
                        custom_window.set_minimized(false);
                        custom_window.set_focus();
                    } else if id == &ids.ctx_reset_pos || id == &ids.tray_reset_pos {
                        let pos = default_overlay_position(&overlay_window);
                        overlay_window.set_outer_position(pos);
                        overlay_visible = true;
                        overlay_window.set_visible(true);
                        tray_toggle_overlay.set_text("오버레이 숨기기");
                        cfg.overlay_x = Some(pos.x);
                        cfg.overlay_y = Some(pos.y);
                        cfg.save();
                        needs_redraw = true;
                    } else if id == &ids.ctx_reload_ytm {
                        let _ = ytm_webview.load_url(YTM_URL);
                    } else if id == &ids.ctx_quit || id == &ids.tray_quit {
                        cfg.save();
                        *control_flow = ControlFlow::Exit;
                    }
                }

                UserEvent::Tray(tray_ev) => {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = tray_ev
                    {
                        let next = !ytm_visible;
                        set_ytm_visibility(
                            next,
                            &mut ytm_visible,
                            &ytm_window,
                            &ytm_webview,
                            &ctx_toggle_ytm,
                            &tray_toggle_ytm,
                        );
                    }
                }
            },

            _ => {}
        }

        if needs_redraw && overlay_visible {
            let display_progress = if seeking || Instant::now() < seek_lock_until {
                seek_preview_pct
            } else {
                track.progress_percent as f32
            };
            overlay_d2d.render(&OverlayRenderState {
                track: &track,
                bg_style: &cfg.bg_style,
                size_mode: &cfg.overlay_size,
                custom_style: &cfg.custom_style,
                hover: hover_region,
                pointer_in_card: cursor_dip.is_some(),
                click_through_bg: cfg.click_through_bg,
                needs_login,
                update_version: available_update.as_ref().map(|u| u.version.as_str()),
                update_progress,
                update_failed,
                display_volume: local_vol,
                display_muted: local_muted,
                display_progress,
                seeking,
                dragging_vol,
            });
            last_marquee_draw = Instant::now();
            marquee_needed.store(overlay_d2d.marquee_active, Ordering::Relaxed);
        }
    });
}
