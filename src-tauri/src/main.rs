#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod clipboard;
mod config;
mod lexical;
mod sidecar;
mod skins;

use clipboard::{spawn_clipboard_watcher, ClipboardSentinel};
use config::{
    resolve_dict_db_path, resolve_frequency_dict_path, resolve_skins_dirs, AppConfig,
};
use lexical::{LexicalEngine, LexicalReport};
use sidecar::{spawn_idle_reaper, ChatReply, SidecarStatus, SidecarSupervisor};
use skins::{LoadedSkin, SkinManager};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager, State, WebviewWindow};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

struct AppState {
    config: Mutex<AppConfig>,
    lexical: Arc<Mutex<LexicalEngine>>,
    skins: Mutex<SkinManager>,
    clipboard: Arc<ClipboardSentinel>,
    sidecar: Arc<SidecarSupervisor>,
    startup_alert: Option<String>,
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
    Ok(loaded)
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
    state.clipboard.apply_fix(&corrected)
}

#[tauri::command]
fn set_clipboard_watch(state: State<'_, AppState>, enabled: bool) -> Result<(), String> {
    state.clipboard.set_enabled(enabled);
    Ok(())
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
fn sidecar_stop(state: State<'_, AppState>) -> Result<(), String> {
    state.sidecar.stop();
    Ok(())
}

#[tauri::command]
fn quit_app(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    state.sidecar.stop();
    app.exit(0);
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

    let app_state = AppState {
        config: Mutex::new(cfg),
        lexical: lexical.clone(),
        skins,
        clipboard: clipboard.clone(),
        sidecar: sidecar.clone(),
        startup_alert: startup_alert.clone(),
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
            inspect_text,
            accept_fix,
            set_clipboard_watch,
            add_user_word,
            set_click_through,
            chat_send,
            sidecar_status,
            sidecar_stop,
            quit_app,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            if let Some(ref alert) = startup_alert {
                let _ = handle.emit("gremlin://startup-alert", alert.clone());
            }
            if let Err(e) = handle.global_shortcut().register(hotkey.as_str()) {
                let msg = format!("Could not register global shortcut '{hotkey}': {e}");
                eprintln!("ALERT: {msg}");
                let _ = handle.emit("gremlin://startup-alert", msg);
            }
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
