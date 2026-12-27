/*
######################################################
||                                                  ||
||  File:       proofread.rs                        ||
||  Abstract:   Proofread Review Tauri IPC.         ||
||  Date:       12/24/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Off-thread Tauri IPC commands for the Proofread Review dialog: Pass 1 lexical/phonetic
//! inspection, Tier 1.5 ONNX Smart Ranking & asset management, Pass 2 chunked LLM review,
//! atomic `.wgb` file patching, and startup crash-recovery resolution.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::AppState;
use crate::clipboard::synthesize_ctrl_v;
use crate::config::{
    ProofreadConfig, resolve_data_dir, resolve_onnx_runtime_dir, resolve_onnx_runtime_dll_path,
};
use crate::lexical::{LexicalIssue, LexicalReport};
use crate::proofread::{
    AuthorizationTier, BlockOverride, BytePatch, CancelToken, GraderConfig, IssueOrigin,
    MAX_RECENT_DOC_DIRS, OrphanResolution, ParagraphBlock, ParagraphKind, Pass2AnchoredIssue,
    ProofreadIssue, ProofreadReport, ProofreadSessionState, RankerModelStatus, SmartRankContext,
    SmartRankingConfig, WgbOrphan, apply_patches_to_file, apply_smart_ranking,
    build_pass2_user_prompt, cleanup_wgb_session, download_ranker_model,
    ensure_onnx_runtime_installed, evaluate_early_exit, filter_pass2_against_locked_pass1,
    list_ranker_models, model_dir_for, normalize_ranker_model_id, pack_chunks,
    parse_and_anchor_issues, parse_wgb_file, poll_orphans_on_startup, ranker_models_root,
    resolve_model_kind, resolve_orphan, run_pass1, sha256_hex, stage_wgb_backup,
    validate_onnx_bundle,
};

const PASS2_SYSTEM_PROMPT: &str = "You are a strict copy-editor. Inspect ONLY the provided text \
and return a JSON array of objects with keys: original (exact verbatim substring from the text), \
suggestion (corrected text), category (one of spelling, grammar, style, punctuation, capitalization), \
message (brief explanation). Return [] if no edits are needed. Do not add markdown fences or prose.";

/// Returns the path to the `.wgb` active-session registry JSON file.
#[must_use]
pub fn wgb_registry_path() -> PathBuf {
    resolve_data_dir().join("active_wgb_sessions.json")
}

/// Initial payload delivered when launching or focusing the Proofread Review window.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProofreadLaunchPayload {
    /// Launch source (`"clipboard"`, `"file"`, `"raw_paste"`, `"crash_recovery"`, `"empty"`).
    pub source: String,
    /// Optional initial buffer text.
    pub text: Option<String>,
    /// Optional local UTF-8 file path.
    pub file_path: Option<String>,
    /// Optional orphaned `.wgb` recovery records discovered on startup.
    #[serde(default)]
    pub orphans: Vec<WgbOrphan>,
}

/// Request payload for [`proofread_pass1`].
#[derive(Debug, Clone, Deserialize)]
pub struct ProofreadPass1Request {
    /// Full UTF-8 buffer text to segment and inspect.
    pub text: String,
    /// Optional local file path (triggers `.wgb` backup staging when provided).
    pub file_path: Option<String>,
    /// Manual user block overrides (`block_id -> BlockOverride`).
    #[serde(default)]
    pub overrides: HashMap<usize, BlockOverride>,
}

/// Response payload returned by [`proofread_pass1`].
#[derive(Debug, Clone, Serialize)]
pub struct ProofreadPass1Response {
    /// Deterministic Pass 1 proofreading report.
    pub report: ProofreadReport,
    /// Whether a `.wgb` backup was staged for the active file.
    pub wgb_staged: bool,
    /// Path to the staged `.wgb` backup file, if any.
    pub wgb_path: Option<String>,
}

/// Progress event emitted on `proofread:pass2-chunk` during Pass 2 LLM review.
#[derive(Debug, Clone, Serialize)]
pub struct Pass2ChunkEvent {
    /// One-based completed chunk index.
    pub chunk_index: usize,
    /// Total chunks scheduled for this document.
    pub total_chunks: usize,
    /// Verified, deduplicated issues anchored from this chunk.
    pub issues: Vec<Pass2AnchoredIssue>,
    /// `true` once the final chunk completes or cancellation halts the run.
    pub done: bool,
    /// `true` if halted via [`proofread_pass2_cancel`].
    pub cancelled: bool,
}

/// Request payload for [`proofread_apply_file`].
#[derive(Debug, Clone, Deserialize)]
pub struct ProofreadApplyRequest {
    /// Accepted byte patches for file-backed patching.
    #[serde(default)]
    pub patches: Vec<BytePatch>,
    /// Resulting full buffer text (used for clipboard/raw-paste apply or fallback Save As).
    pub edited_text: Option<String>,
    /// Optional destination file path.
    pub target_path: Option<String>,
    /// Bypass `.wgb` SHA-256 external-edit guard when explicitly confirmed by the user.
    #[serde(default)]
    pub force_overwrite: bool,
}

/// Opens or focuses Proofread Studio inside the main workbench window and delivers an optional
/// [`ProofreadLaunchPayload`].
///
/// # Errors
///
/// Returns an error if the main workbench (`panels`) window is unavailable.
pub fn open_proofread_window_internal(
    app: &AppHandle,
    payload: Option<ProofreadLaunchPayload>,
) -> Result<(), String> {
    if let Some(state) = app.try_state::<AppState>()
        && let Ok(cfg) = state.config.lock()
        && !cfg.proofread.enabled
    {
        return Ok(());
    }
    if let Some(ref launch) = payload
        && let Some(state) = app.try_state::<AppState>()
        && let Ok(mut slot) = state.proofread_launch_payload.lock()
    {
        *slot = Some(launch.clone());
    }

    let panels_win = app
        .get_webview_window("panels")
        .ok_or_else(|| "Workbench window is unavailable".to_string())?;
    let _ = panels_win.show();
    let _ = app.emit("proofread:open-docked", payload);
    Ok(())
}

/// Spawns opening or focusing Proofread Studio on Tauri's async runtime.
///
/// Safe to invoke from synchronous UI/hotkey callbacks on Windows without deadlocking `WebView2`.
pub fn spawn_proofread_window(app: AppHandle, payload: Option<ProofreadLaunchPayload>) {
    tauri::async_runtime::spawn(async move {
        if let Err(err) = open_proofread_window_internal(&app, payload) {
            tracing::warn!(error = %err, "Failed to open Proofread Studio window");
        }
    });
}

/// Consumes any pending [`ProofreadLaunchPayload`] staged before the Proofread window mounted.
///
/// # Errors
///
/// Returns an error if the launch-payload mutex is poisoned.
#[tauri::command]
pub fn proofread_take_launch_payload(
    state: State<'_, AppState>,
) -> Result<Option<ProofreadLaunchPayload>, String> {
    let mut slot = state
        .proofread_launch_payload
        .lock()
        .map_err(|_| "Proofread launch payload lock poisoned".to_string())?;
    Ok(slot.take())
}

/// Returns the current [`ProofreadConfig`] snapshot.
///
/// # Errors
///
/// Returns an error if the config mutex is poisoned.
#[tauri::command]
pub fn proofread_get_settings(state: State<'_, AppState>) -> Result<ProofreadConfig, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    let mut out = cfg.proofread.clone();
    out.smart_ranking.model_id = normalize_ranker_model_id(&out.smart_ranking.model_id);
    Ok(out)
}

/// Updates and persists [`ProofreadConfig`], unloading the ONNX runtime if Smart Ranking is turned off.
///
/// # Errors
///
/// Returns an error if the config mutex is poisoned.
#[tauri::command]
pub fn proofread_save_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    mut settings: ProofreadConfig,
) -> Result<ProofreadConfig, String> {
    settings.smart_ranking.model_id = normalize_ranker_model_id(&settings.smart_ranking.model_id);
    let should_unload = !settings.enabled || !settings.smart_ranking.enabled;
    let (saved, shortcut_changed) = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        let changed =
            cfg.proofread.enabled != settings.enabled || cfg.proofread.hotkey != settings.hotkey;
        cfg.proofread = settings;
        cfg.save_debounced();
        (cfg.proofread.clone(), changed)
    };
    if should_unload && let Ok(mut session) = state.proofread.lock() {
        session.ranker_runtime.unload();
    }
    if shortcut_changed {
        crate::sync_app_shortcuts(&app);
    }
    let _ = app.emit("proofread:enabled-changed", saved.enabled);
    Ok(saved)
}

/// Executes deterministic Stage 2 + Pass 1 inspection off the UI thread and stages a `.wgb`
/// backup when `request.file_path` is provided.
///
/// # Errors
///
/// Returns an error if lexical inspection or `.wgb` staging fails.
#[tauri::command]
pub async fn proofread_pass1(
    state: State<'_, AppState>,
    request: ProofreadPass1Request,
) -> Result<ProofreadPass1Response, String> {
    let grader_cfg = {
        let cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        GraderConfig {
            code_threshold: cfg.proofread.code_threshold,
            prose_threshold: cfg.proofread.prose_threshold,
        }
    };

    let lexical = Arc::clone(&state.lexical);
    let proofread = Arc::clone(&state.proofread);
    let file_path = request.file_path.clone();
    let registry_path = wgb_registry_path();

    let (report, wgb_staged, wgb_path, doc_dir) = tokio::task::spawn_blocking(move || {
        let report = {
            let eng = lexical
                .lock()
                .map_err(|_| "LexicalEngine lock poisoned".to_string())?;
            run_pass1(&request.text, &eng, grader_cfg, &request.overrides)
                .map_err(|err| err.to_string())?
        };

        let (wgb_staged, wgb_path, doc_dir) = match file_path {
            Some(raw_path) => stage_file_backup_if_needed(&proofread, &raw_path, &registry_path)?,
            None => (false, None, None),
        };

        Ok::<_, String>((report, wgb_staged, wgb_path, doc_dir))
    })
    .await
    .map_err(|err| format!("Pass 1 worker join error: {err}"))??;

    if let Some(dir) = doc_dir
        && let Ok(mut cfg) = state.config.lock()
    {
        record_recent_doc_dir(&mut cfg.proofread.recent_doc_dirs, dir);
        cfg.save_debounced();
    }

    Ok(ProofreadPass1Response {
        report,
        wgb_staged,
        wgb_path,
    })
}

/// Lists all built-in and custom Tier 1.5 ranker models with local installation status.
///
/// # Errors
///
/// Returns an error if the config mutex is poisoned.
#[tauri::command]
pub fn proofread_list_ranker_models(
    state: State<'_, AppState>,
) -> Result<Vec<RankerModelStatus>, String> {
    let active_id = {
        let cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        normalize_ranker_model_id(&cfg.proofread.smart_ranking.model_id)
    };
    let root = ranker_models_root(&resolve_data_dir());
    Ok(list_ranker_models(&root, &active_id))
}

/// Runs the post-Pass-1 Tier 1.5 Smart Ranking cascade off the UI thread, emitting
/// `proofread:smart-rank-update` progress events.
///
/// # Errors
///
/// Returns an error if the configured ranker model is missing or ONNX inference fails.
#[tauri::command]
pub async fn proofread_smart_rank(
    app: AppHandle,
    state: State<'_, AppState>,
    text: String,
    mut report: ProofreadReport,
) -> Result<ProofreadReport, String> {
    let mut sr_cfg = {
        let cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.proofread.smart_ranking.clone()
    };
    sr_cfg.model_id = normalize_ranker_model_id(&sr_cfg.model_id);

    if !sr_cfg.enabled {
        return Ok(report);
    }

    let kind = resolve_model_kind(&sr_cfg.model_id)
        .ok_or_else(|| format!("Unknown ranker model id: {}", sr_cfg.model_id))?;
    let models_root = ranker_models_root(&resolve_data_dir());
    let model_dir = model_dir_for(&models_root, &sr_cfg.model_id).map_err(|err| err.to_string())?;
    if resolve_onnx_runtime_dll_path().is_none() {
        let ort_dir = resolve_onnx_runtime_dir();
        let cancel = CancelToken::new();
        ensure_onnx_runtime_installed(&ort_dir, &cancel, |progress| {
            let _ = app.emit("proofread:model-download-progress", progress);
        })
        .await
        .map_err(|err| err.to_string())?;
    }
    let proofread = Arc::clone(&state.proofread);
    let lexical = Arc::clone(&state.lexical);

    tokio::task::spawn_blocking(move || {
        let started = std::time::Instant::now();
        let cancel = CancelToken::new();
        let gloss_words: Vec<String> = report
            .issues
            .iter()
            .filter(|issue| issue.alternatives.len() > 1 && !issue.fast_resolved)
            .flat_map(|issue| {
                issue
                    .alternatives
                    .iter()
                    .take(5)
                    .cloned()
                    .chain(std::iter::once(issue.original.clone()))
            })
            .collect();
        let (glosses, confusables_fst) = lexical
            .lock()
            .ok()
            .map(|eng| {
                (
                    eng.lookup_short_gloss_batch(&gloss_words),
                    eng.confusables_fst(),
                )
            })
            .unwrap_or_default();

        let mut session = proofread
            .lock()
            .map_err(|_| "ProofreadSessionState lock poisoned".to_string())?;
        session
            .ranker_runtime
            .load_from_dir(&sr_cfg.model_id, kind, &model_dir)
            .map_err(|err| err.to_string())?;

        let Some(backend) = session.ranker_runtime.backend() else {
            return Err("Ranker runtime failed to initialize".to_string());
        };
        let confusable_lookup = |word: &str| -> Vec<String> {
            confusables_fst
                .as_deref()
                .map(|fst| crate::lexical::lookup_confusable_partners(fst, word))
                .unwrap_or_default()
        };
        let ctx = SmartRankContext {
            config: &sr_cfg,
            cancel: &cancel,
            glosses: Some(&glosses),
            confusables: confusables_fst
                .as_ref()
                .map(|_| &confusable_lookup as &dyn Fn(&str) -> Vec<String>),
        };
        let applied = apply_smart_ranking(&text, &mut report, backend, &ctx, |update| {
            let _ = app.emit("proofread:smart-rank-update", update);
        })
        .map_err(|err| err.to_string())?;
        tracing::info!(
            model_id = %sr_cfg.model_id,
            applied,
            issues = report.issues.len(),
            elapsed_ms = started.elapsed().as_millis(),
            "Tier 1.5 Smart Ranking pass complete"
        );
        Ok(report)
    })
    .await
    .map_err(|err| format!("Smart Ranking worker join error: {err}"))?
}

/// Updates Tier 1.5 Smart Ranking settings, deterministically unloading ONNX memory when
/// disabled, auto-fetching the ONNX Runtime and `ranker_models.zip` bundle when enabled
/// and not yet installed on disk, and eagerly loading the selected ranker model.
///
/// # Errors
///
/// Returns an error if the config mutex is poisoned, auto-fetching fails, or loading the
/// ranker model fails.
#[tauri::command]
pub async fn proofread_set_smart_ranking(
    app: AppHandle,
    state: State<'_, AppState>,
    mut config: SmartRankingConfig,
) -> Result<SmartRankingConfig, String> {
    config.model_id = normalize_ranker_model_id(&config.model_id);
    let (saved, must_unload) = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        let model_changed = cfg.proofread.smart_ranking.model_id != config.model_id;
        let must_unload = !config.enabled || model_changed;
        cfg.proofread.smart_ranking = config;
        cfg.save_debounced();
        (cfg.proofread.smart_ranking.clone(), must_unload)
    };

    if !saved.enabled {
        if let Ok(mut session) = state.proofread.lock() {
            session.ranker_runtime.unload();
        }
        tracing::info!("Unloaded Tier 1.5 ranker model (Smart Ranking disabled)");
        return Ok(saved);
    }

    let model_id = saved.model_id.clone();
    let kind = resolve_model_kind(&model_id);
    let models_root = ranker_models_root(&resolve_data_dir());
    let model_dir = model_dir_for(&models_root, &model_id).ok();

    let ort_ready = resolve_onnx_runtime_dll_path().is_some();
    let bundle_ready = model_dir
        .as_ref()
        .is_some_and(|dir| validate_onnx_bundle(dir).is_ok());

    if !ort_ready || (model_id != "custom" && !bundle_ready) {
        let ort_dir = resolve_onnx_runtime_dir();
        let cancel = CancelToken::new();

        if !ort_ready {
            ensure_onnx_runtime_installed(&ort_dir, &cancel, |progress| {
                let _ = app.emit("proofread:model-download-progress", progress);
            })
            .await
            .map_err(|err| err.to_string())?;
        }

        if model_id != "custom" && !bundle_ready {
            download_ranker_model(&models_root, &model_id, &cancel, |progress| {
                let _ = app.emit("proofread:model-download-progress", progress);
            })
            .await
            .map_err(|err| err.to_string())?;
        }
    }

    let proofread = Arc::clone(&state.proofread);
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let mut session = proofread
            .lock()
            .map_err(|_| "ProofreadSessionState lock poisoned".to_string())?;
        if must_unload {
            session.ranker_runtime.unload();
        }
        let (Some(kind), Some(dir)) = (kind, model_dir) else {
            return Ok(());
        };
        if validate_onnx_bundle(&dir).is_err() {
            tracing::info!(
                %model_id,
                "Tier 1.5 Smart Ranking enabled, but model bundle is not available on disk"
            );
            return Ok(());
        }
        session
            .ranker_runtime
            .load_from_dir(&model_id, kind, &dir)
            .map_err(|err| format!("Failed to load ranker model '{model_id}': {err}"))?;
        tracing::info!(%model_id, "Loaded Tier 1.5 ranker model");
        Ok(())
    })
    .await
    .map_err(|err| format!("Smart Ranking reload worker join error: {err}"))??;

    Ok(saved)
}

/// Runs sequential paragraph-gated Pass 2 LLM proofreading, emitting `proofread:pass2-chunk`
/// events after each chunk and honoring [`proofread_pass2_cancel`].
///
/// # Errors
///
fn emit_pass2_chunk(app: &AppHandle, event: Pass2ChunkEvent) {
    if let Err(err) = app.emit("proofread:pass2-chunk", event) {
        tracing::debug!(error = %err, "Failed emitting proofread:pass2-chunk event");
    }
}

fn register_pass2_cancel(state: &AppState) -> Result<CancelToken, String> {
    let cancel = CancelToken::new();
    let mut session = state
        .proofread
        .lock()
        .map_err(|_| "ProofreadSessionState lock poisoned".to_string())?;
    if let Some(prev) = session.pass2_cancel.take() {
        prev.cancel();
    }
    session.pass2_cancel = Some(cancel.clone());
    Ok(cancel)
}

/// Returns an error if the LLM sidecar fails on a chunk.
#[tauri::command]
pub async fn proofread_pass2_start(
    app: AppHandle,
    state: State<'_, AppState>,
    text: String,
    blocks: Vec<ParagraphBlock>,
    pass1_issues: Vec<ProofreadIssue>,
) -> Result<Vec<Pass2AnchoredIssue>, String> {
    let chunk_max_chars = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?
        .proofread
        .chunk_max_chars;
    let cancel = register_pass2_cancel(&state)?;
    let chunks = pack_chunks(&text, &blocks, chunk_max_chars);
    let total_chunks = chunks.len();
    // Only lock high-confidence AutoCorrect Pass 1 spans; ambiguous Suggest slates remain open
    // so Pass 2 LLM can override or refine them.
    let locked_pass1_spans: Vec<(usize, usize)> = pass1_issues
        .iter()
        .filter(|i| i.auth_tier == AuthorizationTier::AutoCorrect)
        .map(|i| (i.start_byte, i.end_byte))
        .collect();
    let mut all_issues: Vec<Pass2AnchoredIssue> = Vec::new();

    for (idx, chunk) in chunks.iter().enumerate() {
        if cancel.is_cancelled() {
            emit_pass2_chunk(
                &app,
                Pass2ChunkEvent {
                    chunk_index: idx,
                    total_chunks,
                    issues: Vec::new(),
                    done: true,
                    cancelled: true,
                },
            );
            return Ok(all_issues);
        }

        let prompt = build_pass2_user_prompt(chunk);
        let reply = state
            .sidecar
            .stateless_completion(&prompt, PASS2_SYSTEM_PROMPT)
            .await
            .map_err(|err| err.to_string())?;
        let anchored = parse_and_anchor_issues(&reply.content, chunk).map_err(|err| {
            tracing::warn!(
                chunk_index = idx,
                total_chunks,
                error = %err,
                raw_reply = %reply.content,
                "Pass 2 LLM returned malformed JSON"
            );
            emit_pass2_chunk(
                &app,
                Pass2ChunkEvent {
                    chunk_index: idx + 1,
                    total_chunks,
                    issues: Vec::new(),
                    done: true,
                    cancelled: false,
                },
            );
            format!(
                "Deep Pass chunk {}/{total_chunks} returned invalid JSON: {err}",
                idx + 1
            )
        })?;
        let merged = filter_pass2_against_locked_pass1(&locked_pass1_spans, anchored);
        all_issues.extend(merged.clone());

        emit_pass2_chunk(
            &app,
            Pass2ChunkEvent {
                chunk_index: idx + 1,
                total_chunks,
                issues: merged,
                done: idx + 1 == total_chunks,
                cancelled: false,
            },
        );
    }

    if total_chunks == 0 {
        emit_pass2_chunk(
            &app,
            Pass2ChunkEvent {
                chunk_index: 0,
                total_chunks: 0,
                issues: Vec::new(),
                done: true,
                cancelled: false,
            },
        );
    }

    Ok(all_issues)
}

/// Signals cooperative cancellation for any in-flight Pass 2 LLM review.
///
/// # Errors
///
/// Returns an error if the session mutex is poisoned.
#[tauri::command]
pub fn proofread_pass2_cancel(state: State<'_, AppState>) -> Result<(), String> {
    let session = state
        .proofread
        .lock()
        .map_err(|_| "ProofreadSessionState lock poisoned".to_string())?;
    if let Some(ref cancel) = session.pass2_cancel {
        cancel.cancel();
    }
    Ok(())
}

/// Applies accepted patches atomically to a file on disk (verifying `.wgb` SHA-256 and cleaning
/// up `.wgb`) or copies the resulting text to the system clipboard (with optional auto-paste).
///
/// # Errors
///
/// Returns an error on SHA-256 conflict, invalid patch spans, file I/O failure, or clipboard error.
#[tauri::command]
pub async fn proofread_apply_file(
    state: State<'_, AppState>,
    request: ProofreadApplyRequest,
) -> Result<String, String> {
    let auto_paste = {
        let cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.proofread.auto_paste_on_apply
    };

    if let Some(target_raw) = request.target_path {
        let target = PathBuf::from(target_raw);
        let proofread = Arc::clone(&state.proofread);
        let patches = request.patches;
        let edited_text = request.edited_text;
        let force = request.force_overwrite;
        let registry_path = wgb_registry_path();

        return tokio::task::spawn_blocking(move || {
            let mut session = proofread
                .lock()
                .map_err(|_| "ProofreadSessionState lock poisoned".to_string())?;

            let result_text = if let Some(wgb) = session.active_wgb.as_ref()
                && wgb.meta.source_path == target
                && !patches.is_empty()
            {
                apply_patches_to_file(wgb, &patches, force).map_err(|err| err.to_string())?
            } else if let Some(full) = edited_text {
                atomic_write_utf8(&target, &full)?;
                full
            } else {
                return Err("No patches or edited_text provided for file apply".to_string());
            };

            if let Some(wgb) = session.active_wgb.take()
                && let Err(err) = cleanup_wgb_session(&wgb.wgb_path, &registry_path)
            {
                tracing::warn!(
                    error = %err,
                    path = %wgb.wgb_path.display(),
                    "Failed to clean up .wgb backup after file apply"
                );
            }
            Ok(result_text)
        })
        .await
        .map_err(|err| format!("File apply worker join error: {err}"))?;
    }

    let text = request
        .edited_text
        .ok_or_else(|| "edited_text is required when applying to clipboard".to_string())?;
    state
        .clipboard
        .apply_fix(&text)
        .map_err(|err| err.to_string())?;

    if auto_paste {
        let hwnd = state.clipboard.last_source_hwnd();
        let _ = tokio::task::spawn_blocking(move || synthesize_ctrl_v(hwnd)).await;
    }
    Ok(text)
}

/// Closes the active Proofread Review session: cancels Pass 2, cleans up any staged `.wgb`,
/// and deterministically unloads the Tier 1.5 ONNX runtime (`0 B` retained).
///
/// # Errors
///
/// Returns an error if the session mutex is poisoned.
#[tauri::command]
pub fn proofread_close_session(state: State<'_, AppState>) -> Result<(), String> {
    let registry_path = wgb_registry_path();
    let mut session = state
        .proofread
        .lock()
        .map_err(|_| "ProofreadSessionState lock poisoned".to_string())?;
    if let Some(cancel) = session.pass2_cancel.take() {
        cancel.cancel();
    }
    if let Some(wgb) = session.active_wgb.take()
        && let Err(err) = cleanup_wgb_session(&wgb.wgb_path, &registry_path)
    {
        tracing::warn!(
            error = %err,
            path = %wgb.wgb_path.display(),
            "Failed to clean up .wgb backup on session close"
        );
    }
    session.ranker_runtime.unload();
    Ok(())
}

/// Polls the `.wgb` registry and recent document directories for orphaned crash-recovery backups.
///
/// # Errors
///
/// Returns an error if the registry poll fails or the worker thread fails to join.
#[tauri::command]
pub async fn proofread_poll_wgb_recovery() -> Result<Vec<WgbOrphan>, String> {
    let registry_path = wgb_registry_path();
    let current_pid = std::process::id();

    tokio::task::spawn_blocking(move || {
        poll_orphans_on_startup(&registry_path, &|pid| pid == current_pid)
            .map_err(|err| err.to_string())
    })
    .await
    .map_err(|err| format!("WGB orphan poll join error: {err}"))?
}

/// Resolves an orphaned `.wgb` backup (`restore_original`, `keep_live_and_resume`, or `discard_backup`).
///
/// # Errors
///
/// Returns an error if the `.wgb` file cannot be parsed or the resolution fails.
#[tauri::command]
pub async fn proofread_resolve_wgb_orphan(
    wgb_path: String,
    resolution: OrphanResolution,
) -> Result<Option<String>, String> {
    let path = PathBuf::from(wgb_path);
    let registry_path = wgb_registry_path();
    tokio::task::spawn_blocking(move || {
        let (meta, _body) = parse_wgb_file(&path).map_err(|err| err.to_string())?;
        let (live_exists, live_matches_original) = match std::fs::read(&meta.source_path) {
            Ok(bytes) => (true, sha256_hex(&bytes) == meta.sha256_original),
            Err(_) => (false, false),
        };
        let orphan = WgbOrphan {
            wgb_path: path,
            meta,
            live_exists,
            live_matches_original,
        };
        resolve_orphan(&orphan, resolution, &registry_path).map_err(|err| err.to_string())
    })
    .await
    .map_err(|err| format!("WGB resolve join error: {err}"))?
}

/// Payload returned when opening a local UTF-8 document via native dialog or drag-and-drop.
#[derive(Debug, Clone, Serialize)]
pub struct ProofreadOpenedFile {
    /// Absolute filesystem path to the opened document.
    pub path: String,
    /// Decoded UTF-8 file contents.
    pub text: String,
}

/// Opens a native OS file picker and reads the chosen UTF-8 document along with its real path.
///
/// # Errors
///
/// Returns an error if the dialog is unsupported on the current platform or the file is not valid UTF-8.
#[tauri::command]
pub async fn proofread_pick_open_file() -> Result<Option<ProofreadOpenedFile>, String> {
    tokio::task::spawn_blocking(move || -> Result<Option<ProofreadOpenedFile>, String> {
        #[cfg(windows)]
        let selected = {
            use crate::win32_ffi::pick_open_file_dialog;
            pick_open_file_dialog("Open Document for Proofread")
        };
        #[cfg(not(windows))]
        let selected: Option<PathBuf> = None;

        let Some(path) = selected else {
            return Ok(None);
        };
        let text = std::fs::read_to_string(&path)
            .map_err(|err| format!("Failed to read UTF-8 file '{}': {err}", path.display()))?;
        Ok(Some(ProofreadOpenedFile {
            path: path.to_string_lossy().to_string(),
            text,
        }))
    })
    .await
    .map_err(|err| format!("Open file dialog join error: {err}"))?
}

/// Reads a local UTF-8 document from a native filesystem path (used by OS drag-and-drop).
///
/// # Errors
///
/// Returns an error if the file cannot be read as UTF-8.
#[tauri::command]
pub async fn proofread_read_file_path(path: String) -> Result<ProofreadOpenedFile, String> {
    let pb = PathBuf::from(path);
    tokio::task::spawn_blocking(move || -> Result<ProofreadOpenedFile, String> {
        let text = std::fs::read_to_string(&pb)
            .map_err(|err| format!("Failed to read UTF-8 file '{}': {err}", pb.display()))?;
        Ok(ProofreadOpenedFile {
            path: pb.to_string_lossy().to_string(),
            text,
        })
    })
    .await
    .map_err(|err| format!("Read file worker join error: {err}"))?
}

/// Opens a native OS Save As dialog and writes `text` atomically to the selected path.
///
/// # Errors
///
/// Returns an error if writing or renaming the destination file fails.
#[tauri::command]
pub async fn proofread_pick_save_file(
    default_name: String,
    text: String,
) -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(move || -> Result<Option<String>, String> {
        #[cfg(windows)]
        let selected = {
            use crate::win32_ffi::pick_save_file_dialog;
            pick_save_file_dialog("Save Proofread Document As", &default_name)
        };
        #[cfg(not(windows))]
        let selected: Option<PathBuf> = {
            let _ = &default_name;
            None
        };

        let Some(path) = selected else {
            return Ok(None);
        };
        atomic_write_utf8(&path, &text)?;
        Ok(Some(path.to_string_lossy().to_string()))
    })
    .await
    .map_err(|err| format!("Save file dialog join error: {err}"))?
}

fn atomic_write_utf8(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_extension("wg.tmp");
    std::fs::write(&tmp, text.as_bytes())
        .map_err(|err| format!("Failed to write '{}': {err}", tmp.display()))?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Failed to replace '{}': {err}", path.display()));
    }
    Ok(())
}

fn char_idx_to_byte(text: &str, char_idx: usize) -> usize {
    text.char_indices()
        .nth(char_idx)
        .map_or(text.len(), |(byte_idx, _)| byte_idx)
}

fn byte_to_char_idx(text: &str, byte_idx: usize) -> usize {
    let clamped = byte_idx.min(text.len());
    text.get(..clamped).map_or(0, |s| s.chars().count())
}

fn build_hotfix_proofread_report(report: &LexicalReport) -> ProofreadReport {
    let issues: Vec<ProofreadIssue> = report
        .issues
        .iter()
        .enumerate()
        .map(|(id, issue)| {
            let gate = evaluate_early_exit(
                &issue.original,
                &issue.kind,
                issue.is_oov,
                &issue.candidate_features,
            );
            ProofreadIssue {
                id,
                block_id: 0,
                start_byte: char_idx_to_byte(&report.original, issue.start),
                end_byte: char_idx_to_byte(&report.original, issue.end),
                original: issue.original.clone(),
                suggestion: issue.suggestion.clone(),
                alternatives: issue.alternatives.clone(),
                category: issue.kind.clone(),
                message: issue.message.clone(),
                origin: IssueOrigin::Tier1,
                rank_note: None,
                fast_resolved: gate.fast_exit,
                auth_tier: if gate.fast_exit {
                    AuthorizationTier::AutoCorrect
                } else {
                    AuthorizationTier::Suggest
                },
                candidate_features: issue.candidate_features.clone(),
            }
        })
        .collect();
    ProofreadReport {
        blocks: vec![ParagraphBlock {
            id: 0,
            start_byte: 0,
            end_byte: report.original.len(),
            prose_score: 1.0,
            kind: ParagraphKind::Prose,
            manual_override: None,
            masked_spans: Vec::new(),
            skip_reason: None,
        }],
        issues,
        elapsed_ms: 0,
        prose_word_count: report.original.split_whitespace().count(),
        skipped_block_count: 0,
        confusable_probes_truncated: false,
    }
}

fn apply_hotfix_ranked_issues(report: &mut LexicalReport, ranked: &ProofreadReport) {
    let orig_by_span: HashMap<(usize, usize), LexicalIssue> = std::mem::take(&mut report.issues)
        .into_iter()
        .map(|issue| ((issue.start, issue.end), issue))
        .collect();
    let mut merged = Vec::with_capacity(ranked.issues.len());
    for pr_issue in &ranked.issues {
        let start = byte_to_char_idx(&report.original, pr_issue.start_byte);
        let end = byte_to_char_idx(&report.original, pr_issue.end_byte);
        if let Some(mut existing) = orig_by_span.get(&(start, end)).cloned() {
            existing.suggestion.clone_from(&pr_issue.suggestion);
            existing.alternatives.clone_from(&pr_issue.alternatives);
            if let Some(note) = &pr_issue.rank_note {
                existing.message.clone_from(note);
            }
            merged.push(existing);
        } else {
            merged.push(LexicalIssue {
                start,
                end,
                original: pr_issue.original.clone(),
                suggestion: pr_issue.suggestion.clone(),
                message: pr_issue
                    .rank_note
                    .clone()
                    .unwrap_or_else(|| pr_issue.message.clone()),
                kind: pr_issue.category.clone(),
                alternatives: pr_issue.alternatives.clone(),
                is_oov: false,
                candidate_features: pr_issue.candidate_features.clone(),
            });
        }
    }
    merged.sort_by_key(|issue| (issue.start, issue.end));
    let mut corrected_chars: Vec<char> = report.original.chars().collect();
    for issue in merged.iter().rev() {
        if issue.end <= corrected_chars.len() && issue.start <= issue.end {
            let repl: Vec<char> = issue.suggestion.chars().collect();
            corrected_chars.splice(issue.start..issue.end, repl);
        }
    }
    report.corrected = corrected_chars.into_iter().collect();
    report.issues = merged;
    report.smart_ranked = true;
}

/// Routes multi-word Hot-Fix clipboard reports through Stage 2 (`gate.rs`) and Stage 3–4
/// Tier 1.5 ONNX + `short_gloss` fusion (including contextual homophone probing) when
/// Smart Ranking and Hot-Fix Stage 1.5 are enabled and a ranker model is installed locally.
pub(crate) fn rerank_hotfix_report(app: &AppHandle, report: &mut LexicalReport) {
    if report.tier_used != 2 {
        return;
    }
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let mut sr_cfg = match state.config.lock() {
        Ok(cfg) => cfg.proofread.smart_ranking.clone(),
        Err(_) => return,
    };
    sr_cfg.model_id = normalize_ranker_model_id(&sr_cfg.model_id);
    if !sr_cfg.enabled || !sr_cfg.rank_hotfix || !sr_cfg.rank_selection_pills {
        return;
    }
    let Some(kind) = resolve_model_kind(&sr_cfg.model_id) else {
        return;
    };
    let models_root = ranker_models_root(&resolve_data_dir());
    let Ok(model_dir) = model_dir_for(&models_root, &sr_cfg.model_id) else {
        return;
    };
    if resolve_onnx_runtime_dll_path().is_none() || validate_onnx_bundle(&model_dir).is_err() {
        return;
    }

    let mut pr_report = build_hotfix_proofread_report(report);
    let gloss_words: Vec<String> = pr_report
        .issues
        .iter()
        .filter(|i| !i.fast_resolved && i.alternatives.len() > 1)
        .flat_map(|i| {
            i.alternatives
                .iter()
                .take(5)
                .cloned()
                .chain(std::iter::once(i.original.clone()))
        })
        .collect();
    let (glosses, confusables_fst) = state
        .lexical
        .lock()
        .ok()
        .map(|eng| {
            (
                eng.lookup_short_gloss_batch(&gloss_words),
                eng.confusables_fst(),
            )
        })
        .unwrap_or_default();

    let Ok(mut session) = state.proofread.lock() else {
        return;
    };
    if let Err(err) = session
        .ranker_runtime
        .load_from_dir(&sr_cfg.model_id, kind, &model_dir)
    {
        tracing::debug!(error = %err, "Hot-fix Tier 1.5 skipped (model load failed)");
        return;
    }
    let Some(backend) = session.ranker_runtime.backend() else {
        return;
    };
    let cancel = CancelToken::new();
    let confusable_lookup = |word: &str| -> Vec<String> {
        confusables_fst
            .as_deref()
            .map(|fst| crate::lexical::lookup_confusable_partners(fst, word))
            .unwrap_or_default()
    };
    let ctx = SmartRankContext {
        config: &sr_cfg,
        cancel: &cancel,
        glosses: Some(&glosses),
        confusables: confusables_fst
            .as_ref()
            .map(|_| &confusable_lookup as &dyn Fn(&str) -> Vec<String>),
    };
    let Ok(applied) = apply_smart_ranking(&report.original, &mut pr_report, backend, &ctx, |_| {})
    else {
        return;
    };
    if applied > 0 || pr_report.issues.len() != report.issues.len() {
        apply_hotfix_ranked_issues(report, &pr_report);
    }
}

/// On-demand Stage 1.5 ONNX Smart Ranking for the Hot-Fix floating bubble.
///
/// Reranks ambiguous candidates and probes contextual homophones on multi-word Hot-Fix clips
/// without invoking the full Pass 2 / Smart Fix LLM.
#[tauri::command]
pub async fn hotfix_smart_rank(
    state: State<'_, AppState>,
    mut report: LexicalReport,
) -> Result<LexicalReport, String> {
    if !report.original.trim().contains(char::is_whitespace) {
        return Err(
            "Stage 1.5 Smart Rank needs surrounding sentence context (2+ words); single words use phonetic ranking or Smart Fix."
                .to_string(),
        );
    }
    let mut sr_cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?
        .proofread
        .smart_ranking
        .clone();
    sr_cfg.model_id = normalize_ranker_model_id(&sr_cfg.model_id);
    sr_cfg.enabled = true;
    sr_cfg.rank_selection_pills = true;

    let kind = resolve_model_kind(&sr_cfg.model_id)
        .ok_or_else(|| format!("Unknown ranker model '{}'", sr_cfg.model_id))?;
    let models_root = ranker_models_root(&resolve_data_dir());
    let model_dir = model_dir_for(&models_root, &sr_cfg.model_id).map_err(|e| e.to_string())?;
    if resolve_onnx_runtime_dll_path().is_none() || validate_onnx_bundle(&model_dir).is_err() {
        return Err(
            "Smart Ranking model is not installed yet — enable Tier 1.5 Smart Ranking in Settings → Proofread first."
                .to_string(),
        );
    }

    let proofread = Arc::clone(&state.proofread);
    let lexical = Arc::clone(&state.lexical);

    tokio::task::spawn_blocking(move || {
        let started = std::time::Instant::now();
        let mut pr_report = build_hotfix_proofread_report(&report);
        let gloss_words: Vec<String> = pr_report
            .issues
            .iter()
            .filter(|i| !i.fast_resolved && i.alternatives.len() > 1)
            .flat_map(|i| {
                i.alternatives
                    .iter()
                    .take(5)
                    .cloned()
                    .chain(std::iter::once(i.original.clone()))
            })
            .collect();
        let (glosses, confusables_fst) = lexical
            .lock()
            .ok()
            .map(|eng| {
                (
                    eng.lookup_short_gloss_batch(&gloss_words),
                    eng.confusables_fst(),
                )
            })
            .unwrap_or_default();

        let mut session = proofread
            .lock()
            .map_err(|_| "ProofreadSessionState lock poisoned".to_string())?;
        session
            .ranker_runtime
            .load_from_dir(&sr_cfg.model_id, kind, &model_dir)
            .map_err(|err| err.to_string())?;
        let Some(backend) = session.ranker_runtime.backend() else {
            return Err("Ranker runtime failed to initialize".to_string());
        };
        let cancel = CancelToken::new();
        let confusable_lookup = |word: &str| -> Vec<String> {
            confusables_fst
                .as_deref()
                .map(|fst| crate::lexical::lookup_confusable_partners(fst, word))
                .unwrap_or_default()
        };
        let ctx = SmartRankContext {
            config: &sr_cfg,
            cancel: &cancel,
            glosses: Some(&glosses),
            confusables: confusables_fst
                .as_ref()
                .map(|_| &confusable_lookup as &dyn Fn(&str) -> Vec<String>),
        };
        apply_smart_ranking(&report.original, &mut pr_report, backend, &ctx, |_| {})
            .map_err(|err| err.to_string())?;
        apply_hotfix_ranked_issues(&mut report, &pr_report);
        report.elapsed_micros = started.elapsed().as_micros();
        Ok(report)
    })
    .await
    .map_err(|err| format!("Hot-Fix Smart Rank worker join error: {err}"))?
}

fn stage_file_backup_if_needed(
    proofread: &std::sync::Mutex<ProofreadSessionState>,
    raw_path: &str,
    registry_path: &std::path::Path,
) -> Result<(bool, Option<String>, Option<String>), String> {
    let path = PathBuf::from(raw_path);
    let mut session = proofread
        .lock()
        .map_err(|_| "ProofreadSessionState lock poisoned".to_string())?;
    let same_file = session
        .active_wgb
        .as_ref()
        .is_some_and(|w| w.meta.source_path == path);
    let wgb_path = if same_file {
        session
            .active_wgb
            .as_ref()
            .map(|w| w.wgb_path.display().to_string())
    } else {
        if let Some(old) = session.active_wgb.take()
            && let Err(err) = cleanup_wgb_session(&old.wgb_path, registry_path)
        {
            tracing::warn!(
                error = %err,
                path = %old.wgb_path.display(),
                "Failed to clean up prior .wgb backup before staging new file"
            );
        }
        let (staged, _contents) =
            stage_wgb_backup(&path, registry_path).map_err(|err| err.to_string())?;
        let p = staged.wgb_path.display().to_string();
        session.active_wgb = Some(staged);
        Some(p)
    };
    let doc_dir = path.parent().map(|p| p.display().to_string());
    Ok((wgb_path.is_some(), wgb_path, doc_dir))
}

fn record_recent_doc_dir(recent: &mut Vec<String>, dir: String) {
    recent.retain(|existing| !existing.eq_ignore_ascii_case(&dir));
    recent.insert(0, dir);
    recent.truncate(MAX_RECENT_DOC_DIRS);
}
