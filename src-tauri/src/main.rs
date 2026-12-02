#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod clipboard;
mod config;
mod lexical;
mod sidecar;
mod skins;

use clipboard::{spawn_clipboard_watcher, ClipboardSentinel};
use config::{
    resolve_data_dir, resolve_dict_db_path, resolve_frequency_dict_path, resolve_skins_dirs,
    AppConfig, MascotPosition,
};
use std::collections::HashMap;
use lexical::{LexicalEngine, LexicalReport};
use serde::{Deserialize, Serialize};
use sidecar::{spawn_idle_reaper, ChatReply, SidecarStatus, SidecarSupervisor, ToolCallRecord};
use skins::{LoadedSkin, SkinManager};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{
    menu::{MenuBuilder, MenuItemBuilder},
    tray::{MouseButton, TrayIconBuilder, TrayIconEvent},
    Emitter, Manager, State, WebviewWindow,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

#[cfg(windows)]
fn virtual_screen_bounds() -> Option<(i32, i32, u32, u32)> {
    #[link(name = "user32")]
    extern "system" {
        fn GetSystemMetrics(nIndex: i32) -> i32;
    }
    const SM_XVIRTUALSCREEN: i32 = 76;
    const SM_YVIRTUALSCREEN: i32 = 77;
    const SM_CXVIRTUALSCREEN: i32 = 78;
    const SM_CYVIRTUALSCREEN: i32 = 79;
    // SAFETY: GetSystemMetrics takes integer constants and returns screen metrics.
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if w > 0 && h > 0 {
            Some((x, y, w as u32, h as u32))
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
fn virtual_screen_bounds() -> Option<(i32, i32, u32, u32)> {
    None
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HitRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

struct AppState {
    config: Mutex<AppConfig>,
    lexical: Arc<Mutex<LexicalEngine>>,
    skins: Mutex<SkinManager>,
    clipboard: Arc<ClipboardSentinel>,
    sidecar: Arc<SidecarSupervisor>,
    startup_alert: Option<String>,
    hit_rects: Arc<Mutex<Vec<HitRect>>>,
    is_dragging: Arc<Mutex<bool>>,
}

#[tauri::command]
fn get_startup_alert(state: State<'_, AppState>) -> Option<String> {
    state.startup_alert.clone()
}

#[tauri::command]
fn get_active_skin(state: State<'_, AppState>) -> Result<LoadedSkin, String> {
    let skin_id = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?
        .active_skin
        .clone();
    let mgr = state
        .skins
        .lock()
        .map_err(|_| "SkinManager lock poisoned".to_string())?;
    mgr.load_skin(&skin_id)
}

#[tauri::command]
fn list_skins(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let mgr = state
        .skins
        .lock()
        .map_err(|_| "SkinManager lock poisoned".to_string())?;
    Ok(mgr.list_skins())
}

#[tauri::command]
fn reload_skin(state: State<'_, AppState>, skin_id: String) -> Result<LoadedSkin, String> {
    let mgr = state
        .skins
        .lock()
        .map_err(|_| "SkinManager lock poisoned".to_string())?;
    let loaded = mgr.load_skin(&skin_id)?;
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.active_skin = skin_id;
    cfg.save()?;
    Ok(loaded)
}

#[tauri::command]
fn get_mascot_position(state: State<'_, AppState>) -> Result<Option<MascotPosition>, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.mascot_position.clone())
}

#[tauri::command]
fn save_mascot_position(state: State<'_, AppState>, x: i32, y: i32) -> Result<(), String> {
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.mascot_position = Some(MascotPosition { x, y });
    cfg.save()
}

#[tauri::command]
fn get_state_fps(state: State<'_, AppState>) -> Result<HashMap<String, u32>, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.state_fps.clone())
}

#[tauri::command]
fn save_state_fps(
    state: State<'_, AppState>,
    state_name: String,
    fps: u32,
) -> Result<HashMap<String, u32>, String> {
    let clamped = fps.clamp(1, 24);
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.state_fps.insert(state_name, clamped);
    cfg.save()?;
    Ok(cfg.state_fps.clone())
}

#[tauri::command]
fn get_skin_scales(state: State<'_, AppState>) -> Result<HashMap<String, f64>, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.skin_scales.clone())
}

#[tauri::command]
fn save_skin_scale(
    state: State<'_, AppState>,
    skin_id: String,
    scale: f64,
) -> Result<HashMap<String, f64>, String> {
    if !scale.is_finite() {
        return Err("Invalid skin scale".to_string());
    }
    let normalized = (scale.clamp(0.1, 3.0) * 100.0).round() / 100.0;
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.skin_scales.insert(skin_id, normalized);
    cfg.save()?;
    Ok(cfg.skin_scales.clone())
}

#[tauri::command]
fn get_allow_web(state: State<'_, AppState>) -> Result<bool, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.mcp.allow_web)
}

#[tauri::command]
fn set_allow_web(state: State<'_, AppState>, allow: bool) -> Result<bool, String> {
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.mcp.allow_web = allow;
    cfg.save()?;
    state.sidecar.set_allow_web(allow);
    Ok(allow)
}

#[tauri::command]
fn inspect_text(state: State<'_, AppState>, text: String) -> Result<LexicalReport, String> {
    let engine = state
        .lexical
        .lock()
        .map_err(|_| "Lexical lock poisoned".to_string())?;
    engine.inspect(&text)
}

#[tauri::command]
fn accept_fix(state: State<'_, AppState>, corrected: String) -> Result<(), String> {
    state.clipboard.apply_fix(&corrected)?;
    let auto_paste = state
        .config
        .lock()
        .map(|c| c.auto_paste_on_accept)
        .unwrap_or(false);
    if auto_paste {
        clipboard::synthesize_ctrl_v();
    }
    Ok(())
}

#[tauri::command]
fn get_clipboard_watch(state: State<'_, AppState>) -> Result<bool, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.clipboard_watch)
}

#[tauri::command]
fn set_clipboard_watch(state: State<'_, AppState>, enabled: bool) -> Result<bool, String> {
    state.clipboard.set_enabled(enabled);
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.clipboard_watch = enabled;
    cfg.save()?;
    Ok(enabled)
}

#[tauri::command]
fn get_auto_paste(state: State<'_, AppState>) -> Result<bool, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.auto_paste_on_accept)
}

#[tauri::command]
fn set_auto_paste(state: State<'_, AppState>, enabled: bool) -> Result<bool, String> {
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.auto_paste_on_accept = enabled;
    cfg.save()?;
    Ok(enabled)
}

#[tauri::command]
fn add_user_word(state: State<'_, AppState>, word: String) -> Result<(), String> {
    let mut engine = state
        .lexical
        .lock()
        .map_err(|_| "Lexical lock poisoned".to_string())?;
    engine.add_user_word(&word, "custom", "User-approved word")
}

#[tauri::command]
fn set_click_through(window: WebviewWindow, ignore: bool) -> Result<(), String> {
    window
        .set_ignore_cursor_events(ignore)
        .map_err(|e| format!("Failed to toggle cursor click-through: {e}"))
}

#[tauri::command]
fn update_hit_region(
    state: State<'_, AppState>,
    rects: Vec<HitRect>,
    dragging: bool,
) -> Result<(), String> {
    if let Ok(mut guard) = state.hit_rects.lock() {
        *guard = rects;
    }
    if let Ok(mut drag_guard) = state.is_dragging.lock() {
        *drag_guard = dragging;
    }
    Ok(())
}

#[tauri::command]
async fn chat_send(
    state: State<'_, AppState>,
    prompt: String,
    system_prompt: Option<String>,
) -> Result<ChatReply, String> {
    let sys = system_prompt.unwrap_or_else(|| {
        "You are Pixel Word Gremlin, a crisp, helpful desktop writing co-pilot.".to_string()
    });
    state.sidecar.chat_completion(&prompt, &sys).await
}

#[tauri::command]
async fn sidecar_status(state: State<'_, AppState>) -> Result<SidecarStatus, String> {
    Ok(state.sidecar.status().await)
}

#[tauri::command]
fn get_tool_call_logs(limit: Option<usize>) -> Result<Vec<ToolCallRecord>, String> {
    let log_path = resolve_data_dir().join("mcp_tool_calls.log");
    if !log_path.is_file() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(&log_path)
        .map_err(|e| format!("Failed to read {}: {e}", log_path.display()))?;
    let max_items = limit.unwrap_or(20);
    let mut records: Vec<ToolCallRecord> = raw
        .lines()
        .filter_map(|line| serde_json::from_str::<ToolCallRecord>(line).ok())
        .collect();
    if records.len() > max_items {
        records = records.split_off(records.len() - max_items);
    }
    Ok(records)
}

#[tauri::command]
fn sidecar_stop(state: State<'_, AppState>) -> Result<(), String> {
    state.sidecar.stop();
    Ok(())
}

#[tauri::command]
fn quit_app(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    state.sidecar.stop();
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.close();
    } else {
        app.exit(0);
    }
    Ok(())
}

fn main() {
    let cfg = match AppConfig::load(None) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ALERT: Fatal config error (refusing fallback): {e}");
            std::process::exit(1);
        }
    };

    let lexical = match LexicalEngine::new(resolve_dict_db_path(), &resolve_frequency_dict_path()) {
        Ok(eng) => Arc::new(Mutex::new(eng)),
        Err(e) => {
            eprintln!("ALERT: Fatal LexicalEngine initialization error: {e}");
            std::process::exit(1);
        }
    };

    let clipboard = Arc::new(ClipboardSentinel::new(cfg.clipboard_watch));
    let sidecar = Arc::new(SidecarSupervisor::new(cfg.clone()));
    let startup_alert = match sidecar.preflight_check() {
        Ok(_) => None,
        Err(e) => {
            eprintln!("ALERT: Sidecar preflight failed: {e}");
            Some(e)
        }
    };
    let skins = Mutex::new(SkinManager::new(resolve_skins_dirs()));
    let hotkey = cfg.hotkey.clone();
    let idle_ttl = cfg.llm.idle_unload_seconds;

    let hit_rects = Arc::new(Mutex::new(Vec::new()));
    let is_dragging = Arc::new(Mutex::new(false));

    let app_state = AppState {
        config: Mutex::new(cfg),
        lexical: lexical.clone(),
        skins,
        clipboard: clipboard.clone(),
        sidecar: sidecar.clone(),
        startup_alert: startup_alert.clone(),
        hit_rects: hit_rects.clone(),
        is_dragging: is_dragging.clone(),
    };

    let builder = tauri::Builder::default()
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        let _ = app.emit("gremlin://toggle-chat", ());
                    }
                })
                .build(),
        )
        .manage(app_state)
        .invoke_handler(tauri::generate_handler![
            get_startup_alert,
            get_active_skin,
            list_skins,
            reload_skin,
            get_mascot_position,
            save_mascot_position,
            get_state_fps,
            save_state_fps,
            get_skin_scales,
            save_skin_scale,
            get_allow_web,
            set_allow_web,
            get_clipboard_watch,
            set_clipboard_watch,
            get_auto_paste,
            set_auto_paste,
            inspect_text,
            accept_fix,
            add_user_word,
            set_click_through,
            update_hit_region,
            chat_send,
            sidecar_status,
            get_tool_call_logs,
            sidecar_stop,
            quit_app,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            if let Some(main_win) = app.get_webview_window("main") {
                let _ = main_win.set_shadow(false);
                if let Some((vx, vy, vw, vh)) = virtual_screen_bounds() {
                    let _ = main_win.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(vx, vy)));
                    let _ = main_win.set_size(tauri::Size::Physical(tauri::PhysicalSize::new(vw, vh)));
                } else if let Ok(Some(monitor)) = main_win.current_monitor().or_else(|_| main_win.primary_monitor()) {
                    let _ = main_win.set_position(*monitor.position());
                    let _ = main_win.set_size(*monitor.size());
                }
                let rects_ref = hit_rects.clone();
                let drag_ref = is_dragging.clone();
                tauri::async_runtime::spawn(async move {
                    let mut last_ignore: Option<bool> = None;
                    let mut interval = tokio::time::interval(Duration::from_millis(40));
                    loop {
                        interval.tick().await;
                        let dragging = drag_ref.lock().map(|g| *g).unwrap_or(false);
                        let should_ignore = if dragging {
                            false
                        } else if let (Ok(cursor), Ok(win_pos), Ok(scale)) = (
                            main_win.cursor_position(),
                            main_win.inner_position(),
                            main_win.scale_factor(),
                        ) {
                            let lx = (cursor.x - win_pos.x as f64) / scale;
                            let ly = (cursor.y - win_pos.y as f64) / scale;
                            let inside = rects_ref
                                .lock()
                                .map(|rects| {
                                    rects.iter().any(|r| {
                                        let pad = 6.0;
                                        lx >= (r.x - pad)
                                            && lx <= (r.x + r.width + pad)
                                            && ly >= (r.y - pad)
                                            && ly <= (r.y + r.height + pad)
                                    })
                                })
                                .unwrap_or(false);
                            !inside
                        } else {
                            false
                        };

                        if last_ignore != Some(should_ignore) {
                            last_ignore = Some(should_ignore);
                            let _ = main_win.set_ignore_cursor_events(should_ignore);
                        }
                    }
                });
            }
            if let Some(ref alert) = startup_alert {
                let _ = handle.emit("gremlin://startup-alert", alert.clone());
            }
            if let Err(e) = handle.global_shortcut().register(hotkey.as_str()) {
                let msg = format!("Could not register global shortcut '{hotkey}': {e}");
                eprintln!("ALERT: {msg}");
                let _ = handle.emit("gremlin://startup-alert", msg);
            }

            // Build native System Tray icon & menu
            let toggle_chat_item = MenuItemBuilder::with_id("toggle_chat", "Toggle Chat / HUD").build(app)?;
            let open_settings_item = MenuItemBuilder::with_id("open_settings", "Open Settings & Speeds").build(app)?;
            let toggle_clip_item = MenuItemBuilder::with_id("toggle_clipboard", "Toggle Clipboard Inspector").build(app)?;
            let unload_llm_item = MenuItemBuilder::with_id("unload_llm", "Unload LLM Sidecar").build(app)?;
            let quit_item = MenuItemBuilder::with_id("quit", "Quit Word Gremlin").build(app)?;
            let tray_menu = MenuBuilder::new(app)
                .items(&[
                    &toggle_chat_item,
                    &open_settings_item,
                    &toggle_clip_item,
                    &unload_llm_item,
                    &quit_item,
                ])
                .build()?;

            let mut tray_builder = TrayIconBuilder::new()
                .menu(&tray_menu)
                .tooltip("Word Gremlin")
                .on_menu_event(|app_handle, event| match event.id().as_ref() {
                    "toggle_chat" => {
                        let _ = app_handle.emit("gremlin://toggle-chat", ());
                    }
                    "open_settings" => {
                        let _ = app_handle.emit("gremlin://open-settings", ());
                    }
                    "toggle_clipboard" => {
                        if let Some(st) = app_handle.try_state::<AppState>() {
                            if let Ok(mut cfg) = st.config.lock() {
                                cfg.clipboard_watch = !cfg.clipboard_watch;
                                st.clipboard.set_enabled(cfg.clipboard_watch);
                                let _ = cfg.save();
                                let _ = app_handle.emit("gremlin://clipboard-watch-changed", cfg.clipboard_watch);
                            }
                        }
                    }
                    "unload_llm" => {
                        if let Some(st) = app_handle.try_state::<AppState>() {
                            st.sidecar.stop();
                        }
                    }
                    "quit" => {
                        if let Some(st) = app_handle.try_state::<AppState>() {
                            st.sidecar.stop();
                        }
                        if let Some(w) = app_handle.get_webview_window("main") {
                            let _ = w.close();
                        } else {
                            app_handle.exit(0);
                        }
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        ..
                    } = event
                    {
                        let _ = tray.app_handle().emit("gremlin://toggle-chat", ());
                    }
                });

            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            let _ = tray_builder.build(app)?;
            spawn_clipboard_watcher(handle, clipboard, lexical);
            spawn_idle_reaper(sidecar.clone(), idle_ttl);
            Ok(())
        });

    let app = match builder.build(tauri::generate_context!()) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("Failed to build Tauri application: {e}");
            std::process::exit(1);
        }
    };

    app.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            if let Some(state) = app_handle.try_state::<AppState>() {
                state.sidecar.stop();
            }
        }
    });
}
