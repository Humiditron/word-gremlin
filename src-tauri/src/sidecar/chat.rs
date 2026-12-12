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

use crate::sidecar::mcp::{discover_all_mcp_tools_with_pool, invoke_mcp_tool_with_pool};
use crate::sidecar::{
    log_tool_call, make_tool_record, ChatReply, RemoteModelInfo, SidecarSupervisor, ToolCallRecord,
};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;
use tracing::Instrument;

impl SidecarSupervisor {
    pub async fn smart_fix(&self, text: &str) -> Result<String, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("Nothing to fix".to_string());
        }
        let sys = "Correct spelling, phonetic typos, and grammar in the user's text. Preserve original intent, tone, and formatting. Reply with ONLY the corrected text, with no explanation or surrounding quotes.";
        let reply = self.complete_messages(trimmed, sys, false).await?;
        let cleaned = reply.content.trim().trim_matches('"').trim().to_string();
        if cleaned.is_empty() {
            return Err("LLM returned an empty correction".to_string());
        }
        Ok(cleaned)
    }

    pub async fn chat_completion(
        &self,
        prompt: &str,
        system_prompt: &str,
    ) -> Result<ChatReply, String> {
        self.complete_messages(prompt, system_prompt, true).await
    }

    #[tracing::instrument(skip(self, prompt, system_prompt), fields(allow_tools))]
    async fn complete_messages(
        &self,
        prompt: &str,
        system_prompt: &str,
        allow_tools: bool,
    ) -> Result<ChatReply, String> {
        let cfg = self.config_snapshot()?;
        if allow_tools && cfg.mcp.enabled {
            if let Some((tool_name, args)) = parse_direct_tool_intent(prompt) {
                if cfg.mcp.is_tool_enabled(&tool_name) {
                    let t0 = Instant::now();
                    let allow_web = self.is_allow_web();
                    let tname_clone = tool_name.clone();
                    let args_clone = args.clone();
                    let pool = Arc::clone(&self.mcp_pool);
                    let res = tokio::task::spawn_blocking(move || {
                        invoke_mcp_tool_with_pool(&pool, &tname_clone, &args_clone, allow_web)
                    })
                    .await
                    .map_err(|e| format!("Direct tool task failed: {e}"))?;
                    let rec = make_tool_record(
                        "direct_router",
                        &tool_name,
                        &args,
                        t0.elapsed().as_millis(),
                        &res,
                    );
                    log_tool_call(&rec);
                    let out = res?;
                    if allow_tools && self.is_persist_context() {
                        if let Ok(mut hist) = self.chat_history.lock() {
                            hist.push((prompt.to_string(), out.clone()));
                            if hist.len() > 6 {
                                let excess = hist.len() - 6;
                                hist.drain(0..excess);
                            }
                        }
                    }
                    return Ok(ChatReply {
                        content: out,
                        used_mcp_tools: true,
                        tool_calls: vec![rec],
                        resolved_model: None,
                    });
                }
            }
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
        let max_tokens = match remote_cfg {
            Some((_, remote)) => remote.max_tokens.clamp(128, 8192),
            None => cfg.llm.max_tokens.clamp(128, 8192),
        };

        let (tools_schema, tool_routes, tool_summaries) = if allow_tools && cfg.mcp.enabled {
            discover_all_mcp_tools_with_pool(&cfg, &self.mcp_pool).await?
        } else {
            (Value::Null, Default::default(), Vec::new())
        };

        let mut full_system_prompt = system_prompt.trim().to_string();
        if allow_tools && !tool_summaries.is_empty() {
            let tool_list = tool_summaries
                .iter()
                .map(|(name, desc)| format!("- {name}: {desc}"))
                .collect::<Vec<_>>()
                .join("\n");
            full_system_prompt.push_str(&format!(
                "\n\nAvailable MCP tools (call them when helpful):\n{tool_list}"
            ));
        }

        let mut messages = vec![json!({ "role": "system", "content": full_system_prompt })];
        if allow_tools && self.is_persist_context() {
            if let Ok(hist) = self.chat_history.lock() {
                for (u, a) in hist.iter() {
                    messages.push(json!({ "role": "user", "content": u }));
                    messages.push(json!({ "role": "assistant", "content": a }));
                }
            }
        }
        messages.push(json!({ "role": "user", "content": prompt }));

        let mut used_mcp_tools = false;
        let mut recorded_calls: Vec<ToolCallRecord> = Vec::new();
        let has_tools = tools_schema
            .as_array()
            .map(|a| !a.is_empty())
            .unwrap_or(false);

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
                body["temperature"] = json!(if allow_tools { temperature } else { 0.1 });
                body["top_p"] = json!(top_p);
                body["top_k"] = json!(top_k);
                body["max_tokens"] = json!(max_tokens);
            }

            if turn < 4 && has_tools {
                body["tools"] = tools_schema.clone();
                body["tool_choice"] = json!("auto");
            }

            let mut req = self.http.post(&url).json(&body);
            if let Some(ref key) = remote_auth {
                req = req.bearer_auth(key);
            }
            if let Some((_, remote)) = remote_cfg {
                for (hdr_name, hdr_val) in &remote.extra_headers {
                    if !hdr_name.trim().is_empty() && !hdr_val.trim().is_empty() {
                        req = req.header(hdr_name.trim(), hdr_val.trim());
                    }
                }
            }
            let resp = req
                .send()
                .await
                .map_err(|e| format!("LLM chat request failed: {e}"))?;

            if !resp.status().is_success() {
                let status = resp.status();
                let retry_after = resp
                    .headers()
                    .get("retry-after")
                    .or_else(|| resp.headers().get("x-ratelimit-reset-requests"))
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                let txt = resp.text().await.unwrap_or_default();
                if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                    let wait_hint = retry_after
                        .map(|r| format!(" (retry after: {r})"))
                        .unwrap_or_default();
                    return Err(format!("Rate limit reached (HTTP 429){wait_hint}: {txt}"));
                }
                if status == reqwest::StatusCode::NOT_FOUND
                    && remote_cfg.map(|(p, _)| p == "openrouter").unwrap_or(false)
                    && txt.to_ascii_lowercase().contains("data policy")
                    && !txt.to_ascii_lowercase().contains("guardrail")
                {
                    return Err(format!(
                        "OpenRouter 404 data-policy error: {txt}. Enable free-model prompt policy at https://openrouter.ai/settings/privacy"
                    ));
                }
                return Err(format!("LLM endpoint returned {status}: {txt}"));
            }

            let status = resp.status();
            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("unknown")
                .to_string();
            let raw_body = resp.text().await.map_err(|e| {
                format!("Failed reading LLM response body (HTTP {status}, content-type={content_type}): {e}")
            })?;
            if raw_body.trim().is_empty() {
                return Err(format!(
                    "LLM endpoint returned empty response body (HTTP {status}, content-type={content_type})"
                ));
            }
            let val: Value = serde_json::from_str(&raw_body).map_err(|e| {
                let preview: String = raw_body.trim().chars().take(240).collect();
                format!(
                    "Invalid JSON from LLM endpoint (HTTP {status}, content-type={content_type}, {} bytes): {e}. Preview: {preview}",
                    raw_body.len()
                )
            })?;
            self.touch_activity();

            let resolved_model = val["model"].as_str().map(String::from);
            let msg = &val["choices"][0]["message"];
            let tool_calls = msg["tool_calls"].as_array().cloned().unwrap_or_default();

            if tool_calls.is_empty() {
                let content = extract_message_content(msg);
                if content.is_empty()
                    && val["choices"][0]["finish_reason"].as_str() == Some("length")
                {
                    return Err(format!(
                        "Model exhausted max_tokens ({max_tokens}) before producing visible output (likely during reasoning). Increase max_tokens in Settings -> LLM & Models."
                    ));
                }
                if allow_tools && self.is_persist_context() {
                    if let Ok(mut hist) = self.chat_history.lock() {
                        hist.push((prompt.to_string(), content.clone()));
                        if hist.len() > 6 {
                            let excess = hist.len() - 6;
                            hist.drain(0..excess);
                        }
                    }
                }
                return Ok(ChatReply {
                    content,
                    used_mcp_tools,
                    tool_calls: recorded_calls,
                    resolved_model,
                });
            }

            used_mcp_tools = true;
            messages.push(msg.clone());

            for (idx, tc) in tool_calls.iter().enumerate() {
                let call_id = tc["id"]
                    .as_str()
                    .map(String::from)
                    .unwrap_or_else(|| format!("call_{}", idx + 1));
                let fn_name = tc["function"]["name"].as_str().unwrap_or("");
                let parsed_args: Value = match &tc["function"]["arguments"] {
                    Value::String(raw_args) => {
                        let trimmed = raw_args.trim();
                        if trimmed.is_empty() {
                            json!({})
                        } else {
                            serde_json::from_str(trimmed).map_err(|e| {
                                format!(
                                    "LLM emitted invalid JSON arguments for tool '{fn_name}': {e}"
                                )
                            })?
                        }
                    }
                    Value::Object(_) => tc["function"]["arguments"].clone(),
                    Value::Null => json!({}),
                    other => {
                        return Err(format!(
                            "LLM emitted unexpected arguments type for tool '{fn_name}': {other}"
                        ));
                    }
                };
                validate_tool_call_args(fn_name, &parsed_args)?;

                let (cmd, args) = tool_routes.get(fn_name).ok_or_else(|| {
                    format!("LLM requested unknown or disabled MCP tool '{fn_name}'")
                })?;
                let t0 = Instant::now();
                let tool_span = tracing::info_span!("mcp_tool_call", turn, tool = fn_name);
                let res = self
                    .mcp_pool
                    .invoke_tool_async(
                        cmd.clone(),
                        args.clone(),
                        fn_name.to_string(),
                        parsed_args.clone(),
                    )
                    .instrument(tool_span)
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

        Err("Exceeded maximum MCP tool call turns".to_string())
    }

    pub async fn list_remote_models(
        &self,
        provider: &str,
        base_url: Option<&str>,
        api_key: Option<&str>,
        free_only: bool,
        chat_only: bool,
    ) -> Result<Vec<RemoteModelInfo>, String> {
        let cfg = self.config_snapshot()?;
        let clean_provider = provider.trim().to_ascii_lowercase();
        let remote = match clean_provider.as_str() {
            "openrouter" => &cfg.llm.openrouter,
            "agnes" => &cfg.llm.agnes,
            "gemini" => &cfg.llm.gemini,
            other => {
                return Err(format!(
                    "Cannot list remote models for provider '{other}' (expected 'openrouter', 'agnes', or 'gemini')"
                ));
            }
        };

        let base = base_url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| remote.base_url.trim())
            .trim_end_matches('/');
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            return Err(format!(
                "Invalid base_url '{base}': must start with http:// or https://"
            ));
        }

        let auth_key = api_key
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| remote.resolve_api_key().ok().map(|(k, _)| k));

        let url = format!("{base}/models");
        let mut req = self.http.get(&url);
        if let Some(ref key) = auth_key {
            req = req.bearer_auth(key);
        }
        for (hdr_name, hdr_val) in &remote.extra_headers {
            if !hdr_name.trim().is_empty() && !hdr_val.trim().is_empty() {
                req = req.header(hdr_name.trim(), hdr_val.trim());
            }
        }

        let resp = req
            .send()
            .await
            .map_err(|e| format!("Failed to fetch models from {url}: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            return Err(format!("Model list endpoint returned {status}: {txt}"));
        }

        let val: Value = resp
            .json()
            .await
            .map_err(|e| format!("Invalid JSON from {url}: {e}"))?;
        parse_remote_models_json(&val, &clean_provider, free_only, chat_only)
    }
}

pub(crate) fn is_sampling_omitted(provider: &str, model: &str) -> bool {
    if !provider.eq_ignore_ascii_case("gemini") {
        return false;
    }
    let bare = model.trim().strip_prefix("models/").unwrap_or(model.trim());
    let m = bare.to_ascii_lowercase();
    m.starts_with("gemini-3.6")
        || m.starts_with("gemini-3.8")
        || m.starts_with("gemini-3.9")
        || m.starts_with("gemini-4")
}

fn is_chat_compatible_model(id: &str) -> bool {
    let lower = id.trim().to_ascii_lowercase();
    if lower == "openrouter/free" {
        return true;
    }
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
    !NON_CHAT_MARKERS.iter().any(|m| lower.contains(m))
}

pub(crate) fn parse_remote_models_json(
    val: &Value,
    provider: &str,
    free_only: bool,
    chat_only: bool,
) -> Result<Vec<RemoteModelInfo>, String> {
    let data = val["data"]
        .as_array()
        .ok_or_else(|| "Model list JSON missing 'data' array".to_string())?;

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

fn extract_message_content(msg: &Value) -> String {
    match &msg["content"] {
        Value::String(s) => s.trim().to_string(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("")
            .trim()
            .to_string(),
        _ => String::new(),
    }
}

pub(crate) fn parse_direct_tool_intent(prompt: &str) -> Option<(String, Value)> {
    let trimmed = prompt.trim();
    let lower = trimmed.to_ascii_lowercase();

    for prefix in ["wiki lookup ", "wiki search ", "wikipedia ", "wiki "] {
        if lower.starts_with(prefix) {
            let q = trimmed[prefix.len()..].trim();
            if !q.is_empty() {
                return Some(("wiki_lookup".to_string(), json!({ "query": q })));
            }
        }
    }

    for prefix in [
        "web dict lookup ",
        "web dict ",
        "online dict ",
        "web_dict_lookup ",
    ] {
        if lower.starts_with(prefix) {
            let w = trimmed[prefix.len()..].trim();
            if !w.is_empty() {
                return Some(("web_dict_lookup".to_string(), json!({ "word": w })));
            }
        }
    }

    for prefix in [
        "dict lookup ",
        "dict ",
        "define ",
        "definition of ",
        "lookup ",
    ] {
        if lower.starts_with(prefix) {
            let w = trimmed[prefix.len()..]
                .trim()
                .trim_end_matches(['?', '.', '!']);
            if !w.is_empty() && !w.contains(' ') {
                return Some(("dict_lookup".to_string(), json!({ "word": w })));
            }
        }
    }

    for prefix in ["add word ", "add to dict ", "user_dict_add "] {
        if lower.starts_with(prefix) {
            let w = trimmed[prefix.len()..].trim();
            if !w.is_empty() {
                return Some(("user_dict_add".to_string(), json!({ "word": w })));
            }
        }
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

pub(crate) fn validate_tool_call_args(fn_name: &str, args: &Value) -> Result<(), String> {
    if matches!(fn_name, "dict_lookup" | "web_dict_lookup" | "user_dict_add") {
        let cur = args
            .get("word")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if cur.is_empty() || cur.eq_ignore_ascii_case("word") {
            return Err(format!(
                "LLM emitted invalid or placeholder 'word' argument ('{cur}') for '{fn_name}'"
            ));
        }
    } else if fn_name == "wiki_lookup" {
        let cur = args
            .get("query")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if cur.is_empty() || cur.eq_ignore_ascii_case("query") {
            return Err(format!(
                "LLM emitted invalid or placeholder 'query' argument ('{cur}') for '{fn_name}'"
            ));
        }
    }
    Ok(())
}
