/*
######################################################
||                                                  ||
||  File:       chat.rs                             ||
||  Abstract:   Chat completion & MCP loop.         ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Chat completion loop and multi-turn MCP tool execution.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::time::Instant;

use serde_json::{Value, json};

use crate::expressive_tts::{
    PROSODY_SYSTEM_PROMPT_ADDENDUM, sanitize_truncated_reply, strip_emotion_tags,
};
use crate::sidecar::{
    ChatReply, LlmReplyMetrics, RemoteModelInfo, RoutedToolCall, SidecarError, SidecarSupervisor,
    ToolCallRecord, log_tool_call, make_tool_record,
};

impl SidecarSupervisor {
    /// Rewrites or fixes `text` using the configured LLM provider with tool calling disabled.
    ///
    /// # Errors
    ///
    /// Returns an error if `text` is empty, reading sidecar config fails, the LLM request fails,
    /// or the model returns an empty correction.
    pub async fn smart_fix(&self, text: &str) -> Result<String, SidecarError> {
        let trimmed_start = text.trim_start();
        let leading_ws = text
            .get(..text.len() - trimmed_start.len())
            .unwrap_or_default();
        let trimmed = trimmed_start.trim_end();
        if trimmed.is_empty() {
            return Err(SidecarError::InvalidInput("Nothing to fix".to_string()));
        }
        let trailing_ws = trimmed_start.get(trimmed.len()..).unwrap_or_default();
        let sys = "Correct spelling, phonetic typos, and grammar in the user's text. Preserve original intent, tone, and formatting. Reply with ONLY the corrected text, with no explanation or surrounding quotes.";
        let reply = self.complete_messages(trimmed, sys, false, false).await?;
        let cleaned = reply.content.trim().trim_matches('"').trim();
        if cleaned.is_empty() {
            return Err(SidecarError::Http(
                "LLM returned an empty correction".to_string(),
            ));
        }
        Ok(format!("{leading_ws}{cleaned}{trailing_ws}"))
    }

    /// Runs a multi-turn chat completion for `prompt` and `system_prompt` with active MCP tools enabled.
    ///
    /// # Errors
    ///
    /// Returns an error if reading config fails, the sidecar or remote HTTP request fails,
    /// or the tool-calling loop exceeds the maximum turn limit.
    pub async fn chat_completion(
        &self,
        prompt: &str,
        system_prompt: &str,
        expressive_prosody: bool,
    ) -> Result<ChatReply, SidecarError> {
        self.complete_messages(prompt, system_prompt, true, expressive_prosody)
            .await
    }

    /// Runs a single-turn LLM completion with MCP tools disabled for runtime benchmarking.
    ///
    /// # Errors
    ///
    /// Returns an error if reading config fails or the sidecar/remote HTTP request fails.
    pub async fn bench_completion(
        &self,
        prompt: &str,
        system_prompt: &str,
        expressive_prosody: bool,
    ) -> Result<ChatReply, SidecarError> {
        self.complete_messages_with_options(
            prompt,
            system_prompt,
            false,
            expressive_prosody,
            Some(1536),
            true,
        )
        .await
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "Internal chat wrapper passes distinct tool-routing and prosody flags"
    )]
    async fn complete_messages(
        &self,
        prompt: &str,
        system_prompt: &str,
        allow_tools: bool,
        expressive_prosody: bool,
    ) -> Result<ChatReply, SidecarError> {
        self.complete_messages_with_options(
            prompt,
            system_prompt,
            allow_tools,
            expressive_prosody,
            None,
            false,
        )
        .await
    }

    #[expect(
        clippy::too_many_arguments,
        clippy::fn_params_excessive_bools,
        reason = "Internal completion helper keeps flat tracing::instrument fields"
    )]
    #[tracing::instrument(
        skip(self, prompt, system_prompt),
        fields(allow_tools, expressive_prosody, bench_mode)
    )]
    async fn complete_messages_with_options(
        &self,
        prompt: &str,
        system_prompt: &str,
        allow_tools: bool,
        expressive_prosody: bool,
        min_max_tokens: Option<u32>,
        bench_mode: bool,
    ) -> Result<ChatReply, SidecarError> {
        let cfg = self.config_snapshot()?;
        if allow_tools
            && cfg.mcp.enabled
            && let Some((tool_name, args)) = parse_direct_tool_intent(prompt)
            && cfg.mcp.is_tool_enabled(&tool_name)
        {
            let t0 = Instant::now();
            let allow_web = self.is_allow_web();
            let res = self
                .mcp_executor
                .invoke_direct(&tool_name, &args, allow_web)
                .await;
            let rec = make_tool_record(
                "direct_router",
                &tool_name,
                &args,
                t0.elapsed().as_millis(),
                &res,
            );
            log_tool_call(&rec);
            let out = res?;
            if allow_tools
                && self.is_persist_context()
                && let Ok(mut hist) = self.chat_history.lock()
            {
                hist.push((prompt.to_string(), out.clone()));
                if hist.len() > 3 {
                    let excess = hist.len() - 3;
                    hist.drain(0..excess);
                }
            }
            return Ok(ChatReply {
                content: out,
                tts_content: None,
                used_mcp_tools: true,
                tool_calls: vec![rec],
                resolved_model: None,
                metrics: None,
            });
        }

        self.ensure_started().await?;
        self.touch_activity();

        let remote_cfg = cfg.llm.active_remote_config();
        let remote_auth = match remote_cfg {
            Some((_, remote)) => Some(remote.resolve_api_key()?.0),
            None => None,
        };
        let url = match remote_cfg {
            Some((_, remote)) => {
                format!("{}/chat/completions", remote.base_url.trim_end_matches('/'))
            }
            None => format!("{}/v1/chat/completions", self.endpoint_base()),
        };
        let base_max_tokens = match remote_cfg {
            Some((_, remote)) => remote.max_tokens.clamp(128, 8192),
            None => cfg.llm.max_tokens.clamp(128, 8192),
        };
        let max_tokens = min_max_tokens.map_or(base_max_tokens, |floor| base_max_tokens.max(floor));

        let (tools_schema, tool_routes, tool_summaries) = if allow_tools && cfg.mcp.enabled {
            self.mcp_executor.discover_tools(&cfg).await?
        } else {
            (Value::Null, HashMap::new(), Vec::new())
        };

        let mut full_system_prompt = system_prompt.trim().to_string();
        if allow_tools && !tool_summaries.is_empty() {
            let tool_list = tool_summaries
                .iter()
                .map(|(name, desc)| format!("- {name}: {desc}"))
                .collect::<Vec<_>>()
                .join("\n");
            let _ = write!(
                full_system_prompt,
                "\n\nAvailable MCP tools (call them when helpful):\n{tool_list}"
            );
        }
        if expressive_prosody {
            full_system_prompt.push_str(PROSODY_SYSTEM_PROMPT_ADDENDUM);
        }

        let mut messages = vec![json!({ "role": "system", "content": full_system_prompt })];
        if allow_tools
            && self.is_persist_context()
            && let Ok(hist) = self.chat_history.lock()
        {
            // Estimate prompt token budget (~3 chars/token) and drop oldest turns if needed
            // so accumulated chat history never overflows local llama-server n_ctx.
            let prompt_budget_tokens = if remote_cfg.is_none() {
                cfg.llm
                    .ctx_size
                    .max(8192)
                    .saturating_sub(max_tokens)
                    .max(1024) as usize
            } else {
                16_384
            };
            let fixed_chars = full_system_prompt.len() + prompt.len() + 1200;
            let max_hist_chars = prompt_budget_tokens
                .saturating_mul(3)
                .saturating_sub(fixed_chars);
            let mut kept: Vec<(&str, &str)> = Vec::new();
            let mut used_chars = 0usize;
            for (u, a) in hist.iter().rev() {
                let pair_chars = u.len() + a.len() + 32;
                if used_chars + pair_chars > max_hist_chars {
                    break;
                }
                used_chars += pair_chars;
                kept.push((u.as_str(), a.as_str()));
            }
            for (u, a) in kept.into_iter().rev() {
                messages.push(json!({ "role": "user", "content": u }));
                if expressive_prosody || !a.contains("[<") {
                    messages.push(json!({ "role": "assistant", "content": a }));
                } else {
                    let stripped = strip_emotion_tags(a);
                    messages.push(json!({ "role": "assistant", "content": stripped }));
                }
            }
        }
        messages.push(json!({ "role": "user", "content": prompt }));

        let mut used_mcp_tools = false;
        let mut recorded_calls: Vec<ToolCallRecord> = Vec::new();
        let has_tools = tools_schema.as_array().is_some_and(|a| !a.is_empty());

        let (temperature, top_p, top_k) = match remote_cfg {
            Some((_, remote)) => (
                remote.temperature.clamp(0.0, 2.0),
                remote.top_p.clamp(0.05, 1.0),
                remote.top_k.clamp(1, 200),
            ),
            None => (
                cfg.llm.temperature.clamp(0.0, 2.0),
                cfg.llm.top_p.clamp(0.05, 1.0),
                cfg.llm.top_k.clamp(1, 200),
            ),
        };

        for turn in 0..5 {
            tracing::debug!(turn, "Starting LLM chat turn");
            let mut body = json!({
                "messages": messages
            });
            if let Some((prov_name, remote)) = remote_cfg {
                body["model"] = json!(remote.model);
                body["max_tokens"] = json!(max_tokens);
                if !is_sampling_omitted(prov_name, &remote.model) {
                    let eff_temp = if allow_tools || prov_name == "gemini" {
                        temperature
                    } else {
                        0.1
                    };
                    body["temperature"] = json!(eff_temp);
                    body["top_p"] = json!(top_p);
                    // OpenRouter and Agnes AI support top_k; Gemini's OpenAI-compat layer rejects top_k
                    if matches!(prov_name, "openrouter" | "agnes") {
                        body["top_k"] = json!(top_k);
                    }
                }
            } else {
                let model_lc = cfg.llm.model_filename.to_ascii_lowercase();
                let repeat_penalty = local_model_repeat_penalty(&model_lc);
                body["temperature"] = json!(if allow_tools { temperature } else { 0.1 });
                body["top_p"] = json!(top_p);
                body["top_k"] = json!(top_k);
                body["repeat_penalty"] = json!(repeat_penalty);
                body["max_tokens"] = json!(max_tokens);
                if !cfg.llm.thinking_enabled
                    || bench_mode
                    || should_disable_local_thinking(&model_lc, allow_tools)
                {
                    body["chat_template_kwargs"] = json!({ "enable_thinking": false });
                }
            }

            if turn < 4 && has_tools {
                body["tools"] = tools_schema.clone();
                body["tool_choice"] = json!("auto");
            }

            let empty_headers = HashMap::new();
            let extra_headers = remote_cfg.map_or(&empty_headers, |(_, r)| &r.extra_headers);
            let resp = self
                .llm_transport
                .post_json(&url, remote_auth.as_deref(), extra_headers, &body)
                .await?;

            let status = resp.status;
            if !status.is_success() {
                let txt = resp.body;
                if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                    let wait_hint = resp
                        .retry_after
                        .map(|r| format!(" (retry after: {r})"))
                        .unwrap_or_default();
                    return Err(SidecarError::Http(format!(
                        "Rate limit reached (HTTP 429){wait_hint}: {txt}"
                    )));
                }
                if status == reqwest::StatusCode::NOT_FOUND
                    && remote_cfg.is_some_and(|(p, _)| p == "openrouter")
                    && txt.to_ascii_lowercase().contains("data policy")
                    && !txt.to_ascii_lowercase().contains("guardrail")
                {
                    return Err(SidecarError::Http(format!(
                        "OpenRouter 404 data-policy error: {txt}. Enable free-model prompt policy at https://openrouter.ai/settings/privacy"
                    )));
                }
                return Err(SidecarError::Http(format!(
                    "LLM endpoint returned {status}: {txt}"
                )));
            }

            let content_type = resp.content_type;
            let raw_body = resp.body;
            if raw_body.trim().is_empty() {
                return Err(SidecarError::Http(format!(
                    "LLM endpoint returned empty response body (HTTP {status}, content-type={content_type})"
                )));
            }
            let val: Value = serde_json::from_str(&raw_body).map_err(|e| {
                let preview: String = raw_body.trim().chars().take(240).collect();
                SidecarError::Json(format!(
                    "Invalid JSON from LLM endpoint (HTTP {status}, content-type={content_type}, {} bytes): {e}. Preview: {preview}",
                    raw_body.len()
                ))
            })?;
            self.touch_activity();

            let resolved_model = val["model"].as_str().map(String::from);
            let reply_metrics = extract_reply_metrics(&val);
            let msg = &val["choices"][0]["message"];
            let tool_calls = msg["tool_calls"].as_array().cloned().unwrap_or_default();

            if tool_calls.is_empty() {
                let raw_content = extract_message_content(msg);
                if raw_content.is_empty()
                    && val["choices"][0]["finish_reason"].as_str() == Some("length")
                {
                    return Err(SidecarError::Http(format!(
                        "Model exhausted max_tokens ({max_tokens}) before producing visible output (likely during reasoning). Increase max_tokens in Settings -> LLM & Models."
                    )));
                }
                let (display_content, tts_content, history_content) = if expressive_prosody {
                    let sanitized = sanitize_truncated_reply(&raw_content);
                    let clean = strip_emotion_tags(&sanitized);
                    if sanitized.is_empty() {
                        (raw_content.clone(), None, raw_content)
                    } else {
                        (clean, Some(sanitized.clone()), sanitized)
                    }
                } else if raw_content.contains("[<") {
                    let clean = strip_emotion_tags(&raw_content);
                    (clean.clone(), None, clean)
                } else {
                    (raw_content.clone(), None, raw_content)
                };
                if allow_tools
                    && self.is_persist_context()
                    && let Ok(mut hist) = self.chat_history.lock()
                {
                    hist.push((prompt.to_string(), history_content));
                    if hist.len() > 3 {
                        let excess = hist.len() - 3;
                        hist.drain(0..excess);
                    }
                }
                return Ok(ChatReply {
                    content: display_content,
                    tts_content,
                    used_mcp_tools,
                    tool_calls: recorded_calls,
                    resolved_model,
                    metrics: reply_metrics,
                });
            }

            used_mcp_tools = true;
            messages.push(msg.clone());

            for (idx, tc) in tool_calls.iter().enumerate() {
                let call_id = tc["id"]
                    .as_str()
                    .map_or_else(|| format!("call_{}", idx + 1), String::from);
                let fn_name = tc["function"]["name"].as_str().unwrap_or("");
                let parsed_args: Value = match &tc["function"]["arguments"] {
                    Value::String(raw_args) => {
                        let trimmed = raw_args.trim();
                        if trimmed.is_empty() {
                            json!({})
                        } else {
                            serde_json::from_str(trimmed).map_err(|e| {
                                SidecarError::Json(format!(
                                    "LLM emitted invalid JSON arguments for tool '{fn_name}': {e}"
                                ))
                            })?
                        }
                    }
                    Value::Object(_) => tc["function"]["arguments"].clone(),
                    Value::Null => json!({}),
                    other @ (Value::Bool(_) | Value::Number(_) | Value::Array(_)) => {
                        return Err(SidecarError::InvalidInput(format!(
                            "LLM emitted unexpected arguments type for tool '{fn_name}': {other}"
                        )));
                    }
                };
                validate_tool_call_args(fn_name, &parsed_args)?;

                let (cmd, args) = tool_routes.get(fn_name).ok_or_else(|| {
                    SidecarError::Mcp(format!(
                        "LLM requested unknown or disabled MCP tool '{fn_name}'"
                    ))
                })?;
                let t0 = Instant::now();
                let res = self
                    .mcp_executor
                    .invoke_routed(RoutedToolCall {
                        cmd: cmd.clone(),
                        cmd_args: args.clone(),
                        tool_name: fn_name.to_string(),
                        tool_args: parsed_args.clone(),
                        turn,
                    })
                    .await;
                let rec = make_tool_record(
                    "llm_tool_call",
                    fn_name,
                    &parsed_args,
                    t0.elapsed().as_millis(),
                    &res,
                );
                log_tool_call(&rec);
                recorded_calls.push(rec);
                let tool_output = match res {
                    Ok(out) => out,
                    Err(err_msg) => format!("Tool error: {err_msg}"),
                };
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call_id,
                    "content": tool_output
                }));
            }
        }

        Err(SidecarError::Mcp(
            "Exceeded maximum MCP tool call turns".to_string(),
        ))
    }

    /// Fetches available models from a remote OpenAI-compatible `provider` endpoint.
    ///
    /// # Errors
    ///
    /// Returns an error if `provider` is unknown, the base URL or API key is missing,
    /// the HTTP request fails, or the response JSON cannot be parsed.
    #[expect(
        clippy::too_many_arguments,
        clippy::fn_params_excessive_bools,
        reason = "Matches Tauri IPC list_remote_models command arguments directly"
    )]
    pub async fn list_remote_models(
        &self,
        provider: &str,
        base_url: Option<&str>,
        api_key: Option<&str>,
        free_only: bool,
        chat_only: bool,
    ) -> Result<Vec<RemoteModelInfo>, SidecarError> {
        let cfg = self.config_snapshot()?;
        let clean_provider = provider.trim().to_ascii_lowercase();
        let remote = match clean_provider.as_str() {
            "openrouter" => &cfg.llm.openrouter,
            "agnes" => &cfg.llm.agnes,
            "gemini" => &cfg.llm.gemini,
            other => {
                return Err(SidecarError::InvalidInput(format!(
                    "Cannot list remote models for provider '{other}' (expected 'openrouter', 'agnes', or 'gemini')"
                )));
            }
        };

        let base = base_url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| remote.base_url.trim())
            .trim_end_matches('/');
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            return Err(SidecarError::InvalidInput(format!(
                "Invalid base_url '{base}': must start with http:// or https://"
            )));
        }

        let auth_key = api_key
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| remote.resolve_api_key().ok().map(|(k, _)| k));

        let url = format!("{base}/models");
        let resp = self
            .llm_transport
            .get_json(&url, auth_key.as_deref(), &remote.extra_headers)
            .await?;
        if !resp.status.is_success() {
            return Err(SidecarError::Http(format!(
                "Model list endpoint returned {}: {}",
                resp.status, resp.body
            )));
        }

        let val: Value = serde_json::from_str(&resp.body)
            .map_err(|e| SidecarError::Json(format!("Invalid JSON from {url}: {e}")))?;
        parse_remote_models_json(&val, &clean_provider, free_only, chat_only)
    }
}

pub fn is_sampling_omitted(provider: &str, model: &str) -> bool {
    if !provider.eq_ignore_ascii_case("gemini") {
        return false;
    }
    let bare = model
        .trim()
        .strip_prefix("models/")
        .unwrap_or_else(|| model.trim());
    let m = bare.to_ascii_lowercase();
    m.starts_with("gemini-3.6")
        || m.starts_with("gemini-3.8")
        || m.starts_with("gemini-3.9")
        || m.starts_with("gemini-4")
}

/// Returns the model-specific `repeat_penalty` tuned for local sub-3B GGUF architectures.
fn local_model_repeat_penalty(model_lc: &str) -> f32 {
    if model_lc.contains("lfm3") || model_lc.contains("lfm-3") {
        1.1
    } else if model_lc.contains("qwen2.5") || model_lc.contains("qwen-2.5") {
        1.05
    } else {
        // Gemma 4 (PLE) and Granite 4.2 degrade under high repetition penalties.
        1.0
    }
}

/// Disables `<think>` reasoning overhead on fast non-tool local calls (`smart_fix`) for
/// reasoning-capable compact models (`qwen3.5`, `granite-4.2`, `lfm3`).
fn should_disable_local_thinking(model_lc: &str, allow_tools: bool) -> bool {
    if allow_tools {
        return false;
    }
    model_lc.contains("qwen3.5")
        || model_lc.contains("qwen-3.5")
        || model_lc.contains("granite-4.2")
        || model_lc.contains("granite4.2")
        || model_lc.contains("lfm3")
        || model_lc.contains("lfm-3")
}

fn is_chat_compatible_model(id: &str) -> bool {
    const NON_CHAT_MARKERS: &[&str] = &[
        "embedding",
        "whisper",
        "transcribe",
        "tts-",
        "dall-e",
        "imagen",
        "veo",
        "lyria",
        "banana",
        "genie",
        "aqa",
        "gpt-image",
        "chatgpt-image",
        "agnes-image",
        "agnes-video",
        "moderation",
        "-codex",
        "codex-",
        "computer-use",
        "deep-research",
        "realtime",
        "gpt-live",
        "gpt-audio",
        "sora",
        "babbage",
        "davinci",
    ];
    let lower = id.trim().to_ascii_lowercase();
    if lower == "openrouter/free" {
        return true;
    }
    !NON_CHAT_MARKERS.iter().any(|m| lower.contains(m))
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "Matches remote model filter flags passed from list_remote_models"
)]
pub fn parse_remote_models_json(
    val: &Value,
    provider: &str,
    free_only: bool,
    chat_only: bool,
) -> Result<Vec<RemoteModelInfo>, SidecarError> {
    let data = val["data"]
        .as_array()
        .ok_or_else(|| SidecarError::Json("Model list JSON missing 'data' array".to_string()))?;

    let mut models: Vec<RemoteModelInfo> = Vec::new();
    let mut seen = HashSet::new();
    for item in data {
        let Some(raw_id) = item["id"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let id = if provider.eq_ignore_ascii_case("gemini") {
            raw_id.strip_prefix("models/").unwrap_or(raw_id)
        } else {
            raw_id
        };
        if chat_only && !is_chat_compatible_model(id) {
            continue;
        }
        if free_only && !id.ends_with(":free") && id != "openrouter/free" {
            continue;
        }
        if !seen.insert(id.to_string()) {
            continue;
        }
        let name = item["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id)
            .to_string();
        let supported_parameters = item["supported_parameters"].as_array().map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect::<Vec<_>>()
        });
        let dp = &item["default_parameters"];
        let default_temperature = dp["temperature"].as_f64().map(|v| v as f32);
        let default_top_p = dp["top_p"].as_f64().map(|v| v as f32);
        let default_top_k = dp["top_k"].as_u64().map(|v| v as u32);
        let max_completion_tokens = item["top_provider"]["max_completion_tokens"]
            .as_u64()
            .map(|v| v as u32);
        models.push(RemoteModelInfo {
            id: id.to_string(),
            name,
            supported_parameters,
            default_temperature,
            default_top_p,
            default_top_k,
            max_completion_tokens,
        });
    }

    models.sort_by_key(|a| a.id.to_ascii_lowercase());

    if provider.eq_ignore_ascii_case("openrouter") {
        models.retain(|m| m.id != "openrouter/free");
        models.insert(
            0,
            RemoteModelInfo {
                id: "openrouter/free".to_string(),
                name: "openrouter/free (Auto Router)".to_string(),
                supported_parameters: Some(vec![
                    "temperature".to_string(),
                    "top_p".to_string(),
                    "top_k".to_string(),
                    "max_tokens".to_string(),
                ]),
                default_temperature: None,
                default_top_p: None,
                default_top_k: None,
                max_completion_tokens: None,
            },
        );
    }

    Ok(models)
}

fn strip_think_blocks(raw: &str) -> String {
    let mut text = raw.to_string();
    while let Some(start) = text.find("<think>") {
        if let Some(rel_end) = text.get(start..).and_then(|s| s.find("</think>")) {
            let end = start + rel_end + "</think>".len();
            if end <= text.len() && text.is_char_boundary(end) {
                text.replace_range(start..end, "");
            } else {
                text.truncate(start);
                break;
            }
        } else {
            // Unclosed <think> block (cut off mid-reasoning): drop trailing thought.
            text.truncate(start);
            break;
        }
    }
    if let Some(close_idx) = text.rfind("</think>") {
        let after = close_idx + "</think>".len();
        if let Some(rest) = text.get(after..) {
            text = rest.to_string();
        }
    }
    text.trim().to_string()
}

fn extract_message_content(msg: &Value) -> String {
    let raw = match &msg["content"] {
        Value::String(s) => s.trim().to_string(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("")
            .trim()
            .to_string(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => String::new(),
    };
    strip_think_blocks(&raw)
}

fn strip_any_prefix<'a>(lower: &str, trimmed: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes
        .iter()
        .find(|prefix| lower.starts_with(*prefix))
        .map(|prefix| trimmed[prefix.len()..].trim())
        .filter(|rest| !rest.is_empty())
}

pub fn parse_direct_tool_intent(prompt: &str) -> Option<(String, Value)> {
    let trimmed = prompt.trim();
    let lower = trimmed.to_ascii_lowercase();

    if let Some(q) = strip_any_prefix(
        &lower,
        trimmed,
        &["wiki lookup ", "wiki search ", "wikipedia ", "wiki "],
    ) {
        return Some(("wiki_lookup".to_string(), json!({ "query": q })));
    }
    if let Some(w) = strip_any_prefix(
        &lower,
        trimmed,
        &[
            "web dict lookup ",
            "web dict ",
            "online dict ",
            "web_dict_lookup ",
        ],
    ) {
        return Some(("web_dict_lookup".to_string(), json!({ "word": w })));
    }
    if let Some(raw_w) = strip_any_prefix(
        &lower,
        trimmed,
        &[
            "dict lookup ",
            "dict ",
            "define ",
            "definition of ",
            "lookup ",
        ],
    ) {
        let w = raw_w.trim_end_matches(['?', '.', '!']);
        if !w.is_empty() && !w.contains(' ') {
            return Some(("dict_lookup".to_string(), json!({ "word": w })));
        }
    }
    if let Some(w) = strip_any_prefix(
        &lower,
        trimmed,
        &["add word ", "add to dict ", "user_dict_add "],
    ) {
        return Some(("user_dict_add".to_string(), json!({ "word": w })));
    }

    for prefix in ["note:", "save note ", "notes_append "] {
        if lower.starts_with(prefix) {
            let c = trimmed[prefix.len()..].trim();
            if !c.is_empty() {
                return Some(("notes_append".to_string(), json!({ "content": c })));
            }
        }
    }

    for prefix in ["search notes ", "notes_search "] {
        if lower.starts_with(prefix) {
            let q = trimmed[prefix.len()..].trim();
            if !q.is_empty() {
                return Some(("notes_search".to_string(), json!({ "query": q })));
            }
        }
    }

    None
}

pub fn validate_tool_call_args(fn_name: &str, args: &Value) -> Result<(), SidecarError> {
    if matches!(fn_name, "dict_lookup" | "web_dict_lookup" | "user_dict_add") {
        let cur = args
            .get("word")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if cur.is_empty() || cur.eq_ignore_ascii_case("word") {
            return Err(SidecarError::InvalidInput(format!(
                "LLM emitted invalid or placeholder 'word' argument ('{cur}') for '{fn_name}'"
            )));
        }
    } else if fn_name == "wiki_lookup" {
        let cur = args
            .get("query")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if cur.is_empty() || cur.eq_ignore_ascii_case("query") {
            return Err(SidecarError::InvalidInput(format!(
                "LLM emitted invalid or placeholder 'query' argument ('{cur}') for '{fn_name}'"
            )));
        }
    }
    Ok(())
}

fn extract_reply_metrics(val: &Value) -> Option<LlmReplyMetrics> {
    let timings = &val["timings"];
    let usage = &val["usage"];
    let prompt_tokens = timings["prompt_n"]
        .as_u64()
        .or_else(|| usage["prompt_tokens"].as_u64())
        .map(|v| v as u32);
    let completion_tokens = timings["predicted_n"]
        .as_u64()
        .or_else(|| usage["completion_tokens"].as_u64())
        .map(|v| v as u32);
    let cache_n = timings["cache_n"].as_u64().map(|v| v as u32);
    let prompt_ms = timings["prompt_ms"].as_f64();
    let prompt_per_second = timings["prompt_per_second"].as_f64();
    let predicted_ms = timings["predicted_ms"].as_f64();
    let predicted_per_second = timings["predicted_per_second"].as_f64();

    if prompt_tokens.is_none()
        && completion_tokens.is_none()
        && cache_n.is_none()
        && prompt_ms.is_none()
        && prompt_per_second.is_none()
        && predicted_ms.is_none()
        && predicted_per_second.is_none()
    {
        return None;
    }

    Some(LlmReplyMetrics {
        prompt_tokens,
        completion_tokens,
        cache_n,
        prompt_ms,
        prompt_per_second,
        predicted_ms,
        predicted_per_second,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::sidecar::mcp::DiscoveredMcpTools;
    use crate::sidecar::{
        BoxFuture, LlmHttpResponse, LlmTransport, McpExecutor, SidecarSupervisor,
    };
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    struct MockLlmTransport {
        post_responses: Mutex<VecDeque<Result<LlmHttpResponse, SidecarError>>>,
        get_responses: Mutex<VecDeque<Result<LlmHttpResponse, SidecarError>>>,
        post_bodies: Mutex<Vec<Value>>,
    }

    impl MockLlmTransport {
        fn with_posts(posts: Vec<Result<LlmHttpResponse, SidecarError>>) -> Self {
            Self {
                post_responses: Mutex::new(VecDeque::from(posts)),
                get_responses: Mutex::new(VecDeque::new()),
                post_bodies: Mutex::new(Vec::new()),
            }
        }

        fn with_gets(gets: Vec<Result<LlmHttpResponse, SidecarError>>) -> Self {
            Self {
                post_responses: Mutex::new(VecDeque::new()),
                get_responses: Mutex::new(VecDeque::from(gets)),
                post_bodies: Mutex::new(Vec::new()),
            }
        }
    }

    impl LlmTransport for MockLlmTransport {
        fn post_json<'a>(
            &'a self,
            _url: &'a str,
            _bearer: Option<&'a str>,
            _extra_headers: &'a HashMap<String, String>,
            body: &'a Value,
        ) -> BoxFuture<'a, Result<LlmHttpResponse, SidecarError>> {
            self.post_bodies
                .lock()
                .expect("lock post_bodies")
                .push(body.clone());
            let next = self
                .post_responses
                .lock()
                .expect("lock post_responses")
                .pop_front()
                .unwrap_or_else(|| Err(SidecarError::Http("No mock POST queued".to_string())));
            Box::pin(async move { next })
        }

        fn get_json<'a>(
            &'a self,
            _url: &'a str,
            _bearer: Option<&'a str>,
            _extra_headers: &'a HashMap<String, String>,
        ) -> BoxFuture<'a, Result<LlmHttpResponse, SidecarError>> {
            let next = self
                .get_responses
                .lock()
                .expect("lock get_responses")
                .pop_front()
                .unwrap_or_else(|| Err(SidecarError::Http("No mock GET queued".to_string())));
            Box::pin(async move { next })
        }
    }

    struct MockMcpExecutor {
        discovered: DiscoveredMcpTools,
        direct_result: Result<String, SidecarError>,
        routed_result: Result<String, SidecarError>,
        invocations: Mutex<Vec<String>>,
    }

    impl MockMcpExecutor {
        fn empty() -> Self {
            Self {
                discovered: (Value::Null, HashMap::new(), Vec::new()),
                direct_result: Ok("direct-ok".to_string()),
                routed_result: Ok("routed-ok".to_string()),
                invocations: Mutex::new(Vec::new()),
            }
        }

        fn with_dict_tool(result: &str) -> Self {
            let schema = json!([{
                "type": "function",
                "function": {
                    "name": "dict_lookup",
                    "description": "Look up a word",
                    "parameters": {"type": "object"}
                }
            }]);
            let mut routes = HashMap::new();
            routes.insert("dict_lookup".to_string(), ("mock-mcp".to_string(), vec![]));
            let summaries = vec![("dict_lookup".to_string(), "Look up a word".to_string())];
            Self {
                discovered: (schema, routes, summaries),
                direct_result: Ok(result.to_string()),
                routed_result: Ok(result.to_string()),
                invocations: Mutex::new(Vec::new()),
            }
        }
    }

    impl McpExecutor for MockMcpExecutor {
        fn discover_tools<'a>(
            &'a self,
            _cfg: &'a AppConfig,
        ) -> BoxFuture<'a, Result<DiscoveredMcpTools, SidecarError>> {
            let res = self.discovered.clone();
            Box::pin(async move { Ok(res) })
        }

        fn invoke_direct<'a>(
            &'a self,
            tool_name: &'a str,
            _args: &'a Value,
            _allow_web: bool,
        ) -> BoxFuture<'a, Result<String, SidecarError>> {
            self.invocations
                .lock()
                .expect("lock invocations")
                .push(format!("direct:{tool_name}"));
            let out = match &self.direct_result {
                Ok(s) => Ok(s.clone()),
                Err(e) => Err(SidecarError::Mcp(e.to_string())),
            };
            Box::pin(async move { out })
        }

        fn invoke_routed(
            &self,
            call: RoutedToolCall,
        ) -> BoxFuture<'_, Result<String, SidecarError>> {
            self.invocations
                .lock()
                .expect("lock invocations")
                .push(format!("routed:{}", call.tool_name));
            let out = match &self.routed_result {
                Ok(s) => Ok(s.clone()),
                Err(e) => Err(SidecarError::Mcp(e.to_string())),
            };
            Box::pin(async move { out })
        }
    }

    fn remote_test_config() -> AppConfig {
        let mut cfg = AppConfig::load(None).expect("load default config");
        cfg.llm.enabled = true;
        cfg.llm.provider = "openrouter".to_string();
        cfg.llm.openrouter.api_key = "sk-test-inline".to_string();
        cfg.llm.openrouter.api_key_env.clear();
        cfg.llm.openrouter.model = "openrouter/free".to_string();
        cfg.mcp.enabled = true;
        cfg
    }

    fn ok_json_response(body: Value) -> LlmHttpResponse {
        LlmHttpResponse {
            status: reqwest::StatusCode::OK,
            retry_after: None,
            content_type: "application/json".to_string(),
            body: body.to_string(),
        }
    }

    #[tokio::test]
    async fn smart_fix_handles_empty_valid_and_empty_reply() {
        let llm = Arc::new(MockLlmTransport::with_posts(vec![
            Ok(ok_json_response(json!({
                "model": "test-model",
                "choices": [{"message": {"content": "\"Fixed sentence.\""}}]
            }))),
            Ok(ok_json_response(json!({
                "model": "test-model",
                "choices": [{"message": {"content": "\"Fixed sentence.\""}}]
            }))),
            Ok(ok_json_response(json!({
                "model": "test-model",
                "choices": [{"message": {"content": "   "}}]
            }))),
        ]));
        let sup = SidecarSupervisor::with_transports(
            remote_test_config(),
            llm,
            Arc::new(MockMcpExecutor::empty()),
        );

        assert!(matches!(
            sup.smart_fix("   ").await,
            Err(SidecarError::InvalidInput(_))
        ));
        let fixed = sup.smart_fix("fxed sentnce").await.expect("smart_fix ok");
        assert_eq!(fixed, "Fixed sentence.");
        let fixed_ws = sup
            .smart_fix("  fxed sentnce \n")
            .await
            .expect("smart_fix preserves surrounding whitespace");
        assert_eq!(fixed_ws, "  Fixed sentence. \n");
        assert!(matches!(
            sup.smart_fix("another").await,
            Err(SidecarError::Http(_))
        ));
    }

    #[tokio::test]
    async fn chat_completion_direct_tool_intent_skips_http() {
        let llm = Arc::new(MockLlmTransport::with_posts(Vec::new()));
        let mcp = Arc::new(MockMcpExecutor::with_dict_tool(
            "ephemeral: lasting briefly",
        ));
        let sup = SidecarSupervisor::with_transports(
            remote_test_config(),
            Arc::clone(&llm) as Arc<dyn LlmTransport>,
            Arc::clone(&mcp) as Arc<dyn McpExecutor>,
        );

        let reply = sup
            .chat_completion("define ephemeral?", "sys", false)
            .await
            .expect("direct intent should succeed");
        assert!(reply.used_mcp_tools);
        assert_eq!(reply.content, "ephemeral: lasting briefly");
        assert_eq!(reply.tool_calls.len(), 1);
        assert!(llm.post_bodies.lock().expect("lock").is_empty());
        assert_eq!(
            mcp.invocations.lock().expect("lock").as_slice(),
            &["direct:dict_lookup"]
        );
    }

    #[tokio::test]
    async fn chat_completion_multi_turn_tool_call_and_history() {
        let llm = Arc::new(MockLlmTransport::with_posts(vec![
            Ok(ok_json_response(json!({
                "model": "test-model",
                "choices": [{
                    "message": {
                        "role": "assistant",
                        "content": null,
                        "tool_calls": [{
                            "id": "call_1",
                            "type": "function",
                            "function": {
                                "name": "dict_lookup",
                                "arguments": "{\"word\":\"gremlin\"}"
                            }
                        }]
                    }
                }]
            }))),
            Ok(ok_json_response(json!({
                "model": "test-model",
                "choices": [{
                    "message": {
                        "role": "assistant",
                        "content": "A gremlin is a mischievous creature."
                    }
                }]
            }))),
        ]));
        let mcp = Arc::new(MockMcpExecutor::with_dict_tool("noun: mischievous sprite"));
        let sup = SidecarSupervisor::with_transports(
            remote_test_config(),
            Arc::clone(&llm) as Arc<dyn LlmTransport>,
            Arc::clone(&mcp) as Arc<dyn McpExecutor>,
        );

        let reply = sup
            .chat_completion("Tell me about gremlin", "You are helpful.", false)
            .await
            .expect("multi-turn chat ok");
        assert!(reply.used_mcp_tools);
        assert_eq!(reply.content, "A gremlin is a mischievous creature.");
        assert_eq!(reply.tool_calls.len(), 1);
        assert_eq!(reply.resolved_model.as_deref(), Some("test-model"));
        assert_eq!(llm.post_bodies.lock().expect("lock").len(), 2);
        assert_eq!(
            mcp.invocations.lock().expect("lock").as_slice(),
            &["routed:dict_lookup"]
        );

        sup.clear_chat_history();
        assert!(sup.chat_history.lock().expect("lock").is_empty());
    }

    #[tokio::test]
    async fn chat_completion_maps_429_and_openrouter_404_policy() {
        let llm = Arc::new(MockLlmTransport::with_posts(vec![
            Ok(LlmHttpResponse {
                status: reqwest::StatusCode::TOO_MANY_REQUESTS,
                retry_after: Some("12s".to_string()),
                content_type: "application/json".to_string(),
                body: "slow down".to_string(),
            }),
            Ok(LlmHttpResponse {
                status: reqwest::StatusCode::NOT_FOUND,
                retry_after: None,
                content_type: "application/json".to_string(),
                body: "No endpoints found matching your data policy".to_string(),
            }),
        ]));
        let sup = SidecarSupervisor::with_transports(
            remote_test_config(),
            llm,
            Arc::new(MockMcpExecutor::empty()),
        );

        let err_429 = sup
            .chat_completion("hello", "sys", false)
            .await
            .expect_err("429 should fail");
        assert!(err_429.to_string().contains("retry after: 12s"));

        let err_404 = sup
            .chat_completion("hello", "sys", false)
            .await
            .expect_err("404 data policy should fail");
        assert!(
            err_404
                .to_string()
                .contains("openrouter.ai/settings/privacy")
        );
    }

    #[tokio::test]
    async fn list_remote_models_filters_and_prepends_openrouter_free() {
        let llm = Arc::new(MockLlmTransport::with_gets(vec![Ok(ok_json_response(
            json!({
                "data": [
                    {"id": "openai/whisper-1", "name": "Whisper"},
                    {"id": "meta-llama/llama-3:free", "name": "Llama 3 Free"},
                    {"id": "anthropic/claude-paid", "name": "Claude Paid"}
                ]
            }),
        ))]));
        let sup = SidecarSupervisor::with_transports(
            remote_test_config(),
            llm,
            Arc::new(MockMcpExecutor::empty()),
        );
        let models = sup
            .list_remote_models("openrouter", None, None, true, true)
            .await
            .expect("list_remote_models ok");
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "openrouter/free");
        assert_eq!(models[1].id, "meta-llama/llama-3:free");
    }
}
