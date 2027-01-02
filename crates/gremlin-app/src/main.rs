/*
######################################################
||                                                  ||
||  File:       main.rs                             ||
||  Abstract:   Tauri app bootstrap & tray.         ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Word Gremlin Tauri desktop overlay bootstrap, system tray, and IPC command registration.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clipboard::{ClipboardSentinel, spawn_clipboard_watcher};
use config::{AppConfig, resolve_dict_db_path, resolve_lexicon_fst_path, resolve_skins_dirs};
use lexical::LexicalEngine;
use serde::{Deserialize, Serialize};
use sidecar::{SidecarSupervisor, run_idle_reaper};
use skins::SkinManager;
use tauri::{
    Emitter, Manager, State,
    menu::{CheckMenuItem, CheckMenuItemBuilder, MenuBuilder, MenuItemBuilder, PredefinedMenuItem},
    tray::{MouseButton, TrayIconBuilder, TrayIconEvent},
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use word_gremlin::{config, lexical, part_file, proofread};

mod badges;
mod clipboard;
mod commands;
mod expressive_tts;
mod job_object;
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
    let x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    // SAFETY: GetSystemMetrics takes integer constants and returns screen metrics.
    let y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    // SAFETY: GetSystemMetrics takes integer constants and returns screen metrics.
    let w = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    // SAFETY: GetSystemMetrics takes integer constants and returns screen metrics.
    let h = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    if w > 0 && h > 0 {
        Some((x, y, w as u32, h as u32))
    } else {
        None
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

const DEFAULT_BUBBLE_AUTO_HIDE_SECONDS: u32 = 8;

pub(crate) struct TrayMenuHandles {
    clipboard_watch: CheckMenuItem<tauri::Wry>,
    hotkeys: CheckMenuItem<tauri::Wry>,
    auto_paste: CheckMenuItem<tauri::Wry>,
    auto_hide: CheckMenuItem<tauri::Wry>,
    last_auto_hide_seconds: u32,
}

/// Shared application state managed by Tauri.
///
/// # Lock Ordering
///
/// When multiple locks must be held or acquired sequentially in a command handler,
/// acquire and release them in canonical order: `config` -> `skins` -> `tts`
/// (preferring short scoped blocks over nested locks). Never acquire `config`
/// while holding `skins`, `tts`, or `tray_menu`.
pub(crate) struct AppState {
    pub shutdown: Arc<AtomicBool>,
    pub shutdown_notify: Arc<tokio::sync::Notify>,
    pub worker_handles: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>,
    pub async_handles: Arc<Mutex<Vec<tauri::async_runtime::JoinHandle<()>>>>,
    pub config: Mutex<AppConfig>,
    pub lexical: Arc<Mutex<LexicalEngine>>,
    pub skins: Arc<Mutex<SkinManager>>,
    pub clipboard: Arc<ClipboardSentinel>,
    pub sidecar: Arc<SidecarSupervisor>,
    pub tts: Arc<tts::TtsSupervisor>,
    pub proofread: Arc<Mutex<proofread::ProofreadSessionState>>,
    pub proofread_launch_payload: Mutex<Option<commands::proofread::ProofreadLaunchPayload>>,
    pub startup_alert: Option<String>,
    pub hit_rects: Arc<Mutex<Vec<HitRect>>>,
    pub is_dragging: Arc<Mutex<bool>>,
    pub panels_hit_rects: Arc<Mutex<Vec<HitRect>>>,
    pub panels_is_dragging: Arc<Mutex<bool>>,
    pub tray_menu: Mutex<Option<TrayMenuHandles>>,
}

impl AppState {
    pub fn sync_tray_clipboard_watch(&self, enabled: bool) {
        if let Ok(guard) = self.tray_menu.lock()
            && let Some(ref tray) = *guard
        {
            let _ = tray.clipboard_watch.set_checked(enabled);
        }
    }

    pub fn sync_tray_hotkeys(&self, enabled: bool) {
        if let Ok(guard) = self.tray_menu.lock()
            && let Some(ref tray) = *guard
        {
            let _ = tray.hotkeys.set_checked(enabled);
        }
    }

    pub fn sync_tray_auto_paste(&self, enabled: bool) {
        if let Ok(guard) = self.tray_menu.lock()
            && let Some(ref tray) = *guard
        {
            let _ = tray.auto_paste.set_checked(enabled);
        }
    }

    pub fn sync_tray_auto_hide(&self, seconds: u32) {
        if let Ok(mut guard) = self.tray_menu.lock()
            && let Some(ref mut tray) = *guard
        {
            if seconds > 0 {
                tray.last_auto_hide_seconds = seconds;
            }
            let _ = tray.auto_hide.set_checked(seconds > 0);
        }
    }
}

fn configure_overlay_window(
    win: &tauri::WebviewWindow,
    handle: &tauri::AppHandle,
    shutdown: &Arc<AtomicBool>,
    label: &'static str,
) {
    let crash_handle = handle.clone();
    let crash_shutdown = Arc::clone(shutdown);
    win.on_window_event(move |event| {
        if !matches!(event, tauri::WindowEvent::Destroyed)
            || crash_shutdown.swap(true, Ordering::SeqCst)
        {
            return;
        }
        tracing::error!(
            "{label} WebView window destroyed unexpectedly; shutting down Word Gremlin stack"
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
    });
    let _ = win.set_shadow(false);
    let _ = win.set_ignore_cursor_events(true);
    if let Some((vx, vy, vw, vh)) = virtual_screen_bounds() {
        let _ = win.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(
            vx, vy,
        )));
        let _ = win.set_size(tauri::Size::Physical(tauri::PhysicalSize::new(vw, vh)));
    } else if let Ok(Some(monitor)) = win.current_monitor().or_else(|_| win.primary_monitor()) {
        let _ = win.set_position(*monitor.position());
        let _ = win.set_size(*monitor.size());
    }
}

#[cfg(not(windows))]
struct HitTestTarget<'a> {
    win: &'a tauri::WebviewWindow,
    rects: &'a Arc<Mutex<Vec<HitRect>>>,
    dragging: &'a Arc<Mutex<bool>>,
    last_ignore: Option<bool>,
}

#[cfg(not(windows))]
impl HitTestTarget<'_> {
    fn sync_ignore(&mut self) {
        let should_ignore = compute_should_ignore(self.win, self.rects, self.dragging);
        if self.last_ignore != Some(should_ignore) {
            self.last_ignore = Some(should_ignore);
            let _ = self.win.set_ignore_cursor_events(should_ignore);
        }
    }
}

#[cfg(not(windows))]
fn run_polling_hittest_loop(
    main_target: &mut HitTestTarget<'_>,
    panels_target: Option<&mut HitTestTarget<'_>>,
    shutdown: &AtomicBool,
) {
    let mut panels = panels_target;
    while !shutdown.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(40));
        if shutdown.load(Ordering::Relaxed) {
            break;
        }
        main_target.sync_ignore();
        if let Some(ref mut target) = panels {
            target.sync_ignore();
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Hit-test worker bundles main and panels window handles and shared hit-test state"
)]
fn spawn_hittest_worker(
    main_win: tauri::WebviewWindow,
    rects_ref: Arc<Mutex<Vec<HitRect>>>,
    drag_ref: Arc<Mutex<bool>>,
    p_win_loop: Option<tauri::WebviewWindow>,
    p_rects_ref: Arc<Mutex<Vec<HitRect>>>,
    p_drag_ref: Arc<Mutex<bool>>,
    hittest_shutdown: Arc<AtomicBool>,
) {
    let result = std::thread::Builder::new()
        .name("gremlin-hittest".to_string())
        .spawn(move || {
            #[cfg(windows)]
            win_hittest::run_loop(
                main_win,
                rects_ref,
                drag_ref,
                p_win_loop,
                p_rects_ref,
                p_drag_ref,
                hittest_shutdown,
            );
            #[cfg(not(windows))]
            {
                let mut main_target = HitTestTarget {
                    win: &main_win,
                    rects: &rects_ref,
                    dragging: &drag_ref,
                    last_ignore: None,
                };
                let mut panels_target = p_win_loop.as_ref().map(|win| HitTestTarget {
                    win,
                    rects: &p_rects_ref,
                    dragging: &p_drag_ref,
                    last_ignore: None,
                });
                run_polling_hittest_loop(
                    &mut main_target,
                    panels_target.as_mut(),
                    &hittest_shutdown,
                );
            }
        });
    if let Err(err) = result {
        tracing::warn!(error = %err, "Failed to spawn hittest thread");
    }
}

fn focus_and_emit(app_handle: &tauri::AppHandle, window_label: &str, event: &str) {
    if let Some(w) = app_handle.get_webview_window(window_label) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
    let _ = app_handle.emit(event, ());
}

fn handle_tray_menu_event(app_handle: &tauri::AppHandle, id: &str) {
    match id {
        "toggle_chat" => focus_and_emit(app_handle, "panels", "gremlin://toggle-chat"),
        "open_proofread" => commands::proofread::spawn_proofread_window(app_handle.clone(), None),
        "open_settings" => focus_and_emit(app_handle, "panels", "gremlin://open-settings"),
        "toggle_hide" => {
            let _ = app_handle.emit("gremlin://toggle-hide", ());
        }
        "toggle_clipboard" => toggle_clipboard_watch(app_handle),
        "toggle_hotkeys" => toggle_global_hotkeys(app_handle),
        "toggle_auto_paste" => toggle_auto_paste(app_handle),
        "toggle_auto_hide" => toggle_bubble_auto_hide(app_handle),
        "unload_llm" => {
            if let Some(st) = app_handle.try_state::<AppState>() {
                st.sidecar.stop();
            }
        }
        "open_about" => focus_and_emit(app_handle, "panels", "gremlin://open-about"),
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
    }
}

fn toggle_clipboard_watch(app_handle: &tauri::AppHandle) {
    let Some(st) = app_handle.try_state::<AppState>() else {
        return;
    };
    let enabled = {
        let Ok(mut cfg) = st.config.lock() else {
            return;
        };
        cfg.clipboard_watch = !cfg.clipboard_watch;
        st.clipboard.set_enabled(cfg.clipboard_watch);
        if let Err(err) = cfg.save() {
            tracing::warn!(error = %err, "Failed to save config after toggling clipboard watch");
        }
        cfg.clipboard_watch
    };
    st.sync_tray_clipboard_watch(enabled);
    let _ = app_handle.emit("gremlin://clipboard-watch-changed", enabled);
}

fn toggle_global_hotkeys(app_handle: &tauri::AppHandle) {
    let Some(st) = app_handle.try_state::<AppState>() else {
        return;
    };
    let (enabled, hotkey, accept_hotkey, proofread_hotkey) = {
        let Ok(mut cfg) = st.config.lock() else {
            return;
        };
        cfg.hotkeys_enabled = !cfg.hotkeys_enabled;
        if let Err(err) = cfg.save() {
            tracing::warn!(error = %err, "Failed to save config after toggling global hotkeys");
        }
        let proofread_hk = if cfg.proofread.enabled {
            cfg.proofread.hotkey.clone()
        } else {
            String::new()
        };
        (
            cfg.hotkeys_enabled,
            cfg.hotkey.clone(),
            cfg.accept_hotkey.clone(),
            proofread_hk,
        )
    };
    if enabled {
        register_app_shortcuts(app_handle, &hotkey, &accept_hotkey, &proofread_hotkey);
    } else {
        unregister_app_shortcuts(app_handle);
    }
    st.sync_tray_hotkeys(enabled);
}

fn toggle_auto_paste(app_handle: &tauri::AppHandle) {
    let Some(st) = app_handle.try_state::<AppState>() else {
        return;
    };
    let enabled = {
        let Ok(mut cfg) = st.config.lock() else {
            return;
        };
        cfg.auto_paste_on_accept = !cfg.auto_paste_on_accept;
        if let Err(err) = cfg.save() {
            tracing::warn!(error = %err, "Failed to save config after toggling auto-paste");
        }
        cfg.auto_paste_on_accept
    };
    st.sync_tray_auto_paste(enabled);
    let _ = app_handle.emit("gremlin://auto-paste-changed", enabled);
}

fn toggle_bubble_auto_hide(app_handle: &tauri::AppHandle) {
    let Some(st) = app_handle.try_state::<AppState>() else {
        return;
    };
    let fallback = st
        .tray_menu
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|t| t.last_auto_hide_seconds))
        .filter(|&secs| secs > 0)
        .unwrap_or(DEFAULT_BUBBLE_AUTO_HIDE_SECONDS);
    let next_seconds = {
        let Ok(mut cfg) = st.config.lock() else {
            return;
        };
        let updated = if cfg.bubble_auto_hide_seconds > 0 {
            0
        } else {
            fallback
        };
        cfg.bubble_auto_hide_seconds = updated;
        if let Err(err) = cfg.save() {
            tracing::warn!(error = %err, "Failed to save config after toggling bubble auto-hide");
        }
        updated
    };
    st.sync_tray_auto_hide(next_seconds);
    let _ = app_handle.emit("gremlin://bubble-auto-hide-changed", next_seconds);
}

fn spawn_radio_autostart(
    worker_handles: &Mutex<Vec<std::thread::JoinHandle<()>>>,
    radio_cfg: config::AppConfig,
) {
    let spawned = std::thread::Builder::new()
        .name("gremlin-radio-autostart".to_string())
        .spawn(move || {
            if let Err(e) = commands::radio::spawn_radio_daemon_if_ready(&radio_cfg) {
                tracing::info!("Radio autostart skipped: {e}");
            }
        });
    if let Ok(handle) = spawned {
        track_worker_handle(worker_handles, handle);
    }
}

fn spawn_wgb_startup_poll(
    app_handle: tauri::AppHandle,
    worker_handles: &Mutex<Vec<std::thread::JoinHandle<()>>>,
) {
    let spawned = std::thread::Builder::new()
        .name("gremlin-wgb-poll".to_string())
        .spawn(move || {
            let registry_path = commands::proofread::wgb_registry_path();
            let current_pid = std::process::id();
            let Ok(orphans) =
                proofread::poll_orphans_on_startup(&registry_path, &|pid| pid == current_pid)
            else {
                return;
            };
            if orphans.is_empty() {
                return;
            }
            let payload = commands::proofread::ProofreadLaunchPayload {
                source: "crash_recovery".to_string(),
                text: None,
                file_path: None,
                orphans,
            };
            let _ = commands::proofread::open_proofread_window_internal(&app_handle, Some(payload));
        });
    if let Ok(worker) = spawned {
        track_worker_handle(worker_handles, worker);
    }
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

fn spawn_background_supervisor(
    app_handle: tauri::AppHandle,
    sidecar: Arc<SidecarSupervisor>,
    idle_ttl: config::IdleSeconds,
    shutdown: Arc<AtomicBool>,
    shutdown_notify: Arc<tokio::sync::Notify>,
) -> tauri::async_runtime::JoinHandle<()> {
    tauri::async_runtime::spawn(async move {
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(commands::weather::run_weather_refresh_loop(
            app_handle,
            Arc::clone(&shutdown),
            Arc::clone(&shutdown_notify),
        ));
        tasks.spawn(run_idle_reaper(
            sidecar,
            idle_ttl,
            Arc::clone(&shutdown),
            Arc::clone(&shutdown_notify),
        ));
        loop {
            tokio::select! {
                next = tasks.join_next() => match next {
                    Some(Err(err)) if err.is_panic() => {
                        tracing::error!(error = %err, "Background async task panicked");
                    }
                    Some(Ok(()) | Err(_)) => {}
                    None => break,
                },
                () = shutdown_notify.notified() => {
                    tasks.abort_all();
                    break;
                }
            }
        }
    })
}

fn abort_async_handles(handles: &Mutex<Vec<tauri::async_runtime::JoinHandle<()>>>) {
    if let Ok(mut guard) = handles.lock() {
        for handle in guard.drain(..) {
            handle.abort();
        }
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
        GetModuleHandleW, INFINITE, MSG, PostThreadMessageW, SetEvent, SetWindowsHookExW,
        UnhookWindowsHookEx, WH_MOUSE_LL, WM_QUIT, WaitForSingleObject,
    };
    use crate::{HitRect, compute_should_ignore};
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

    fn spawn_mouse_hook_thread(
        shutdown: Arc<AtomicBool>,
    ) -> std::io::Result<std::thread::JoinHandle<()>> {
        std::thread::Builder::new()
            .name("gremlin-mouse-hook".to_string())
            .spawn(move || {
                #[expect(
                    clippy::multiple_unsafe_ops_per_block,
                    reason = "Sequential Win32 WH_MOUSE_LL hook install, message pump, and teardown"
                )]
                // SAFETY: Runs WH_MOUSE_LL on a dedicated thread and unhooks before exiting.
                unsafe {
                    let tid = GetCurrentThreadId();
                    HOOK_THREAD_ID.store(tid, Ordering::Release);
                    let h_mod = GetModuleHandleW(std::ptr::null());
                    let hook = SetWindowsHookExW(WH_MOUSE_LL, mouse_hook_proc, h_mod, 0);
                    if hook == 0 {
                        tracing::warn!("SetWindowsHookExW(WH_MOUSE_LL) failed; hittest inactive");
                        HOOK_THREAD_ID.store(0, Ordering::Release);
                        return;
                    }
                    if shutdown.load(Ordering::Relaxed) {
                        let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
                    }
                    let mut msg = std::mem::zeroed::<MSG>();
                    while GetMessageW(&raw mut msg, 0, 0, 0) > 0 {
                        if shutdown.load(Ordering::Relaxed) {
                            break;
                        }
                    }
                    let _ = UnhookWindowsHookEx(hook);
                    HOOK_THREAD_ID.store(0, Ordering::Release);
                }
            })
    }

    fn sync_ignore_state(
        win: &tauri::WebviewWindow,
        rects_ref: &Arc<Mutex<Vec<HitRect>>>,
        drag_ref: &Arc<Mutex<bool>>,
        last_ignore: &mut Option<bool>,
    ) {
        let should_ignore = compute_should_ignore(win, rects_ref, drag_ref);
        if *last_ignore != Some(should_ignore) {
            *last_ignore = Some(should_ignore);
            let _ = win.set_ignore_cursor_events(should_ignore);
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Windows mouse-hook loop bundles main/panels windows and shared hit-test state"
    )]
    pub fn run_loop(
        main_win: tauri::WebviewWindow,
        rects_ref: Arc<Mutex<Vec<HitRect>>>,
        drag_ref: Arc<Mutex<bool>>,
        panels_win: Option<tauri::WebviewWindow>,
        panels_rects_ref: Arc<Mutex<Vec<HitRect>>>,
        panels_drag_ref: Arc<Mutex<bool>>,
        shutdown: Arc<AtomicBool>,
    ) {
        #[expect(
            clippy::multiple_unsafe_ops_per_block,
            reason = "Sequential Win32 auto-reset event wait and shutdown teardown"
        )]
        // SAFETY: Creates a Win32 auto-reset event (cleared before CloseHandle) and pumps
        // WH_MOUSE_LL on a dedicated non-blocking thread so hit-testing never stalls mouse input.
        unsafe {
            let ev = CreateEventW(std::ptr::null(), 0, 1, std::ptr::null());
            if ev == 0 {
                tracing::warn!("CreateEventW failed; hittest inactive");
                return;
            }
            HITTEST_EVENT.store(ev, Ordering::Release);

            let hook_thread = spawn_mouse_hook_thread(Arc::clone(&shutdown));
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
                sync_ignore_state(&main_win, &rects_ref, &drag_ref, &mut last_ignore);
                if let Some(ref pwin) = panels_win {
                    sync_ignore_state(
                        pwin,
                        &panels_rects_ref,
                        &panels_drag_ref,
                        &mut last_panels_ignore,
                    );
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
async fn quit_app(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    state.shutdown.store(true, Ordering::Relaxed);
    state.shutdown_notify.notify_waiters();
    clipboard::signal_clipboard_shutdown();
    signal_hittest_shutdown();
    if let Ok(mut handles) = state.async_handles.lock() {
        for handle in handles.drain(..) {
            handle.abort();
        }
    }
    let _ = commands::proofread::proofread_close_session(state.clone());
    state.sidecar.stop();
    commands::radio::stop_radio_daemon_if_running();
    config::AppConfig::flush_pending_saves();
    for (_, win) in app.webview_windows() {
        let _ = win.destroy();
    }
    app.exit(0);
    // Watchdog ensures a wedged WebView2 window can never strand the process.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(1200));
        std::process::exit(0);
    });
    Ok(())
}

fn cap_rayon_thread_pool() {
    if std::env::var_os("RAYON_NUM_THREADS").is_some() {
        return;
    }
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

fn handle_wgs_protocol_request(
    skins: &Mutex<SkinManager>,
    request: &tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    let raw_path = request.uri().path().trim_start_matches('/');
    let Some((skin_id, entry_path)) = raw_path.split_once('/') else {
        return tauri::http::Response::builder()
            .status(400)
            .header("Content-Type", "text/plain; charset=utf-8")
            .body(b"Invalid wgs:// path; expected /<skin_id>/<entry>".to_vec())
            .unwrap_or_default();
    };
    let bytes_res = (|| -> Result<Vec<u8>, String> {
        let mut mgr = skins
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
}

fn register_app_shortcuts(
    handle: &tauri::AppHandle,
    hotkey: &str,
    accept_hotkey: &str,
    proofread_hotkey: &str,
) {
    for (label, shortcut) in [
        ("global", hotkey),
        ("accept", accept_hotkey),
        ("proofread", proofread_hotkey),
    ] {
        if shortcut.trim().is_empty() {
            continue;
        }
        if let Err(e) = handle.global_shortcut().register(shortcut) {
            let msg = format!("Could not register {label} shortcut '{shortcut}': {e}");
            tracing::warn!("{msg}");
            let _ = handle.emit("gremlin://startup-alert", msg);
        }
    }
}

fn unregister_app_shortcuts(handle: &tauri::AppHandle) {
    if let Err(err) = handle.global_shortcut().unregister_all() {
        tracing::warn!(error = %err, "Failed to unregister global shortcuts");
    }
}

pub(crate) fn sync_app_shortcuts(handle: &tauri::AppHandle) {
    let Some(st) = handle.try_state::<AppState>() else {
        return;
    };
    let (enabled, hotkey, accept_hotkey, proofread_hotkey) = {
        let Ok(cfg) = st.config.lock() else {
            return;
        };
        let proofread_hk = if cfg.proofread.enabled {
            cfg.proofread.hotkey.clone()
        } else {
            String::new()
        };
        (
            cfg.hotkeys_enabled,
            cfg.hotkey.clone(),
            cfg.accept_hotkey.clone(),
            proofread_hk,
        )
    };
    unregister_app_shortcuts(handle);
    if enabled {
        register_app_shortcuts(handle, &hotkey, &accept_hotkey, &proofread_hotkey);
    }
}

fn handle_global_shortcut_pressed(
    app: &tauri::AppHandle,
    shortcut: &tauri_plugin_global_shortcut::Shortcut,
    accept_shortcut: Option<&tauri_plugin_global_shortcut::Shortcut>,
) {
    if accept_shortcut == Some(shortcut) {
        let _ = app.emit("gremlin://quick-accept", ());
        return;
    }
    if let Some(st) = app.try_state::<AppState>()
        && let Ok(cfg) = st.config.lock()
        && let Ok(pr_sc) = cfg
            .proofread
            .hotkey
            .parse::<tauri_plugin_global_shortcut::Shortcut>()
        && pr_sc == *shortcut
    {
        if cfg.proofread.enabled {
            let _ = app.emit("gremlin://toggle-proofread", ());
        }
        return;
    }
    let _ = app.emit("gremlin://toggle-chat", ());
}

fn tray_initial_flags(app: &tauri::App) -> (bool, bool, bool, u32) {
    app.try_state::<AppState>()
        .and_then(|st| {
            st.config.lock().ok().map(|c| {
                (
                    c.clipboard_watch,
                    c.hotkeys_enabled,
                    c.auto_paste_on_accept,
                    c.bubble_auto_hide_seconds,
                )
            })
        })
        .unwrap_or((true, true, false, 0))
}

fn build_system_tray(app: &tauri::App) -> tauri::Result<()> {
    let (clip_on, hotkeys_on, paste_on, hide_secs) = tray_initial_flags(app);

    let toggle_chat_item =
        MenuItemBuilder::with_id("toggle_chat", "Show / Hide Chat").build(app)?;
    let open_proofread_item =
        MenuItemBuilder::with_id("open_proofread", "Open Proofread Studio").build(app)?;
    let open_settings_item =
        MenuItemBuilder::with_id("open_settings", "Open Settings").build(app)?;
    let toggle_hide_item =
        MenuItemBuilder::with_id("toggle_hide", "Hide / Show Minion").build(app)?;
    let sep_views = PredefinedMenuItem::separator(app)?;
    let toggle_clip_item =
        CheckMenuItemBuilder::with_id("toggle_clipboard", "Clipboard Inspection")
            .checked(clip_on)
            .build(app)?;
    let toggle_hotkeys_item = CheckMenuItemBuilder::with_id("toggle_hotkeys", "Global Hotkeys")
        .checked(hotkeys_on)
        .build(app)?;
    let toggle_paste_item =
        CheckMenuItemBuilder::with_id("toggle_auto_paste", "Auto-Paste on Accept")
            .checked(paste_on)
            .build(app)?;
    let toggle_auto_hide_item =
        CheckMenuItemBuilder::with_id("toggle_auto_hide", "Auto-Hide Diff Bubble")
            .checked(hide_secs > 0)
            .build(app)?;
    let sep_toggles = PredefinedMenuItem::separator(app)?;
    let unload_llm_item =
        MenuItemBuilder::with_id("unload_llm", "Unload LLM Sidecar").build(app)?;
    let about_item = MenuItemBuilder::with_id(
        "open_about",
        format!("About v{}", env!("CARGO_PKG_VERSION")),
    )
    .build(app)?;
    let quit_item = MenuItemBuilder::with_id("quit", "Quit Word Gremlin").build(app)?;

    let tray_menu = MenuBuilder::new(app)
        .items(&[
            &toggle_chat_item,
            &open_proofread_item,
            &open_settings_item,
            &toggle_hide_item,
            &sep_views,
            &toggle_clip_item,
            &toggle_hotkeys_item,
            &toggle_paste_item,
            &toggle_auto_hide_item,
            &sep_toggles,
            &unload_llm_item,
            &about_item,
            &quit_item,
        ])
        .build()?;

    if let Some(st) = app.try_state::<AppState>()
        && let Ok(mut slot) = st.tray_menu.lock()
    {
        *slot = Some(TrayMenuHandles {
            clipboard_watch: toggle_clip_item,
            hotkeys: toggle_hotkeys_item,
            auto_paste: toggle_paste_item,
            auto_hide: toggle_auto_hide_item,
            last_auto_hide_seconds: if hide_secs > 0 {
                hide_secs
            } else {
                DEFAULT_BUBBLE_AUTO_HIDE_SECONDS
            },
        });
    }

    let mut tray_builder = TrayIconBuilder::new()
        .menu(&tray_menu)
        .tooltip("Word Gremlin")
        .on_menu_event(|app_handle, event| {
            handle_tray_menu_event(app_handle, event.id().as_ref());
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    ..
                }
            ) {
                focus_and_emit(tray.app_handle(), "panels", "gremlin://toggle-chat");
            }
        });

    if let Some(icon) = app.default_window_icon() {
        tray_builder = tray_builder.icon(icon.clone());
    }
    let _ = tray_builder.build(app)?;
    Ok(())
}

fn handle_app_exit(app_handle: &tauri::AppHandle) {
    if let Some(state) = app_handle.try_state::<AppState>() {
        state.shutdown.store(true, Ordering::Relaxed);
        state.shutdown_notify.notify_waiters();
        abort_async_handles(&state.async_handles);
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

struct RuntimeSetup {
    clipboard: Arc<ClipboardSentinel>,
    lexical: Arc<Mutex<LexicalEngine>>,
    sidecar: Arc<SidecarSupervisor>,
    shutdown: Arc<AtomicBool>,
    shutdown_notify: Arc<tokio::sync::Notify>,
    worker_handles: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>,
    async_handles: Arc<Mutex<Vec<tauri::async_runtime::JoinHandle<()>>>>,
    hit_rects: Arc<Mutex<Vec<HitRect>>>,
    is_dragging: Arc<Mutex<bool>>,
    panels_hit_rects: Arc<Mutex<Vec<HitRect>>>,
    panels_is_dragging: Arc<Mutex<bool>>,
    startup_alert: Option<String>,
    hotkeys_enabled: bool,
    hotkey: String,
    accept_hotkey: String,
    proofread_hotkey: String,
    poll_wgb_on_startup: bool,
    idle_ttl: config::IdleSeconds,
    radio_autostart_cfg: Option<AppConfig>,
}

struct InitializedRuntime {
    app_state: AppState,
    skins_proto: Arc<Mutex<SkinManager>>,
    accept_shortcut: Option<tauri_plugin_global_shortcut::Shortcut>,
    setup: RuntimeSetup,
}

fn initialize_runtime(cfg: AppConfig, lexical: Arc<Mutex<LexicalEngine>>) -> InitializedRuntime {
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
    let hotkeys_enabled = cfg.hotkeys_enabled;
    let hotkey = cfg.hotkey.clone();
    let accept_hotkey = cfg.accept_hotkey.clone();
    let accept_shortcut = accept_hotkey
        .parse::<tauri_plugin_global_shortcut::Shortcut>()
        .ok();
    let proofread_hotkey = if cfg.proofread.enabled {
        cfg.proofread.hotkey.clone()
    } else {
        String::new()
    };
    let poll_wgb_on_startup = cfg.proofread.enabled && cfg.proofread.poll_wgb_on_startup;
    let idle_ttl = cfg.llm.idle_unload_seconds;
    let radio_autostart_cfg = (cfg.radio.enabled && cfg.radio.autostart).then(|| cfg.clone());

    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_notify = Arc::new(tokio::sync::Notify::new());
    let worker_handles = Arc::new(Mutex::new(Vec::new()));
    let async_handles = Arc::new(Mutex::new(Vec::new()));
    let hit_rects = Arc::new(Mutex::new(Vec::new()));
    let is_dragging = Arc::new(Mutex::new(false));
    let panels_hit_rects = Arc::new(Mutex::new(Vec::new()));
    let panels_is_dragging = Arc::new(Mutex::new(false));
    let proofread_state = Arc::new(Mutex::new(proofread::ProofreadSessionState::default()));

    let app_state = AppState {
        shutdown: Arc::clone(&shutdown),
        shutdown_notify: Arc::clone(&shutdown_notify),
        worker_handles: Arc::clone(&worker_handles),
        async_handles: Arc::clone(&async_handles),
        config: Mutex::new(cfg),
        lexical: Arc::clone(&lexical),
        skins,
        clipboard: Arc::clone(&clipboard),
        sidecar: Arc::clone(&sidecar),
        tts,
        proofread: proofread_state,
        proofread_launch_payload: Mutex::new(None),
        startup_alert: startup_alert.clone(),
        hit_rects: Arc::clone(&hit_rects),
        is_dragging: Arc::clone(&is_dragging),
        panels_hit_rects: Arc::clone(&panels_hit_rects),
        panels_is_dragging: Arc::clone(&panels_is_dragging),
        tray_menu: Mutex::new(None),
    };

    let setup = RuntimeSetup {
        clipboard,
        lexical,
        sidecar,
        shutdown,
        shutdown_notify,
        worker_handles,
        async_handles,
        hit_rects,
        is_dragging,
        panels_hit_rects,
        panels_is_dragging,
        startup_alert,
        hotkeys_enabled,
        hotkey,
        accept_hotkey,
        proofread_hotkey,
        poll_wgb_on_startup,
        idle_ttl,
        radio_autostart_cfg,
    };

    InitializedRuntime {
        app_state,
        skins_proto,
        accept_shortcut,
        setup,
    }
}

fn setup_application(
    app: &mut tauri::App,
    setup: RuntimeSetup,
) -> Result<(), Box<dyn std::error::Error>> {
    let handle = app.handle().clone();
    let tts_dl_handle = app.handle().clone();
    pocket_tts::set_progress_listener(move |prog| {
        let _ = tts_dl_handle.emit("gremlin://tts-download-progress", prog);
    });
    let panels_win = app.get_webview_window("panels");
    if let Some(ref pwin) = panels_win {
        configure_overlay_window(pwin, &handle, &setup.shutdown, "Panels");
    }
    if let Some(main_win) = app.get_webview_window("main") {
        configure_overlay_window(&main_win, &handle, &setup.shutdown, "Main");
        spawn_hittest_worker(
            main_win,
            setup.hit_rects,
            setup.is_dragging,
            panels_win,
            setup.panels_hit_rects,
            setup.panels_is_dragging,
            Arc::clone(&setup.shutdown),
        );
    }
    if let Some(ref alert) = setup.startup_alert {
        let _ = handle.emit("gremlin://startup-alert", alert.clone());
    }
    if setup.hotkeys_enabled {
        register_app_shortcuts(
            &handle,
            &setup.hotkey,
            &setup.accept_hotkey,
            &setup.proofread_hotkey,
        );
    }
    build_system_tray(app)?;

    let badges_dir = config::resolve_data_dir().join("badges");
    let _ = std::fs::create_dir_all(&badges_dir);
    badges::spawn_badge_watcher(handle.clone(), badges_dir, Arc::clone(&setup.shutdown));
    if let Some(radio_cfg) = setup.radio_autostart_cfg {
        spawn_radio_autostart(&setup.worker_handles, radio_cfg);
    }
    if setup.poll_wgb_on_startup {
        spawn_wgb_startup_poll(handle.clone(), &setup.worker_handles);
    }
    let supervisor_handle = spawn_background_supervisor(
        handle.clone(),
        setup.sidecar,
        setup.idle_ttl,
        Arc::clone(&setup.shutdown),
        setup.shutdown_notify,
    );
    spawn_clipboard_watcher(handle, setup.clipboard, setup.lexical, setup.shutdown);
    if let Ok(mut handles) = setup.async_handles.lock() {
        handles.push(supervisor_handle);
    }
    Ok(())
}

fn main() {
    let log_guard = logging::init_tracing();
    cap_rayon_thread_pool();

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

    let InitializedRuntime {
        app_state,
        skins_proto,
        accept_shortcut,
        setup,
    } = initialize_runtime(cfg, lexical);

    let builder = tauri::Builder::default()
        .register_uri_scheme_protocol("wgs", move |_ctx, request| {
            handle_wgs_protocol_request(&skins_proto, &request)
        })
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        handle_global_shortcut_pressed(app, shortcut, accept_shortcut.as_ref());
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
            commands::mcp::get_system_logs,
            commands::lexical::get_clipboard_watch,
            commands::lexical::set_clipboard_watch,
            commands::lexical::get_auto_paste,
            commands::lexical::set_auto_paste,
            commands::lexical::get_bubble_auto_hide,
            commands::lexical::save_bubble_auto_hide,
            commands::lexical::inspect_text,
            commands::lexical::accept_fix,
            commands::lexical::add_user_word,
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
            commands::tts::tts_speak_stream,
            commands::tts::tts_stop,
            commands::bench::bench_run_tts,
            commands::bench::bench_run_llm,
            commands::bench::bench_run_tools,
            commands::bench::bench_run_e2e,
            commands::bench::bench_run_ranker,
            commands::soli_bench::soli_bench_start,
            commands::soli_bench::soli_bench_cancel,
            commands::soli_bench::soli_bench_replay,
            commands::radio::get_radio_settings,
            commands::radio::get_radio_state,
            commands::radio::radio_control,
            commands::radio::save_radio_settings,
            commands::radio::get_external_badges,
            commands::radio::relaunch_radio_daemon,
            commands::radio::stop_radio_daemon,
            commands::weather::get_weather_settings,
            commands::weather::save_weather_settings,
            commands::weather::lookup_weather_location,
            commands::proofread::proofread_take_launch_payload,
            commands::proofread::proofread_get_settings,
            commands::proofread::proofread_save_settings,
            commands::proofread::proofread_pass1,
            commands::proofread::proofread_list_ranker_models,
            commands::proofread::proofread_smart_rank,
            commands::proofread::hotfix_smart_rank,
            commands::proofread::proofread_set_smart_ranking,
            commands::proofread::proofread_pass2_start,
            commands::proofread::proofread_pass2_cancel,
            commands::proofread::proofread_apply_file,
            commands::proofread::proofread_close_session,
            commands::proofread::proofread_poll_wgb_recovery,
            commands::proofread::proofread_resolve_wgb_orphan,
            commands::proofread::proofread_pick_open_file,
            commands::proofread::proofread_read_file_path,
            commands::proofread::proofread_pick_save_file,
            log_frontend_error,
            quit_app,
        ])
        .setup(move |app| setup_application(app, setup));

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
            handle_app_exit(app_handle);
        }
    });
    drop(log_guard);
    std::process::exit(0);
}
