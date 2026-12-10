#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod clipboard;
mod config;
mod lexical;
mod pocket_tts;
mod sidecar;
mod skins;
mod tts;

use clipboard::{spawn_clipboard_watcher, ClipboardSentinel};
use config::{
    resolve_data_dir, resolve_dict_db_path, resolve_frequency_dict_path, resolve_skins_dirs,
    AppConfig, MascotPosition, ThemeColorConfig,
};
use std::collections::HashMap;
use lexical::{LexicalEngine, LexicalReport};
use serde::{Deserialize, Serialize};
use sidecar::{
    spawn_idle_reaper, ChatReply, ModelProfileStatus, RemoteModelInfo, SidecarStatus,
    SidecarSupervisor, ToolCallRecord,
};
use skins::{LoadedSkin, SkinManager, SkinPreview};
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
    tts: Arc<tts::TtsSupervisor>,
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
fn get_skin_preview(state: State<'_, AppState>, skin_id: String) -> Result<SkinPreview, String> {
    let mgr = state
        .skins
        .lock()
        .map_err(|_| "SkinManager lock poisoned".to_string())?;
    mgr.load_skin_preview(&skin_id)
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
fn get_panel_positions(state: State<'_, AppState>) -> Result<HashMap<String, MascotPosition>, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.panel_positions.clone())
}

#[tauri::command]
fn save_panel_position(
    state: State<'_, AppState>,
    panel_id: String,
    x: i32,
    y: i32,
) -> Result<(), String> {
    if !matches!(panel_id.as_str(), "chat" | "bubble" | "config") {
        return Err(format!("Unknown panel_id '{panel_id}'"));
    }
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.panel_positions.insert(panel_id, MascotPosition { x, y });
    cfg.save()
}

#[tauri::command]
fn get_theme_color(state: State<'_, AppState>) -> Result<ThemeColorConfig, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.theme_color.clone())
}

#[tauri::command]
fn save_theme_color(
    state: State<'_, AppState>,
    hue_cycle: bool,
    custom_enabled: bool,
    hue: u16,
    saturation: u8,
    value: u8,
    cycle_seconds: u32,
) -> Result<ThemeColorConfig, String> {
    let next = ThemeColorConfig {
        hue_cycle,
        custom_enabled,
        hue: hue % 360,
        saturation: saturation.min(100),
        value: value.clamp(20, 100),
        cycle_seconds: cycle_seconds.clamp(10, 600),
    };
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.theme_color = next.clone();
    cfg.save()?;
    Ok(next)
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
    let target_hwnd = state.clipboard.last_source_hwnd();
    state.clipboard.apply_fix(&corrected)?;
    let auto_paste = state
        .config
        .lock()
        .map(|c| c.auto_paste_on_accept)
        .unwrap_or(false);
    if auto_paste {
        std::thread::spawn(move || {
            clipboard::synthesize_ctrl_v(target_hwnd);
        });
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
fn get_bubble_auto_hide(state: State<'_, AppState>) -> Result<u32, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.bubble_auto_hide_seconds.min(60))
}

#[tauri::command]
fn save_bubble_auto_hide(state: State<'_, AppState>, seconds: u32) -> Result<u32, String> {
    let clamped = seconds.min(60);
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.bubble_auto_hide_seconds = clamped;
    cfg.save()?;
    Ok(clamped)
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
async fn smart_fix_text(state: State<'_, AppState>, text: String) -> Result<String, String> {
    state.sidecar.smart_fix(&text).await
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RemoteProviderDto {
    base_url: String,
    model: String,
    api_key_env: String,
    api_key: String,
    max_tokens: u32,
    has_env_key: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LocalBackendDto {
    name: String,
    server_exe: String,
    n_gpu_layers: u32,
    available: bool,
    installable: bool,
    configured: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LlmSettingsDto {
    provider: String,
    profile: String,
    active_backend: String,
    backends: Vec<LocalBackendDto>,
    active_model_filename: String,
    remotes: HashMap<String, RemoteProviderDto>,
}

fn build_remote_dto(remote: &config::OpenAiConfig) -> RemoteProviderDto {
    let env_name = remote.api_key_env.trim();
    let has_env_key = !env_name.is_empty()
        && std::env::var(env_name)
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
    RemoteProviderDto {
        base_url: remote.base_url.clone(),
        model: remote.model.clone(),
        api_key_env: remote.api_key_env.clone(),
        api_key: remote.api_key.clone(),
        max_tokens: remote.max_tokens,
        has_env_key,
    }
}

fn build_llm_settings_dto(cfg: &AppConfig) -> LlmSettingsDto {
    let mut remotes = HashMap::new();
    remotes.insert("openrouter".to_string(), build_remote_dto(&cfg.llm.openrouter));
    remotes.insert("agnes".to_string(), build_remote_dto(&cfg.llm.agnes));
    remotes.insert("openai".to_string(), build_remote_dto(&cfg.llm.openai));
    let mut backends: Vec<LocalBackendDto> = cfg
        .llm
        .backends
        .iter()
        .map(|(name, b)| {
            let resolved = config::resolve_server_exe_path(&b.server_exe);
            LocalBackendDto {
                name: name.clone(),
                server_exe: b.server_exe.clone(),
                n_gpu_layers: b.n_gpu_layers,
                available: !b.server_exe.trim().is_empty() && resolved.is_file(),
                installable: sidecar::BACKEND_PRESETS.iter().any(|p| p.name == name),
                configured: true,
            }
        })
        .collect();
    for preset in sidecar::BACKEND_PRESETS {
        if !cfg.llm.backends.contains_key(preset.name) {
            backends.push(LocalBackendDto {
                name: preset.name.to_string(),
                server_exe: String::new(),
                n_gpu_layers: preset.n_gpu_layers,
                available: false,
                installable: true,
                configured: false,
            });
        }
    }
    backends.sort_by(|a, b| {
        b.available
            .cmp(&a.available)
            .then_with(|| b.configured.cmp(&a.configured))
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    LlmSettingsDto {
        provider: cfg.llm.provider.clone(),
        profile: cfg.profile.clone(),
        active_backend: cfg.llm.active_backend.clone(),
        backends,
        active_model_filename: cfg.llm.model_filename.clone(),
        remotes,
    }
}

#[tauri::command]
fn get_llm_settings(state: State<'_, AppState>) -> Result<LlmSettingsDto, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(build_llm_settings_dto(&cfg))
}

#[tauri::command]
fn save_llm_settings(
    state: State<'_, AppState>,
    provider: String,
    base_url: String,
    model: String,
    api_key: String,
    active_backend: Option<String>,
) -> Result<LlmSettingsDto, String> {
    let clean_provider = provider.trim().to_ascii_lowercase();
    if !matches!(
        clean_provider.as_str(),
        "local" | "openrouter" | "agnes" | "openai"
    ) {
        return Err(format!(
            "Invalid llm.provider '{provider}' (expected 'local', 'openrouter', 'agnes', or 'openai')"
        ));
    }
    let updated = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.llm.provider = clean_provider.clone();
        if let Some(backend_name) = active_backend {
            let clean_backend = backend_name.trim();
            if !clean_backend.is_empty() {
                if !cfg.llm.backends.contains_key(clean_backend) {
                    let available: Vec<&str> =
                        cfg.llm.backends.keys().map(String::as_str).collect();
                    return Err(format!(
                        "Invalid llm.active_backend '{clean_backend}' (available: {available:?})"
                    ));
                }
                cfg.llm.active_backend = clean_backend.to_string();
            }
        }
        if let Some(remote) = cfg.llm.remote_config_mut(&clean_provider) {
            if !base_url.trim().is_empty() {
                remote.base_url = base_url.trim().to_string();
            }
            if !model.trim().is_empty() {
                remote.model = model.trim().to_string();
            }
            remote.api_key = api_key.trim().to_string();
        }
        cfg.save()?;
        cfg.clone()
    };
    state.sidecar.update_config(updated.clone());
    Ok(build_llm_settings_dto(&updated))
}

#[tauri::command]
async fn list_remote_models(
    state: State<'_, AppState>,
    provider: String,
    base_url: Option<String>,
    api_key: Option<String>,
    free_only: bool,
    chat_only: Option<bool>,
) -> Result<Vec<RemoteModelInfo>, String> {
    state
        .sidecar
        .list_remote_models(
            &provider,
            base_url.as_deref(),
            api_key.as_deref(),
            free_only,
            chat_only.unwrap_or(true),
        )
        .await
}

#[tauri::command]
fn list_model_profiles(state: State<'_, AppState>) -> Result<Vec<ModelProfileStatus>, String> {
    state.sidecar.list_model_profiles()
}

#[tauri::command]
async fn select_or_download_model(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    profile_key: String,
) -> Result<LlmSettingsDto, String> {
    let filename = state
        .sidecar
        .download_model_profile(&profile_key, &app)
        .await?;
    let updated = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.llm.provider = "local".to_string();
        cfg.llm.model_filename = filename;
        cfg.save()?;
        cfg.clone()
    };
    state.sidecar.update_config(updated.clone());
    Ok(build_llm_settings_dto(&updated))
}

#[tauri::command]
async fn install_llama_backend(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    backend_name: String,
) -> Result<LlmSettingsDto, String> {
    let clean_name = backend_name.trim().to_string();
    let (server_exe, n_gpu_layers, _tag) = state
        .sidecar
        .install_llama_backend(&clean_name, &app)
        .await?;
    let updated = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.llm.backends.insert(
            clean_name.clone(),
            config::ServerBackendConfig {
                server_exe,
                n_gpu_layers,
            },
        );
        cfg.llm.active_backend = clean_name;
        cfg.llm.provider = "local".to_string();
        cfg.save()?;
        cfg.clone()
    };
    state.sidecar.update_config(updated.clone());
    Ok(build_llm_settings_dto(&updated))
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

type ActiveSkinVoiceInfo = (
    String,
    Option<String>,
    Option<skins::SkinVoiceParams>,
    Vec<(String, std::path::PathBuf)>,
    config::TtsConfig,
);

fn active_skin_voice_info(state: &AppState) -> Result<ActiveSkinVoiceInfo, String> {
    let (active_skin, tts_cfg) = {
        let cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        (cfg.active_skin.clone(), cfg.tts.clone())
    };
    let (skin_default_voice, voice_params, custom_voices) = {
        let mgr = state
            .skins
            .lock()
            .map_err(|_| "SkinManager lock poisoned".to_string())?;
        let persona = mgr.load_skin(&active_skin).ok().map(|s| s.manifest.persona);
        let def = persona.as_ref().and_then(|p| p.voice.clone());
        let params = persona.and_then(|p| p.voice_params);
        let custom = mgr.discover_all_skin_voices();
        (def, params, custom)
    };
    Ok((
        active_skin,
        skin_default_voice,
        voice_params,
        custom_voices,
        tts_cfg,
    ))
}

#[tauri::command]
fn get_tts_status(state: State<'_, AppState>) -> Result<tts::TtsStatus, String> {
    let (active_skin, skin_default_voice, voice_params, custom_voices, tts_cfg) =
        active_skin_voice_info(&state)?;
    Ok(state.tts.status(
        &tts_cfg,
        &active_skin,
        skin_default_voice.as_deref(),
        voice_params.as_ref(),
        &custom_voices,
    ))
}

#[tauri::command]
fn save_tts_settings(
    state: State<'_, AppState>,
    enabled: bool,
    auto_speak: bool,
    voice: String,
) -> Result<tts::TtsStatus, String> {
    let (active_skin, tts_cfg) = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.tts.enabled = enabled;
        cfg.tts.auto_speak = auto_speak;
        let active_skin = cfg.active_skin.clone();
        let trimmed_voice = voice.trim().to_string();
        if trimmed_voice.is_empty() {
            cfg.tts.skin_voices.remove(&active_skin);
        } else {
            cfg.tts.skin_voices.insert(active_skin.clone(), trimmed_voice);
        }
        cfg.save()?;
        (active_skin, cfg.tts.clone())
    };
    let (skin_default_voice, voice_params, custom_voices) = {
        let mgr = state
            .skins
            .lock()
            .map_err(|_| "SkinManager lock poisoned".to_string())?;
        let persona = mgr.load_skin(&active_skin).ok().map(|s| s.manifest.persona);
        let def = persona.as_ref().and_then(|p| p.voice.clone());
        let params = persona.and_then(|p| p.voice_params);
        let custom = mgr.discover_all_skin_voices();
        (def, params, custom)
    };
    Ok(state.tts.status(
        &tts_cfg,
        &active_skin,
        skin_default_voice.as_deref(),
        voice_params.as_ref(),
        &custom_voices,
    ))
}

#[tauri::command]
async fn tts_warmup(state: State<'_, AppState>) -> Result<tts::TtsStatus, String> {
    let (active_skin, skin_default_voice, voice_params, custom_voices, tts_cfg) =
        active_skin_voice_info(&state)?;
    let supervisor = state.tts.clone();
    tokio::task::spawn_blocking(move || {
        supervisor.warmup(
            &tts_cfg,
            &active_skin,
            skin_default_voice.as_deref(),
            voice_params.as_ref(),
            &custom_voices,
        )
    })
    .await
    .map_err(|e| format!("TTS warmup task failed: {e}"))?
}

#[tauri::command]
async fn tts_speak(state: State<'_, AppState>, text: String) -> Result<String, String> {
    let (active_skin, skin_default_voice, voice_params, custom_voices, tts_cfg) =
        active_skin_voice_info(&state)?;
    let supervisor = state.tts.clone();
    tokio::task::spawn_blocking(move || {
        supervisor.speak_wav_base64(
            &text,
            &tts_cfg,
            &active_skin,
            skin_default_voice.as_deref(),
            voice_params.as_ref(),
            &custom_voices,
        )
    })
    .await
    .map_err(|e| format!("TTS synthesis task failed: {e}"))?
}

#[tauri::command]
fn tts_stop(state: State<'_, AppState>) -> Result<(), String> {
    state.tts.stop_active();
    Ok(())
}

#[tauri::command]
async fn tts_speak_stream(
    state: State<'_, AppState>,
    text: String,
    on_event: tauri::ipc::Channel<tts::TtsStreamEvent>,
) -> Result<(), String> {
    let (active_skin, skin_default_voice, voice_params, custom_voices, tts_cfg) =
        active_skin_voice_info(&state)?;
    let supervisor = state.tts.clone();
    tokio::task::spawn_blocking(move || {
        supervisor.speak_stream(
            &text,
            &tts_cfg,
            &active_skin,
            skin_default_voice.as_deref(),
            voice_params.as_ref(),
            &custom_voices,
            move |ev| {
                on_event
                    .send(ev)
                    .map_err(|e| format!("Failed to send TTS stream event: {e}"))
            },
        )
    })
    .await
    .map_err(|e| format!("TTS streaming task failed: {e}"))?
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
    if std::env::var_os("RAYON_NUM_THREADS").is_none() {
        let phys = num_cpus::get_physical();
        let threads = if phys <= 2 { phys.max(1) } else { phys - 1 };
        if rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build_global()
            .is_ok()
        {
            eprintln!("[INIT] Rayon thread pool capped to {threads} threads (physical cores: {phys})");
        }
    }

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
    let tts = Arc::new(tts::TtsSupervisor::new());
    let startup_alert = match sidecar.preflight_check() {
        Ok(_) => None,
        Err(e) => {
            eprintln!("ALERT: Sidecar preflight failed: {e}");
            Some(e)
        }
    };
    let skins = Mutex::new(SkinManager::new(resolve_skins_dirs()));
    let hotkey = cfg.hotkey.clone();
    let accept_hotkey = cfg.accept_hotkey.clone();
    let accept_shortcut = accept_hotkey
        .parse::<tauri_plugin_global_shortcut::Shortcut>()
        .ok();
    let idle_ttl = cfg.llm.idle_unload_seconds;

    let hit_rects = Arc::new(Mutex::new(Vec::new()));
    let is_dragging = Arc::new(Mutex::new(false));

    let app_state = AppState {
        config: Mutex::new(cfg),
        lexical: lexical.clone(),
        skins,
        clipboard: clipboard.clone(),
        sidecar: sidecar.clone(),
        tts,
        startup_alert: startup_alert.clone(),
        hit_rects: hit_rects.clone(),
        is_dragging: is_dragging.clone(),
    };

    let builder = tauri::Builder::default()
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
            get_startup_alert,
            get_active_skin,
            list_skins,
            get_skin_preview,
            reload_skin,
            get_mascot_position,
            save_mascot_position,
            get_panel_positions,
            save_panel_position,
            get_theme_color,
            save_theme_color,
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
            get_bubble_auto_hide,
            save_bubble_auto_hide,
            inspect_text,
            accept_fix,
            add_user_word,
            set_click_through,
            update_hit_region,
            chat_send,
            smart_fix_text,
            sidecar_status,
            get_llm_settings,
            save_llm_settings,
            list_remote_models,
            list_model_profiles,
            select_or_download_model,
            install_llama_backend,
            get_tool_call_logs,
            sidecar_stop,
            get_tts_status,
            save_tts_settings,
            tts_warmup,
            tts_speak,
            tts_speak_stream,
            tts_stop,
            quit_app,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            let tts_dl_handle = app.handle().clone();
            pocket_tts::download::set_progress_listener(move |prog| {
                let _ = tts_dl_handle.emit("gremlin://tts-download-progress", prog);
            });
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
                let _ = std::thread::Builder::new()
                    .name("gremlin-hittest".to_string())
                    .spawn(move || {
                        let mut last_ignore: Option<bool> = None;
                        loop {
                            std::thread::sleep(Duration::from_millis(40));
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
            if !accept_hotkey.trim().is_empty() {
                if let Err(e) = handle.global_shortcut().register(accept_hotkey.as_str()) {
                    let msg = format!("Could not register accept shortcut '{accept_hotkey}': {e}");
                    eprintln!("ALERT: {msg}");
                    let _ = handle.emit("gremlin://startup-alert", msg);
                }
            }

            // Build native System Tray icon & menu
            let toggle_chat_item = MenuItemBuilder::with_id("toggle_chat", "Toggle Chat / HUD").build(app)?;
            let toggle_hide_item = MenuItemBuilder::with_id("toggle_hide", "Hide / Show Mascot").build(app)?;
            let open_settings_item = MenuItemBuilder::with_id("open_settings", "Open Settings & Speeds").build(app)?;
            let toggle_clip_item = MenuItemBuilder::with_id("toggle_clipboard", "Toggle Clipboard Inspector").build(app)?;
            let unload_llm_item = MenuItemBuilder::with_id("unload_llm", "Unload LLM Sidecar").build(app)?;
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
                        let _ = app_handle.emit("gremlin://toggle-chat", ());
                    }
                    "toggle_hide" => {
                        let _ = app_handle.emit("gremlin://toggle-hide", ());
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
