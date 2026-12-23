/*
######################################################
||                                                  ||
||  File:       main.rs                             ||
||  Abstract:   Tauri app bootstrap & tray.         ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Word Gremlin Tauri desktop overlay bootstrap, system tray, and IPC command registration.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use clipboard::{spawn_clipboard_watcher, ClipboardSentinel};
use config::{resolve_dict_db_path, resolve_lexicon_fst_path, resolve_skins_dirs, AppConfig};
use lexical::LexicalEngine;
use serde::{Deserialize, Serialize};
use sidecar::{spawn_idle_reaper, SidecarSupervisor};
use skins::SkinManager;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
#[cfg(not(windows))]
use std::time::Duration;
use tauri::{
    menu::{MenuBuilder, MenuItemBuilder},
    tray::{MouseButton, TrayIconBuilder, TrayIconEvent},
    Emitter, Manager, State,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

mod badges;
mod clipboard;
mod commands;
mod config;
mod expressive_tts;
mod job_object;
mod lexical;
mod logging;
mod pocket_tts;
mod sidecar;
mod skins;
mod tts;
mod wgs;
#[cfg(windows)]
mod win32_ffi;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[cfg(windows)]
fn virtual_screen_bounds() -> Option<(i32, i32, u32, u32)> {
    use crate::win32_ffi::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };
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
const fn virtual_screen_bounds() -> Option<(i32, i32, u32, u32)> {
    None
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct HitRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Shared application state managed by Tauri.
///
/// # Lock Ordering
///
/// When multiple locks must be held or acquired sequentially in a command handler,
/// acquire and release them in canonical order: `config` -> `skins` -> `tts`
/// (preferring short scoped blocks over nested locks). Never acquire `config`
/// while holding `skins` or `tts`.
pub(crate) struct AppState {
    pub shutdown: Arc<AtomicBool>,
    pub shutdown_notify: Arc<tokio::sync::Notify>,
    pub worker_handles: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>,
    pub config: Mutex<AppConfig>,
    pub lexical: Arc<Mutex<LexicalEngine>>,
    pub skins: Arc<Mutex<SkinManager>>,
    pub clipboard: Arc<ClipboardSentinel>,
    pub sidecar: Arc<SidecarSupervisor>,
    pub tts: Arc<tts::TtsSupervisor>,
    pub startup_alert: Option<String>,
    pub hit_rects: Arc<Mutex<Vec<HitRect>>>,
    pub is_dragging: Arc<Mutex<bool>>,
    pub panels_hit_rects: Arc<Mutex<Vec<HitRect>>>,
    pub panels_is_dragging: Arc<Mutex<bool>>,
}

pub(crate) fn track_worker_handle(
    handles: &Mutex<Vec<std::thread::JoinHandle<()>>>,
    handle: std::thread::JoinHandle<()>,
) {
    if let Ok(mut guard) = handles.lock() {
        guard.retain(|h| !h.is_finished());
        guard.push(handle);
    }
}

fn join_worker_handles(handles: &Mutex<Vec<std::thread::JoinHandle<()>>>) {
    let drained = match handles.lock() {
        Ok(mut guard) => std::mem::take(&mut *guard),
        Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
    };
    for handle in drained {
        let _ = handle.join();
    }
}

#[cfg(windows)]
mod win_hittest {
    use crate::win32_ffi::{
        CallNextHookEx, CloseHandle, CreateEventW, GetCurrentThreadId, GetMessageW,
        GetModuleHandleW, PostThreadMessageW, SetEvent, SetWindowsHookExW, UnhookWindowsHookEx,
        WaitForSingleObject, INFINITE, MSG, WH_MOUSE_LL, WM_QUIT,
    };
    use crate::{compute_should_ignore, HitRect};
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    static HOOK_THREAD_ID: AtomicU32 = AtomicU32::new(0);
    static HITTEST_EVENT: AtomicIsize = AtomicIsize::new(0);

    unsafe extern "system" fn mouse_hook_proc(code: i32, wparam: usize, lparam: isize) -> isize {
        if code >= 0 {
            let ev = HITTEST_EVENT.load(Ordering::Acquire);
            if ev != 0 {
                // SAFETY: `ev` is a valid Win32 auto-reset event handle cleared before CloseHandle.
                unsafe {
                    let _ = SetEvent(ev);
                }
            }
        }
        // SAFETY: Always forward to the next low-level mouse hook immediately.
        unsafe { CallNextHookEx(0, code, wparam, lparam) }
    }

    pub fn notify_update() {
        let ev = HITTEST_EVENT.load(Ordering::Acquire);
        if ev != 0 {
            // SAFETY: `ev` is a valid Win32 auto-reset event handle cleared before CloseHandle.
            unsafe {
                let _ = SetEvent(ev);
            }
        }
    }

    pub fn signal_shutdown() {
        let tid = HOOK_THREAD_ID.swap(0, Ordering::AcqRel);
        if tid != 0 {
            // SAFETY: Posting WM_QUIT to exit GetMessageW on the dedicated mouse-hook thread.
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
        }
        let ev = HITTEST_EVENT.load(Ordering::Acquire);
        if ev != 0 {
            // SAFETY: Waking the hittest worker thread so it observes shutdown and exits.
            unsafe {
                let _ = SetEvent(ev);
            }
        }
    }

    pub fn run_loop(
        main_win: tauri::WebviewWindow,
        rects_ref: Arc<Mutex<Vec<HitRect>>>,
        drag_ref: Arc<Mutex<bool>>,
        panels_win: Option<tauri::WebviewWindow>,
        panels_rects_ref: Arc<Mutex<Vec<HitRect>>>,
        panels_drag_ref: Arc<Mutex<bool>>,
        shutdown: Arc<AtomicBool>,
    ) {
        // SAFETY: Creates a Win32 auto-reset event (cleared before CloseHandle) and pumps
        // WH_MOUSE_LL on a dedicated non-blocking thread so hit-testing never stalls mouse input.
        unsafe {
            let ev = CreateEventW(std::ptr::null(), 0, 1, std::ptr::null());
            if ev == 0 {
                tracing::warn!("CreateEventW failed; hittest inactive");
                return;
            }
            HITTEST_EVENT.store(ev, Ordering::Release);

            let hook_shutdown = Arc::clone(&shutdown);
            let hook_thread = std::thread::Builder::new()
                .name("gremlin-mouse-hook".to_string())
                .spawn(move || {
                    let tid = GetCurrentThreadId();
                    HOOK_THREAD_ID.store(tid, Ordering::Release);
                    let h_mod = GetModuleHandleW(std::ptr::null());
                    let hook = SetWindowsHookExW(WH_MOUSE_LL, mouse_hook_proc, h_mod, 0);
                    if hook == 0 {
                        tracing::warn!("SetWindowsHookExW(WH_MOUSE_LL) failed; hittest inactive");
                        HOOK_THREAD_ID.store(0, Ordering::Release);
                        return;
                    }
                    if hook_shutdown.load(Ordering::Relaxed) {
                        let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
                    }
                    let mut msg = std::mem::zeroed::<MSG>();
                    while GetMessageW(&raw mut msg, 0, 0, 0) > 0 {
                        if hook_shutdown.load(Ordering::Relaxed) {
                            break;
                        }
                    }
                    let _ = UnhookWindowsHookEx(hook);
                    HOOK_THREAD_ID.store(0, Ordering::Release);
                });

            if let Err(err) = &hook_thread {
                tracing::warn!(error = %err, "Failed to spawn mouse hook thread");
            }

            let mut last_ignore: Option<bool> = None;
            let mut last_panels_ignore: Option<bool> = None;
            while !shutdown.load(Ordering::Relaxed) {
                let _ = WaitForSingleObject(ev, INFINITE);
                if shutdown.load(Ordering::Relaxed) {
                    break;
                }
                let should_ignore = compute_should_ignore(&main_win, &rects_ref, &drag_ref);
                if last_ignore != Some(should_ignore) {
                    last_ignore = Some(should_ignore);
                    let _ = main_win.set_ignore_cursor_events(should_ignore);
                }
                if let Some(ref pwin) = panels_win {
                    let panels_ignore =
                        compute_should_ignore(pwin, &panels_rects_ref, &panels_drag_ref);
                    if last_panels_ignore != Some(panels_ignore) {
                        last_panels_ignore = Some(panels_ignore);
                        let _ = pwin.set_ignore_cursor_events(panels_ignore);
                    }
                }
            }

            HITTEST_EVENT.store(0, Ordering::Release);
            let tid = HOOK_THREAD_ID.swap(0, Ordering::AcqRel);
            if tid != 0 {
                let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
            if let Ok(handle) = hook_thread {
                let _ = handle.join();
            }
            let _ = CloseHandle(ev);
        }
    }
}

fn compute_should_ignore(
    main_win: &tauri::WebviewWindow,
    rects_ref: &Mutex<Vec<HitRect>>,
    drag_ref: &Mutex<bool>,
) -> bool {
    let dragging = drag_ref.lock().is_ok_and(|g| *g);
    if dragging {
        return false;
    }
    if let (Ok(cursor), Ok(win_pos), Ok(scale)) = (
        main_win.cursor_position(),
        main_win.inner_position(),
        main_win.scale_factor(),
    ) {
        let lx = (cursor.x - f64::from(win_pos.x)) / scale;
        let ly = (cursor.y - f64::from(win_pos.y)) / scale;
        let inside = rects_ref.lock().is_ok_and(|rects| {
            rects.iter().any(|r| {
                let pad = 6.0;
                lx >= (r.x - pad)
                    && lx <= (r.x + r.width + pad)
                    && ly >= (r.y - pad)
                    && ly <= (r.y + r.height + pad)
            })
        });
        !inside
    } else {
        false
    }
}

#[cfg_attr(not(windows), allow(clippy::missing_const_for_fn))]
pub(crate) fn notify_hittest_update() {
    #[cfg(windows)]
    win_hittest::notify_update();
}

#[cfg_attr(not(windows), allow(clippy::missing_const_for_fn))]
pub(crate) fn signal_hittest_shutdown() {
    #[cfg(windows)]
    win_hittest::signal_shutdown();
}

#[tauri::command]
fn set_overlay_always_on_top(app: tauri::AppHandle, always_on_top: bool) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        win.set_always_on_top(always_on_top)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn log_frontend_error(level: String, context: String, message: String) {
    const MAX_LEN: usize = 2048;
    let ctx: String = context.chars().take(128).collect();
    let msg: String = message.chars().take(MAX_LEN).collect();
    match level.as_str() {
        "error" => tracing::error!(frontend_context = %ctx, "{msg}"),
        "info" => tracing::info!(frontend_context = %ctx, "{msg}"),
        _ => tracing::warn!(frontend_context = %ctx, "{msg}"),
    }
}

#[tauri::command]
fn quit_app(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    state.shutdown.store(true, Ordering::Relaxed);
    state.shutdown_notify.notify_waiters();
    clipboard::signal_clipboard_shutdown();
    signal_hittest_shutdown();
    state.sidecar.stop();
    commands::radio::stop_radio_daemon_if_running();
    config::AppConfig::flush_pending_saves();
    app.exit(0);
    Ok(())
}

fn main() {
    let log_guard = logging::init_tracing();

    if std::env::var_os("RAYON_NUM_THREADS").is_none() {
        let phys = num_cpus::get_physical();
        let threads = if phys <= 2 { phys.max(1) } else { phys - 1 };
        if rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build_global()
            .is_ok()
        {
            tracing::info!(threads, physical_cores = phys, "Rayon thread pool capped");
        }
    }

    let cfg = match AppConfig::load(None) {
        Ok(c) => c,
        Err(e) => {
            tracing::error!("Fatal config error (refusing fallback): {e}");
            drop(log_guard);
            std::process::exit(1);
        }
    };

    let lexical = match LexicalEngine::new(resolve_dict_db_path(), &resolve_lexicon_fst_path()) {
        Ok(eng) => Arc::new(Mutex::new(eng)),
        Err(e) => {
            tracing::error!("Fatal LexicalEngine initialization error: {e}");
            drop(log_guard);
            std::process::exit(1);
        }
    };

    let clipboard = Arc::new(ClipboardSentinel::new(cfg.clipboard_watch));
    let sidecar = Arc::new(SidecarSupervisor::new(cfg.clone()));
    let tts = Arc::new(tts::TtsSupervisor::new());
    let startup_alert = match sidecar.preflight_check() {
        Ok(_) => None,
        Err(e) => {
            tracing::warn!("Sidecar preflight failed: {e}");
            Some(e.to_string())
        }
    };
    let skins = Arc::new(Mutex::new(SkinManager::new(resolve_skins_dirs())));
    let skins_proto = Arc::clone(&skins);
    let hotkey = cfg.hotkey.clone();
    let accept_hotkey = cfg.accept_hotkey.clone();
    let accept_shortcut = accept_hotkey
        .parse::<tauri_plugin_global_shortcut::Shortcut>()
        .ok();
    let idle_ttl = cfg.llm.idle_unload_seconds;
    let radio_autostart_cfg = if cfg.radio.enabled && cfg.radio.autostart {
        Some(cfg.clone())
    } else {
        None
    };

    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_notify = Arc::new(tokio::sync::Notify::new());
    let worker_handles = Arc::new(Mutex::new(Vec::new()));
    let worker_handles_setup = Arc::clone(&worker_handles);
    let shutdown_notify_setup = Arc::clone(&shutdown_notify);
    let hit_rects = Arc::new(Mutex::new(Vec::new()));
    let is_dragging = Arc::new(Mutex::new(false));
    let panels_hit_rects = Arc::new(Mutex::new(Vec::new()));
    let panels_is_dragging = Arc::new(Mutex::new(false));

    let app_state = AppState {
        shutdown: Arc::clone(&shutdown),
        shutdown_notify: Arc::clone(&shutdown_notify),
        worker_handles: Arc::clone(&worker_handles),
        config: Mutex::new(cfg),
        lexical: lexical.clone(),
        skins,
        clipboard: clipboard.clone(),
        sidecar: sidecar.clone(),
        tts,
        startup_alert: startup_alert.clone(),
        hit_rects: hit_rects.clone(),
        is_dragging: is_dragging.clone(),
        panels_hit_rects: panels_hit_rects.clone(),
        panels_is_dragging: panels_is_dragging.clone(),
    };

    let builder = tauri::Builder::default()
        .register_uri_scheme_protocol("wgs", move |_ctx, request| {
            let raw_path = request.uri().path().trim_start_matches('/');
            let Some((skin_id, entry_path)) = raw_path.split_once('/') else {
                return tauri::http::Response::builder()
                    .status(400)
                    .header("Content-Type", "text/plain; charset=utf-8")
                    .body(b"Invalid wgs:// path; expected /<skin_id>/<entry>".to_vec())
                    .unwrap_or_default();
            };
            let bytes_res = (|| -> Result<Vec<u8>, String> {
                let mut mgr = skins_proto
                    .lock()
                    .map_err(|_| "SkinManager lock poisoned".to_string())?;
                let archive = mgr.open_archive(skin_id).map_err(|e| e.to_string())?;
                archive.read_entry(entry_path).map_err(|e| e.to_string())
            })();
            match bytes_res {
                Ok(bytes) => {
                    let ext = std::path::Path::new(entry_path)
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("");
                    let mime = if ext.eq_ignore_ascii_case("png") {
                        "image/png"
                    } else if ext.eq_ignore_ascii_case("css") {
                        "text/css; charset=utf-8"
                    } else if ext.eq_ignore_ascii_case("json") {
                        "application/json"
                    } else {
                        "application/octet-stream"
                    };
                    tauri::http::Response::builder()
                        .status(200)
                        .header("Content-Type", mime)
                        .header("Cache-Control", "no-store")
                        .header("Access-Control-Allow-Origin", "*")
                        .body(bytes)
                        .unwrap_or_default()
                }
                Err(err) => tauri::http::Response::builder()
                    .status(404)
                    .header("Content-Type", "text/plain; charset=utf-8")
                    .body(err.into_bytes())
                    .unwrap_or_default(),
            }
        })
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        if accept_shortcut.as_ref() == Some(shortcut) {
                            let _ = app.emit("gremlin://quick-accept", ());
                        } else {
                            let _ = app.emit("gremlin://toggle-chat", ());
                        }
                    }
                })
                .build(),
        )
        .manage(app_state)
        .invoke_handler(tauri::generate_handler![
            commands::skin::get_startup_alert,
            commands::skin::get_active_skin,
            commands::skin::list_skins,
            commands::skin::get_skin_preview,
            commands::skin::reload_skin,
            commands::skin::get_mascot_position,
            commands::skin::save_mascot_position,
            commands::skin::get_panel_positions,
            commands::skin::save_panel_position,
            commands::skin::get_theme_color,
            commands::skin::save_theme_color,
            commands::skin::get_state_fps,
            commands::skin::save_state_fps,
            commands::skin::get_skin_scales,
            commands::skin::save_skin_scale,
            commands::mcp::get_allow_web,
            commands::mcp::set_allow_web,
            commands::mcp::get_mcp_overview,
            commands::mcp::save_mcp_settings,
            commands::mcp::add_mcp_server,
            commands::mcp::remove_mcp_server,
            commands::mcp::get_tool_call_logs,
            commands::lexical::get_clipboard_watch,
            commands::lexical::set_clipboard_watch,
            commands::lexical::get_auto_paste,
            commands::lexical::set_auto_paste,
            commands::lexical::get_bubble_auto_hide,
            commands::lexical::save_bubble_auto_hide,
            commands::lexical::inspect_text,
            commands::lexical::accept_fix,
            commands::lexical::add_user_word,
            commands::lexical::set_click_through,
            commands::lexical::update_hit_region,
            commands::lexical::update_panels_hit_region,
            commands::llm::chat_send,
            commands::llm::smart_fix_text,
            commands::llm::sidecar_status,
            commands::llm::get_llm_settings,
            commands::llm::save_llm_settings,
            commands::llm::list_remote_models,
            commands::llm::list_model_profiles,
            commands::llm::select_or_download_model,
            commands::llm::install_llama_backend,
            commands::llm::sidecar_stop,
            commands::llm::set_chat_context,
            commands::llm::clear_chat_history,
            commands::llm::delete_chat_message,
            commands::tts::get_tts_status,
            commands::tts::save_tts_settings,
            commands::tts::tts_warmup,
            commands::tts::tts_speak,
            commands::tts::tts_speak_stream,
            commands::tts::tts_stop,
            commands::bench::bench_run_tts,
            commands::bench::bench_run_llm,
            commands::bench::bench_run_e2e,
            commands::radio::get_radio_settings,
            commands::radio::get_radio_state,
            commands::radio::radio_control,
            commands::radio::save_radio_settings,
            commands::radio::get_external_badges,
            commands::radio::badge_click,
            commands::radio::relaunch_radio_daemon,
            commands::radio::stop_radio_daemon,
            commands::weather::get_weather_settings,
            commands::weather::save_weather_settings,
            commands::weather::lookup_weather_location,
            commands::windows::open_tool_window,
            commands::windows::detach_tool_window_bonds,
            set_overlay_always_on_top,
            log_frontend_error,
            quit_app,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            let tts_dl_handle = app.handle().clone();
            pocket_tts::set_progress_listener(move |prog| {
                let _ = tts_dl_handle.emit("gremlin://tts-download-progress", prog);
            });
            let panels_win = app.get_webview_window("panels");
            if let Some(ref pwin) = panels_win {
                let p_crash_handle = handle.clone();
                let p_crash_shutdown = Arc::clone(&shutdown);
                pwin.on_window_event(move |event| {
                    if matches!(event, tauri::WindowEvent::Destroyed)
                        && !p_crash_shutdown.swap(true, Ordering::SeqCst)
                    {
                        tracing::error!(
                            "Panels WebView window destroyed unexpectedly; shutting down Word Gremlin stack"
                        );
                        if let Some(st) = p_crash_handle.try_state::<AppState>() {
                            st.shutdown_notify.notify_waiters();
                            st.sidecar.stop();
                        }
                        clipboard::signal_clipboard_shutdown();
                        signal_hittest_shutdown();
                        commands::radio::stop_radio_daemon_if_running();
                        config::AppConfig::flush_pending_saves();
                        p_crash_handle.exit(1);
                    }
                });
                let _ = pwin.set_shadow(false);
                let _ = pwin.set_ignore_cursor_events(true);
                if let Some((vx, vy, vw, vh)) = virtual_screen_bounds() {
                    let _ = pwin.set_position(tauri::Position::Physical(
                        tauri::PhysicalPosition::new(vx, vy),
                    ));
                    let _ = pwin.set_size(tauri::Size::Physical(tauri::PhysicalSize::new(vw, vh)));
                } else if let Ok(Some(monitor)) = pwin
                    .current_monitor()
                    .or_else(|_| pwin.primary_monitor())
                {
                    let _ = pwin.set_position(*monitor.position());
                    let _ = pwin.set_size(*monitor.size());
                }
            }

            if let Some(main_win) = app.get_webview_window("main") {
                let crash_handle = handle.clone();
                let crash_shutdown = Arc::clone(&shutdown);
                main_win.on_window_event(move |event| {
                    if matches!(event, tauri::WindowEvent::Destroyed)
                        && !crash_shutdown.swap(true, Ordering::SeqCst)
                    {
                        tracing::error!(
                            "Main WebView window destroyed unexpectedly; shutting down Word Gremlin stack"
                        );
                        if let Some(st) = crash_handle.try_state::<AppState>() {
                            st.shutdown_notify.notify_waiters();
                            st.sidecar.stop();
                        }
                        clipboard::signal_clipboard_shutdown();
                        signal_hittest_shutdown();
                        commands::radio::stop_radio_daemon_if_running();
                        config::AppConfig::flush_pending_saves();
                        crash_handle.exit(1);
                    }
                });
                let _ = main_win.set_shadow(false);
                let _ = main_win.set_ignore_cursor_events(true);
                if let Some((vx, vy, vw, vh)) = virtual_screen_bounds() {
                    let _ = main_win.set_position(tauri::Position::Physical(
                        tauri::PhysicalPosition::new(vx, vy),
                    ));
                    let _ =
                        main_win.set_size(tauri::Size::Physical(tauri::PhysicalSize::new(vw, vh)));
                } else if let Ok(Some(monitor)) = main_win
                    .current_monitor()
                    .or_else(|_| main_win.primary_monitor())
                {
                    let _ = main_win.set_position(*monitor.position());
                    let _ = main_win.set_size(*monitor.size());
                }
                let rects_ref = hit_rects.clone();
                let drag_ref = is_dragging.clone();
                let p_rects_ref = panels_hit_rects.clone();
                let p_drag_ref = panels_is_dragging.clone();
                let p_win_loop = panels_win;
                let hittest_shutdown = Arc::clone(&shutdown);
                if let Err(err) = std::thread::Builder::new()
                    .name("gremlin-hittest".to_string())
                    .spawn(move || {
                        #[cfg(windows)]
                        {
                            win_hittest::run_loop(
                                main_win,
                                rects_ref,
                                drag_ref,
                                p_win_loop,
                                p_rects_ref,
                                p_drag_ref,
                                hittest_shutdown,
                            );
                        }
                        #[cfg(not(windows))]
                        {
                            let mut last_ignore: Option<bool> = None;
                            let mut last_panels_ignore: Option<bool> = None;
                            while !hittest_shutdown.load(Ordering::Relaxed) {
                                std::thread::sleep(Duration::from_millis(40));
                                if hittest_shutdown.load(Ordering::Relaxed) {
                                    break;
                                }
                                let should_ignore =
                                    compute_should_ignore(&main_win, &rects_ref, &drag_ref);
                                if last_ignore != Some(should_ignore) {
                                    last_ignore = Some(should_ignore);
                                    let _ = main_win.set_ignore_cursor_events(should_ignore);
                                }
                                if let Some(ref pwin) = p_win_loop {
                                    let p_ignore =
                                        compute_should_ignore(pwin, &p_rects_ref, &p_drag_ref);
                                    if last_panels_ignore != Some(p_ignore) {
                                        last_panels_ignore = Some(p_ignore);
                                        let _ = pwin.set_ignore_cursor_events(p_ignore);
                                    }
                                }
                            }
                        }
                    })
                {
                    tracing::warn!(error = %err, "Failed to spawn hittest thread");
                }
            }
            if let Some(ref alert) = startup_alert {
                let _ = handle.emit("gremlin://startup-alert", alert.clone());
            }
            if let Err(e) = handle.global_shortcut().register(hotkey.as_str()) {
                let msg = format!("Could not register global shortcut '{hotkey}': {e}");
                tracing::warn!("{msg}");
                let _ = handle.emit("gremlin://startup-alert", msg);
            }
            if !accept_hotkey.trim().is_empty() {
                if let Err(e) = handle.global_shortcut().register(accept_hotkey.as_str()) {
                    let msg = format!("Could not register accept shortcut '{accept_hotkey}': {e}");
                    tracing::warn!("{msg}");
                    let _ = handle.emit("gremlin://startup-alert", msg);
                }
            }

            let toggle_chat_item =
                MenuItemBuilder::with_id("toggle_chat", "Toggle Chat / HUD").build(app)?;
            let toggle_hide_item =
                MenuItemBuilder::with_id("toggle_hide", "Hide / Show Mascot").build(app)?;
            let open_settings_item =
                MenuItemBuilder::with_id("open_settings", "Open Settings & Speeds").build(app)?;
            let toggle_clip_item =
                MenuItemBuilder::with_id("toggle_clipboard", "Toggle Clipboard Inspector")
                    .build(app)?;
            let unload_llm_item =
                MenuItemBuilder::with_id("unload_llm", "Unload LLM Sidecar").build(app)?;
            let quit_item = MenuItemBuilder::with_id("quit", "Quit Word Gremlin").build(app)?;
            let tray_menu = MenuBuilder::new(app)
                .items(&[
                    &toggle_chat_item,
                    &toggle_hide_item,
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
                        if let Some(w) = app_handle.get_webview_window("panels") {
                            let _ = w.unminimize();
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                        let _ = app_handle.emit("gremlin://toggle-chat", ());
                    }
                    "toggle_hide" => {
                        let _ = app_handle.emit("gremlin://toggle-hide", ());
                    }
                    "open_settings" => {
                        if let Some(w) = app_handle.get_webview_window("panels") {
                            let _ = w.unminimize();
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                        let _ = app_handle.emit("gremlin://open-settings", ());
                    }
                    "toggle_clipboard" => {
                        if let Some(st) = app_handle.try_state::<AppState>() {
                            if let Ok(mut cfg) = st.config.lock() {
                                cfg.clipboard_watch = !cfg.clipboard_watch;
                                st.clipboard.set_enabled(cfg.clipboard_watch);
                                if let Err(err) = cfg.save() {
                                    tracing::warn!(error = %err, "Failed to save config after toggling clipboard watch");
                                }
                                let _ = app_handle
                                    .emit("gremlin://clipboard-watch-changed", cfg.clipboard_watch);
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
                            st.shutdown.store(true, Ordering::Relaxed);
                            st.shutdown_notify.notify_waiters();
                            st.sidecar.stop();
                        }
                        clipboard::signal_clipboard_shutdown();
                        signal_hittest_shutdown();
                        commands::radio::stop_radio_daemon_if_running();
                        config::AppConfig::flush_pending_saves();
                        app_handle.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        ..
                    } = event
                    {
                        let app_handle = tray.app_handle();
                        if let Some(w) = app_handle.get_webview_window("main") {
                            let _ = w.unminimize();
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                        let _ = app_handle.emit("gremlin://toggle-chat", ());
                    }
                });

            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            let _ = tray_builder.build(app)?;
            let badges_dir = config::resolve_data_dir().join("badges");
            let _ = std::fs::create_dir_all(&badges_dir);
            badges::spawn_badge_watcher(handle.clone(), badges_dir, Arc::clone(&shutdown));
            commands::weather::spawn_weather_refresh_loop(
                handle.clone(),
                Arc::clone(&shutdown),
                Arc::clone(&shutdown_notify_setup),
            );
            if let Some(radio_cfg) = radio_autostart_cfg {
                if let Ok(handle) = std::thread::Builder::new()
                    .name("gremlin-radio-autostart".to_string())
                    .spawn(move || {
                        if let Err(e) = commands::radio::spawn_radio_daemon_if_ready(&radio_cfg) {
                            tracing::info!("Radio autostart skipped: {e}");
                        }
                    })
                {
                    track_worker_handle(&worker_handles_setup, handle);
                }
            }
            spawn_clipboard_watcher(handle, clipboard, lexical, Arc::clone(&shutdown));
            spawn_idle_reaper(
                sidecar.clone(),
                idle_ttl,
                Arc::clone(&shutdown),
                shutdown_notify_setup,
            );
            Ok(())
        });

    let app = match builder.build(tauri::generate_context!()) {
        Ok(a) => a,
        Err(e) => {
            tracing::error!("Failed to build Tauri application: {e}");
            drop(log_guard);
            std::process::exit(1);
        }
    };

    app.run(|app_handle, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            if let Some(state) = app_handle.try_state::<AppState>() {
                state.shutdown.store(true, Ordering::Relaxed);
                state.shutdown_notify.notify_waiters();
                state.sidecar.stop();
                clipboard::signal_clipboard_shutdown();
                signal_hittest_shutdown();
                commands::radio::stop_radio_daemon_if_running();
                config::AppConfig::flush_pending_saves();
                join_worker_handles(&state.worker_handles);
            } else {
                clipboard::signal_clipboard_shutdown();
                signal_hittest_shutdown();
                commands::radio::stop_radio_daemon_if_running();
                config::AppConfig::flush_pending_saves();
            }
        }
    });
    drop(log_guard);
    std::process::exit(0);
}
