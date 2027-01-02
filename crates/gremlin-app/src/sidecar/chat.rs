/*
######################################################
||                                                  ||
||  File:       chat.rs                             ||
||  Abstract:   Chat completion & MCP loop.         ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Chat completion loop and multi-turn MCP tool execution.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::time::Instant;

use serde_json::{Value, json};

use crate::config::{AppConfig, OpenAiConfig};
use crate::expressive_tts::{
    PROSODY_SYSTEM_PROMPT_ADDENDUM, sanitize_truncated_reply, strip_emotion_tags,
};
use crate::sidecar::{
    ChatReply, LlmHttpResponse, LlmReplyMetrics, RemoteModelInfo, RoutedToolCall, SidecarError,
    SidecarSupervisor, ToolCallRecord, log_tool_call, make_tool_record,
};

/// Maximum number of tool-calling turns before forcing a final plain-text answer.
const MAX_CHAT_TOOL_TURNS: usize = 4;

/// Maximum characters retained from a single MCP tool output inside the chat loop
/// so verbose tool payloads cannot overflow local `llama-server` `n_ctx`.
const MAX_TOOL_OUTPUT_CHARS: usize = 6_000;

/// Structured tool-calling protocol appended to the system prompt whenever MCP tools are active.
const TOOL_CALL_SYSTEM_TEMPLATE: &str = "\n\n## Tool Calling Protocol\n\
- Use the native `tool_calls` mechanism whenever one of the tools below can answer or act on the user's request.\n\
- Never fabricate tool results, narrate fake calls, or paste raw `<tool_call>` tags or JSON tool payloads into plain-text replies.\n\
- Call only tools listed below using the exact tool name and valid JSON arguments matching each tool's schema (never pass placeholder strings like \"word\" or \"query\").\n\
- Do not repeat an identical tool call; once a tool returns its result, synthesize a direct, concise answer.\n\
- If no tool is needed, answer directly without calling any tool.\n\n\
Available MCP tools:";

/// Result of a single-turn synthetic tool-calling probe (`bench_run_tools`).
#[derive(Debug, Clone)]
pub struct ToolCallProbeResult {
    /// Parsed OpenAI-format tool call objects (`native` or `<tool_call>` fallback).
    pub tool_calls: Vec<Value>,
    /// True when tool calls were recovered from inline `<tool_call>` XML tags instead of native `tool_calls`.
    pub used_fallback_parser: bool,
    /// Raw assistant text content (used to verify no-tool restraint).
    pub content: String,
    /// Optional llama.cpp timing metrics.
    pub metrics: Option<LlmReplyMetrics>,
}

#[derive(Clone, Copy)]
struct ChatTurnOptions {
    allow_tools: bool,
    expressive_prosody: bool,
    bench_mode: bool,
    max_tokens: u32,
}

struct ToolLoopState {
    used_mcp_tools: bool,
    force_final_answer: bool,
    seen_calls: HashSet<(String, String)>,
    recorded_calls: Vec<ToolCallRecord>,
    messages: Vec<Value>,
}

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

    /// Runs a strictly stateless single-turn LLM completion with MCP tools and chat history disabled.
    ///
    /// # Errors
    ///
    /// Returns an error if reading config fails or the sidecar/remote HTTP request fails.
    pub async fn stateless_completion(
        &self,
        prompt: &str,
        system_prompt: &str,
    ) -> Result<ChatReply, SidecarError> {
        self.complete_messages(prompt, system_prompt, false, false)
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

    /// Runs a single-turn synthetic tool-calling probe through the active LLM endpoint using
    /// Word Gremlin's real tool-calling system template and native/XML fallback parser without
    /// executing any side-effectful MCP servers.
    ///
    /// # Errors
    ///
    /// Returns an error if reading config fails, sidecar startup fails, or the HTTP request fails.
    pub async fn bench_tool_call_probe(
        &self,
        prompt: &str,
        tools_schema: &Value,
        tool_summaries: &[(String, String)],
        tool_names: &[&str],
    ) -> Result<ToolCallProbeResult, SidecarError> {
        let cfg = self.config_snapshot()?;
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

        let opts = ChatTurnOptions {
            allow_tools: true,
            expressive_prosody: false,
            bench_mode: true,
            max_tokens: 512,
        };
        let messages = self.build_initial_chat_messages(
            &cfg,
            remote_cfg.is_some(),
            (
                prompt,
                "You are a precise tool-calling assistant. Follow the tool schema strictly.",
            ),
            opts,
            tool_summaries,
        );
        let body = build_chat_turn_body(&cfg, remote_cfg, &messages, opts, Some(tools_schema));
        let empty_headers = HashMap::new();
        let extra_headers = remote_cfg.map_or(&empty_headers, |(_, r)| &r.extra_headers);

        let resp = self
            .llm_transport
            .post_json(&url, remote_auth.as_deref(), extra_headers, &body)
            .await?;
        let val = parse_chat_turn_response(resp, remote_cfg.map(|(p, _)| p))?;
        self.touch_activity();

        let mut synthetic_routes: HashMap<String, (String, Vec<String>)> =
            HashMap::with_capacity(tool_names.len());
        for &name in tool_names {
            synthetic_routes.insert(name.to_string(), ("bench".to_string(), Vec::new()));
        }

        let msg = &val["choices"][0]["message"];
        let (tool_calls, used_fallback_parser) = extract_tool_calls(msg, &synthetic_routes);
        let content = extract_message_content(msg);
        let metrics = extract_reply_metrics(&val);

        Ok(ToolCallProbeResult {
            tool_calls,
            used_fallback_parser,
            content,
            metrics,
        })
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
        if let Some(reply) = self
            .try_direct_tool_reply(&cfg, prompt, allow_tools)
            .await?
        {
            return Ok(reply);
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
        let opts = ChatTurnOptions {
            allow_tools,
            expressive_prosody,
            bench_mode,
            max_tokens,
        };

        let (tools_schema, tool_routes, tool_summaries) = if allow_tools && cfg.mcp.enabled {
            self.mcp_executor.discover_tools(&cfg).await?
        } else {
            (Value::Null, HashMap::new(), Vec::new())
        };

        let mut loop_state = ToolLoopState {
            used_mcp_tools: false,
            force_final_answer: false,
            seen_calls: HashSet::new(),
            recorded_calls: Vec::new(),
            messages: self.build_initial_chat_messages(
                &cfg,
                remote_cfg.is_some(),
                (prompt, system_prompt),
                opts,
                &tool_summaries,
            ),
        };
        let has_tools = tools_schema.as_array().is_some_and(|a| !a.is_empty());
        let empty_headers = HashMap::new();
        let extra_headers = remote_cfg.map_or(&empty_headers, |(_, r)| &r.extra_headers);

        for turn in 0..=MAX_CHAT_TOOL_TURNS {
            tracing::debug!(turn, "Starting LLM chat turn");
            let turn_tools =
                (turn < MAX_CHAT_TOOL_TURNS && !loop_state.force_final_answer && has_tools)
                    .then_some(&tools_schema);
            let body =
                build_chat_turn_body(&cfg, remote_cfg, &loop_state.messages, opts, turn_tools);

            let resp = self
                .llm_transport
                .post_json(&url, remote_auth.as_deref(), extra_headers, &body)
                .await?;
            let val = parse_chat_turn_response(resp, remote_cfg.map(|(p, _)| p))?;
            self.touch_activity();

            let msg = &val["choices"][0]["message"];
            let (tool_calls, used_fallback_parser) = extract_tool_calls(msg, &tool_routes);

            if tool_calls.is_empty() {
                return self.finalize_chat_reply(&val, prompt, opts, loop_state);
            }

            loop_state.used_mcp_tools = true;
            if used_fallback_parser {
                loop_state.messages.push(json!({
                    "role": "assistant",
                    "content": Value::Null,
                    "tool_calls": tool_calls
                }));
            } else {
                loop_state.messages.push(msg.clone());
            }
            self.execute_llm_tool_calls(&tool_calls, &tool_routes, turn, &mut loop_state)
                .await?;
        }

        Err(SidecarError::Mcp(
            "Exceeded maximum MCP tool call turns".to_string(),
        ))
    }

    async fn try_direct_tool_reply(
        &self,
        cfg: &AppConfig,
        prompt: &str,
        allow_tools: bool,
    ) -> Result<Option<ChatReply>, SidecarError> {
        if !(allow_tools && cfg.mcp.enabled) {
            return Ok(None);
        }
        let Some((tool_name, args)) = parse_direct_tool_intent(prompt) else {
            return Ok(None);
        };
        if !cfg.mcp.is_tool_enabled(&tool_name) {
            return Ok(None);
        }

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
        self.append_chat_history(allow_tools, prompt, out.clone());
        Ok(Some(ChatReply {
            content: out,
            tts_content: None,
            used_mcp_tools: true,
            tool_calls: vec![rec],
            resolved_model: None,
            metrics: None,
        }))
    }

    fn append_chat_history(&self, allow_tools: bool, prompt: &str, reply: String) {
        if allow_tools
            && self.is_persist_context()
            && let Ok(mut hist) = self.chat_history.lock()
        {
            hist.push((prompt.to_string(), reply));
            if hist.len() > 3 {
                let excess = hist.len() - 3;
                hist.drain(0..excess);
            }
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Assembles initial system/history/user prompt messages from active chat turn context"
    )]
    fn build_initial_chat_messages(
        &self,
        cfg: &AppConfig,
        is_remote: bool,
        (prompt, system_prompt): (&str, &str),
        opts: ChatTurnOptions,
        tool_summaries: &[(String, String)],
    ) -> Vec<Value> {
        let mut full_system_prompt = system_prompt.trim().to_string();
        if opts.allow_tools && !tool_summaries.is_empty() {
            let tool_list = tool_summaries
                .iter()
                .map(|(name, desc)| format!("- {name}: {desc}"))
                .collect::<Vec<_>>()
                .join("\n");
            let _ = write!(
                full_system_prompt,
                "{TOOL_CALL_SYSTEM_TEMPLATE}\n{tool_list}"
            );
        }
        if opts.expressive_prosody {
            full_system_prompt.push_str(PROSODY_SYSTEM_PROMPT_ADDENDUM);
        }

        let mut messages = vec![json!({ "role": "system", "content": full_system_prompt })];
        if opts.allow_tools
            && self.is_persist_context()
            && let Ok(hist) = self.chat_history.lock()
        {
            let prompt_budget_tokens = if is_remote {
                16_384
            } else {
                cfg.llm
                    .ctx_size
                    .max(8192)
                    .saturating_sub(opts.max_tokens)
                    .max(1024) as usize
            };
            let fixed_chars = full_system_prompt.len() + prompt.len() + 1200;
            let max_hist_chars = prompt_budget_tokens
                .saturating_mul(3)
                .saturating_sub(fixed_chars);
            append_bounded_history(
                &hist,
                max_hist_chars,
                opts.expressive_prosody,
                &mut messages,
            );
        }
        messages.push(json!({ "role": "user", "content": prompt }));
        messages
    }

    fn finalize_chat_reply(
        &self,
        val: &Value,
        prompt: &str,
        opts: ChatTurnOptions,
        loop_state: ToolLoopState,
    ) -> Result<ChatReply, SidecarError> {
        let msg = &val["choices"][0]["message"];
        let raw_content = extract_message_content(msg);
        if raw_content.is_empty() && val["choices"][0]["finish_reason"].as_str() == Some("length") {
            return Err(SidecarError::Http(format!(
                "Model exhausted max_tokens ({}) before producing visible output (likely during reasoning). Increase max_tokens in Settings -> LLM & Models.",
                opts.max_tokens
            )));
        }
        let (display_content, tts_content, history_content) = if opts.expressive_prosody {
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
        self.append_chat_history(opts.allow_tools, prompt, history_content);
        Ok(ChatReply {
            content: display_content,
            tts_content,
            used_mcp_tools: loop_state.used_mcp_tools,
            tool_calls: loop_state.recorded_calls,
            resolved_model: val["model"].as_str().map(String::from),
            metrics: extract_reply_metrics(val),
        })
    }

    async fn execute_llm_tool_calls(
        &self,
        tool_calls: &[Value],
        tool_routes: &HashMap<String, (String, Vec<String>)>,
        turn: usize,
        loop_state: &mut ToolLoopState,
    ) -> Result<(), SidecarError> {
        for (idx, tc) in tool_calls.iter().enumerate() {
            let call_id = tc["id"]
                .as_str()
                .map_or_else(|| format!("call_{}", idx + 1), String::from);
            let fn_name = tc["function"]["name"].as_str().unwrap_or("");
            let parsed_args = parse_tool_call_arguments(fn_name, &tc["function"]["arguments"])?;
            validate_tool_call_args(fn_name, &parsed_args)?;

            let call_key = (fn_name.to_string(), parsed_args.to_string());
            if !loop_state.seen_calls.insert(call_key) {
                tracing::warn!(
                    tool = fn_name,
                    turn,
                    "Short-circuiting duplicate MCP tool call"
                );
                loop_state.force_final_answer = true;
                loop_state.messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call_id,
                    "content": "Duplicate tool call skipped: you already called this tool with identical arguments. Use the earlier result and provide your final answer now."
                }));
                continue;
            }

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
            loop_state.recorded_calls.push(rec);
            let raw_output = match res {
                Ok(out) => out,
                Err(err_msg) => format!("Tool error: {err_msg}"),
            };
            let tool_output = truncate_tool_output(&raw_output, MAX_TOOL_OUTPUT_CHARS);
            loop_state.messages.push(json!({
                "role": "tool",
                "tool_call_id": call_id,
                "content": tool_output
            }));
        }
        Ok(())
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

/// Appends the newest chat history turns that fit within `max_hist_chars` (~3 chars/token)
/// so accumulated context never overflows local `llama-server` `n_ctx`.
fn append_bounded_history(
    hist: &[(String, String)],
    max_hist_chars: usize,
    expressive_prosody: bool,
    messages: &mut Vec<Value>,
) {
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

/// Caps a single MCP tool output to `max_chars` Unicode scalar values so verbose
/// tool payloads cannot overflow local `n_ctx` mid-loop.
fn truncate_tool_output(raw: &str, max_chars: usize) -> String {
    let total = raw.chars().count();
    if total <= max_chars {
        return raw.to_string();
    }
    let mut out: String = raw.chars().take(max_chars).collect();
    let omitted = total - max_chars;
    let _ = write!(out, "\n...[truncated {omitted} chars to fit context]");
    out
}

fn build_chat_turn_body(
    cfg: &AppConfig,
    remote_cfg: Option<(&str, &OpenAiConfig)>,
    messages: &[Value],
    opts: ChatTurnOptions,
    tools_schema: Option<&Value>,
) -> Value {
    let mut body = if let Some((provider, remote)) = remote_cfg {
        let mut payload = json!({
            "model": remote.model,
            "messages": messages,
            "max_tokens": opts.max_tokens,
        });
        if !is_sampling_omitted(provider, &remote.model) {
            payload["temperature"] = json!(0.3);
        }
        payload
    } else {
        let model_lc = cfg.llm.model_filename.to_ascii_lowercase();
        let local_temp = if tools_schema.is_some() {
            cfg.llm.temperature.clamp(0.0, 0.3)
        } else {
            cfg.llm.temperature.clamp(0.0, 2.0)
        };
        let mut payload = json!({
            "model": cfg.llm.model_filename,
            "messages": messages,
            "max_tokens": opts.max_tokens,
            "temperature": local_temp,
            "top_p": cfg.llm.top_p,
            "top_k": cfg.llm.top_k,
            "repeat_penalty": local_model_repeat_penalty(&model_lc),
        });
        if opts.bench_mode || should_disable_local_thinking(&model_lc, opts.allow_tools) {
            payload["chat_template_kwargs"] = json!({ "enable_thinking": false });
        }
        payload
    };
    if let Some(schema) = tools_schema {
        body["tools"] = schema.clone();
        body["tool_choice"] = json!("auto");
    }
    body
}

fn parse_chat_turn_response(
    resp: LlmHttpResponse,
    remote_provider: Option<&str>,
) -> Result<Value, SidecarError> {
    if !resp.status.is_success() {
        if resp.status.as_u16() == 429 {
            let retry_hint = resp
                .retry_after
                .as_deref()
                .map_or_else(String::new, |s| format!(" (retry after: {s}s)"));
            return Err(SidecarError::Http(format!(
                "LLM rate limited (HTTP 429){retry_hint}: {}",
                resp.body
            )));
        }
        if resp.status.as_u16() == 404
            && remote_provider.is_some_and(|p| p.eq_ignore_ascii_case("openrouter"))
            && resp.body.to_ascii_lowercase().contains("data policy")
        {
            return Err(SidecarError::Http(format!(
                "OpenRouter rejected the model due to data policy settings. Adjust your privacy settings at https://openrouter.ai/settings/privacy or pick another model. Details: {}",
                resp.body
            )));
        }
        return Err(SidecarError::Http(format!(
            "LLM endpoint returned {}: {}",
            resp.status, resp.body
        )));
    }
    if resp.body.trim().is_empty() {
        return Err(SidecarError::Http(
            "LLM endpoint returned an empty response body".to_string(),
        ));
    }
    serde_json::from_str::<Value>(&resp.body).map_err(|e| {
        let preview: String = resp.body.chars().take(240).collect();
        SidecarError::Json(format!(
            "Invalid JSON from LLM endpoint (content-type: {}, {e}): {preview}",
            resp.content_type
        ))
    })
}

fn parse_tool_call_arguments(fn_name: &str, raw: &Value) -> Result<Value, SidecarError> {
    match raw {
        Value::String(s) if s.trim().is_empty() => Ok(json!({})),
        Value::String(s) => serde_json::from_str::<Value>(s).map_err(|e| {
            SidecarError::Mcp(format!("Invalid JSON arguments for tool '{fn_name}': {e}"))
        }),
        Value::Object(_) => Ok(raw.clone()),
        Value::Null => Ok(json!({})),
        Value::Bool(_) | Value::Number(_) | Value::Array(_) => Err(SidecarError::Mcp(format!(
            "Unexpected argument type for tool '{fn_name}'"
        ))),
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

/// Extracts tool calls from an OpenAI/llama.cpp assistant message, preferring native
/// `message.tool_calls` and falling back to `<tool_call>{...}</tool_call>` blocks embedded
/// in `message.content` when the tool name matches an active route.
fn extract_tool_calls(
    msg: &Value,
    tool_routes: &HashMap<String, (String, Vec<String>)>,
) -> (Vec<Value>, bool) {
    if let Some(native) = msg["tool_calls"].as_array()
        && !native.is_empty()
    {
        return (native.clone(), false);
    }
    if tool_routes.is_empty() {
        return (Vec::new(), false);
    }
    let content = extract_message_content(msg);
    let fallback = parse_inline_tool_calls(&content, tool_routes);
    let used_fallback = !fallback.is_empty();
    (fallback, used_fallback)
}

fn parse_inline_tool_calls(
    content: &str,
    tool_routes: &HashMap<String, (String, Vec<String>)>,
) -> Vec<Value> {
    const OPEN: &str = "<tool_call>";
    const CLOSE: &str = "</tool_call>";
    let mut calls = Vec::new();
    let mut rest = content;
    while let Some(start) = rest.find(OPEN) {
        let Some(after_open) = rest.get(start + OPEN.len()..) else {
            break;
        };
        let Some(end) = after_open.find(CLOSE) else {
            break;
        };
        let Some(block) = after_open.get(..end).map(str::trim) else {
            break;
        };
        if let Ok(parsed) = serde_json::from_str::<Value>(block)
            && let Some(name) = parsed.get("name").and_then(Value::as_str)
            && tool_routes.contains_key(name)
        {
            let args = parsed
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let args_str = match args {
                Value::String(s) => s,
                other => other.to_string(),
            };
            calls.push(json!({
                "id": format!("call_inline_{}", calls.len() + 1),
                "type": "function",
                "function": {
                    "name": name,
                    "arguments": args_str
                }
            }));
        }
        rest = after_open.get(end + CLOSE.len()..).unwrap_or("");
    }
    calls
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

    #[test]
    fn truncate_tool_output_respects_utf8_boundaries_and_caps_length() {
        assert_eq!(truncate_tool_output("short", 10), "short");
        let multibyte = "é".repeat(12);
        let capped = truncate_tool_output(&multibyte, 5);
        assert!(capped.starts_with("ééééé\n...[truncated 7 chars"));
    }

    #[tokio::test]
    async fn chat_completion_short_circuits_duplicate_tool_calls_and_truncates_output() {
        let tool_call_reply = json!({
            "model": "test-model",
            "choices": [{
                "message": {
                    "role": "assistant",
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
        });
        let llm = Arc::new(MockLlmTransport::with_posts(vec![
            Ok(ok_json_response(tool_call_reply.clone())),
            Ok(ok_json_response(tool_call_reply)),
            Ok(ok_json_response(json!({
                "model": "test-model",
                "choices": [{"message": {"content": "Final answer after dedupe."}}]
            }))),
        ]));
        let huge_result = "x".repeat(MAX_TOOL_OUTPUT_CHARS + 500);
        let mcp = Arc::new(MockMcpExecutor::with_dict_tool(&huge_result));
        let sup = SidecarSupervisor::with_transports(
            remote_test_config(),
            Arc::clone(&llm) as Arc<dyn LlmTransport>,
            Arc::clone(&mcp) as Arc<dyn McpExecutor>,
        );

        let reply = sup
            .chat_completion("Tell me about gremlin using the dictionary", "sys", false)
            .await
            .expect("chat_completion ok");
        assert_eq!(reply.content, "Final answer after dedupe.");
        assert_eq!(
            mcp.invocations.lock().expect("lock").as_slice(),
            &["routed:dict_lookup"]
        );
    }

    #[tokio::test]
    async fn chat_completion_parses_inline_xml_tool_call_fallback() {
        let llm = Arc::new(MockLlmTransport::with_posts(vec![
            Ok(LlmHttpResponse {
                status: reqwest::StatusCode::OK,
                body: json!({
                    "choices": [{
                        "message": {
                            "role": "assistant",
                            "content": "<tool_call>{\"name\": \"dict_lookup\", \"arguments\": {\"word\": \"gremlin\"}}</tool_call>"
                        }
                    }]
                })
                .to_string(),
                retry_after: None,
            }),
            Ok(LlmHttpResponse {
                status: reqwest::StatusCode::OK,
                body: json!({
                    "choices": [{
                        "message": {
                            "role": "assistant",
                            "content": "A gremlin is a mischievous sprite."
                        }
                    }]
                })
                .to_string(),
                retry_after: None,
            }),
        ]));
        let mcp = Arc::new(MockMcpExecutor::with_dict_tool(
            "gremlin: mischievous sprite",
        ));
        let sup = SidecarSupervisor::with_transports(
            remote_test_config(),
            Arc::clone(&llm) as Arc<dyn LlmTransport>,
            Arc::clone(&mcp) as Arc<dyn McpExecutor>,
        );

        let reply = sup
            .chat_completion("Tell me about gremlin", "sys", false)
            .await
            .expect("chat_completion ok");
        assert!(reply.used_mcp_tools);
        assert_eq!(reply.tool_calls.len(), 1);
        assert_eq!(reply.content, "A gremlin is a mischievous sprite.");
        let sent_bodies = llm.post_bodies.lock().expect("lock");
        let first_sys = sent_bodies[0]["messages"][0]["content"]
            .as_str()
            .unwrap_or("");
        assert!(first_sys.contains("## Tool Calling Protocol"));
    }
}
