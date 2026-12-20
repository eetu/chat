//! LLM upstream client supporting OpenAI-compatible (`/v1/*`) servers
//! (oMLX + Splash, Ollama `/v1/*`, llama.cpp, vLLM) and Anthropic's
//! Messages API (`/v1/messages`), either standalone or side-by-side.
//!
//! Pre-ComfyUI and model-switch eviction for local OpenAI-compatible hosts
//! dispatches according to `LLM_EVICT_MODE` (`auto` | `omlx` | `ollama` |
//! `none`). Anthropic models are remote and never evicted.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use actix_web_lab::sse;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use futures_util::StreamExt;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};

use crate::settings::EvictMode;
use crate::AppState;

const ANTHROPIC_VERSION: &str = "2023-06-01";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ModelProvider {
    #[default]
    OpenAi,
    Anthropic,
}

/// JSON Schema tool definition passed to either OpenAI (`tools[].function`)
/// or Anthropic (`tools[]`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
}

/// A single tool invocation requested by the model.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: serde_json::Value,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
    /// Base64-encoded images (no `data:` prefix). Serialized into OpenAI
    /// `image_url` parts or Anthropic `image` source blocks when non-empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<Vec<String>>,
    /// Tool invocations requested by an `assistant` turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    /// Correlation ID on a `tool` result message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// Optional tool name on a `tool` result message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
}

impl ChatMessage {
    pub fn text(role: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            content: content.into(),
            images: None,
            tool_calls: None,
            tool_call_id: None,
            tool_name: None,
        }
    }

    pub fn user_with_images(content: impl Into<String>, images: Vec<String>) -> Self {
        Self {
            role: "user".into(),
            content: content.into(),
            images: if images.is_empty() {
                None
            } else {
                Some(images)
            },
            tool_calls: None,
            tool_call_id: None,
            tool_name: None,
        }
    }

    pub fn assistant_tool_calls(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: "assistant".into(),
            content: content.into(),
            images: None,
            tool_calls: if tool_calls.is_empty() {
                None
            } else {
                Some(tool_calls)
            },
            tool_call_id: None,
            tool_name: None,
        }
    }

    pub fn tool_result(
        tool_call_id: impl Into<String>,
        tool_name: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            role: "tool".into(),
            content: content.into(),
            images: None,
            tool_calls: None,
            tool_call_id: Some(tool_call_id.into()),
            tool_name: Some(tool_name.into()),
        }
    }
}

/// Generation stats emitted at the end of a streaming turn. Forwarded as a
/// `stats` SSE event so the UI can render tokens + tokens/sec under the
/// assistant bubble.
#[derive(Debug, Clone, Copy, Default)]
pub struct ChatStats {
    pub tokens: u32,
    pub prompt_tokens: u32,
    pub tokens_per_sec: f32,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct ModelCapabilities {
    pub vision: bool,
    pub tools: bool,
    pub chat: bool,
    pub capabilities: Vec<String>,
    pub families: Vec<String>,
}

/// One model entry from `GET /v1/models` (OpenAI-compatible or Anthropic).
/// Extra optional metadata fields (`model_type`/`type`, `capabilities`,
/// `input`) are populated by servers like oMLX when available and safely
/// ignored when absent.
#[derive(Debug, Deserialize, Clone)]
pub struct OpenAiModel {
    pub id: String,
    #[serde(default, alias = "type")]
    pub model_type: Option<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub input: Vec<String>,
    #[serde(skip)]
    pub provider: ModelProvider,
}

#[derive(Debug, Deserialize)]
struct ModelsListResponse {
    #[serde(default)]
    data: Vec<OpenAiModel>,
}

fn with_openai_auth(state: &AppState, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    match state.settings.llm_api_key.as_deref() {
        Some(key) => req.bearer_auth(key),
        None => req,
    }
}

fn with_anthropic_auth(
    state: &AppState,
    req: reqwest::RequestBuilder,
) -> Result<reqwest::RequestBuilder, ChatStreamError> {
    let key = state
        .settings
        .anthropic_api_key
        .as_deref()
        .ok_or(ChatStreamError::NotConfigured("ANTHROPIC_API_KEY"))?;
    Ok(req
        .header("x-api-key", key)
        .header("anthropic-version", ANTHROPIC_VERSION))
}

/// Decide whether `model` should be routed to Anthropic's Messages API
/// rather than the OpenAI-compatible upstream.
pub fn is_anthropic_model(state: &AppState, model: &str) -> bool {
    if !state.settings.has_anthropic() {
        return false;
    }
    if !state.settings.has_openai() {
        return true;
    }
    if let Ok(known) = state.anthropic_models.lock() {
        if known.contains(model) {
            return true;
        }
    }
    model.to_ascii_lowercase().starts_with("claude-")
}

/// Sniff the MIME type of a raw base64 image string by decoding only the
/// first few bytes. Falls back to `image/png`.
fn sniff_b64_mime(b64: &str) -> &'static str {
    let prefix: String = b64
        .chars()
        .filter(|c| !c.is_whitespace())
        .take(16)
        .collect();
    // Base64 length must be a multiple of 4 for strict decoding; trim to
    // the nearest 4-char boundary.
    let aligned_len = prefix.len() - (prefix.len() % 4);
    if aligned_len >= 4 {
        if let Ok(bytes) = B64.decode(&prefix[..aligned_len]) {
            if let Some(mime) = crate::image_kind::detect(&bytes) {
                return mime;
            }
        }
    }
    "image/png"
}

fn serialize_openai_message(msg: &ChatMessage) -> serde_json::Value {
    if msg.role == "tool" {
        let mut obj = serde_json::json!({
            "role": "tool",
            "content": msg.content,
        });
        if let Some(id) = &msg.tool_call_id {
            obj["tool_call_id"] = serde_json::Value::String(id.clone());
        }
        if let Some(name) = &msg.tool_name {
            obj["name"] = serde_json::Value::String(name.clone());
        }
        return obj;
    }
    if msg.role == "assistant" {
        if let Some(calls) = msg.tool_calls.as_ref().filter(|c| !c.is_empty()) {
            let serialized_calls: Vec<serde_json::Value> = calls
                .iter()
                .map(|c| {
                    serde_json::json!({
                        "id": c.id,
                        "type": "function",
                        "function": {
                            "name": c.name,
                            "arguments": c.arguments.to_string(),
                        }
                    })
                })
                .collect();
            let content = if msg.content.is_empty() {
                serde_json::Value::Null
            } else {
                serde_json::Value::String(msg.content.clone())
            };
            return serde_json::json!({
                "role": "assistant",
                "content": content,
                "tool_calls": serialized_calls,
            });
        }
    }
    match &msg.images {
        Some(imgs) if !imgs.is_empty() => {
            let mut parts = Vec::with_capacity(imgs.len() + 1);
            if !msg.content.is_empty() {
                parts.push(serde_json::json!({
                    "type": "text",
                    "text": msg.content,
                }));
            }
            for b64 in imgs {
                let mime = sniff_b64_mime(b64);
                parts.push(serde_json::json!({
                    "type": "image_url",
                    "image_url": {
                        "url": format!("data:{mime};base64,{b64}"),
                    },
                }));
            }
            serde_json::json!({
                "role": msg.role,
                "content": parts,
            })
        }
        _ => serde_json::json!({
            "role": msg.role,
            "content": msg.content,
        }),
    }
}

fn serialize_openai_messages(messages: &[ChatMessage]) -> Vec<serde_json::Value> {
    messages.iter().map(serialize_openai_message).collect()
}

fn serialize_openai_tools(tools: &[ToolDef]) -> Vec<serde_json::Value> {
    tools
        .iter()
        .map(|t| {
            serde_json::json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.input_schema,
                }
            })
        })
        .collect()
}

/// Convert internal messages into Anthropic's `(system, messages)` shape.
/// System turns are combined into a single top-level prompt with ephemeral
/// cache control; consecutive messages mapping to the same role (e.g.
/// multiple `tool` results) are merged so roles strictly alternate.
fn serialize_anthropic_messages(
    messages: &[ChatMessage],
) -> (Option<serde_json::Value>, Vec<serde_json::Value>) {
    let mut system_parts: Vec<&str> = Vec::new();
    let mut out: Vec<(String, Vec<serde_json::Value>)> = Vec::new();

    for msg in messages {
        if msg.role == "system" {
            let t = msg.content.trim();
            if !t.is_empty() {
                system_parts.push(t);
            }
            continue;
        }

        let (role, blocks) = if msg.role == "tool" {
            let tool_use_id = msg.tool_call_id.clone().unwrap_or_default();
            (
                "user".to_string(),
                vec![serde_json::json!({
                    "type": "tool_result",
                    "tool_use_id": tool_use_id,
                    "content": msg.content,
                })],
            )
        } else if msg.role == "assistant" {
            let mut b = Vec::new();
            if !msg.content.is_empty() {
                b.push(serde_json::json!({
                    "type": "text",
                    "text": msg.content,
                }));
            }
            if let Some(calls) = &msg.tool_calls {
                for c in calls {
                    let input = if c.arguments.is_object() {
                        c.arguments.clone()
                    } else {
                        serde_json::json!({})
                    };
                    b.push(serde_json::json!({
                        "type": "tool_use",
                        "id": c.id,
                        "name": c.name,
                        "input": input,
                    }));
                }
            }
            if b.is_empty() {
                b.push(serde_json::json!({ "type": "text", "text": "" }));
            }
            ("assistant".to_string(), b)
        } else {
            let mut b = Vec::new();
            if let Some(imgs) = &msg.images {
                for raw in imgs {
                    let mime = sniff_b64_mime(raw);
                    b.push(serde_json::json!({
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": mime,
                            "data": raw,
                        }
                    }));
                }
            }
            if !msg.content.is_empty() || b.is_empty() {
                b.push(serde_json::json!({
                    "type": "text",
                    "text": msg.content,
                }));
            }
            ("user".to_string(), b)
        };

        if let Some((last_role, last_blocks)) = out.last_mut() {
            if *last_role == role {
                last_blocks.extend(blocks);
                continue;
            }
        }
        out.push((role, blocks));
    }

    let system = if system_parts.is_empty() {
        None
    } else {
        Some(serde_json::json!([{
            "type": "text",
            "text": system_parts.join("\n\n"),
            "cache_control": { "type": "ephemeral" },
        }]))
    };

    let serialized = out
        .into_iter()
        .map(|(role, content)| serde_json::json!({ "role": role, "content": content }))
        .collect();
    (system, serialized)
}

fn serialize_anthropic_tools(tools: &[ToolDef]) -> Vec<serde_json::Value> {
    let last = tools.len().saturating_sub(1);
    tools
        .iter()
        .enumerate()
        .map(|(idx, t)| {
            let mut obj = serde_json::json!({
                "name": t.name,
                "description": t.description,
                "input_schema": t.input_schema,
            });
            if idx == last {
                obj["cache_control"] = serde_json::json!({ "type": "ephemeral" });
            }
            obj
        })
        .collect()
}

async fn list_openai_models(state: &AppState) -> Result<Vec<OpenAiModel>, ChatStreamError> {
    let base = state
        .settings
        .llm_base_url()
        .ok_or(ChatStreamError::NotConfigured("LLM_URL"))?;
    let url = format!("{base}/v1/models");
    let parsed: ModelsListResponse = with_openai_auth(state, state.http_client.get(&url))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(parsed
        .data
        .into_iter()
        .map(|mut m| {
            m.provider = ModelProvider::OpenAi;
            m
        })
        .collect())
}

async fn list_anthropic_models(state: &AppState) -> Result<Vec<OpenAiModel>, ChatStreamError> {
    if !state.settings.anthropic_models.is_empty() {
        let models: Vec<OpenAiModel> = state
            .settings
            .anthropic_models
            .iter()
            .map(|id| OpenAiModel {
                id: id.clone(),
                model_type: Some("anthropic".into()),
                capabilities: vec!["chat".into(), "vision".into(), "tools".into()],
                input: vec!["text".into(), "image".into()],
                provider: ModelProvider::Anthropic,
            })
            .collect();
        if let Ok(mut known) = state.anthropic_models.lock() {
            for m in &models {
                known.insert(m.id.clone());
            }
        }
        return Ok(models);
    }

    let url = format!(
        "{}/v1/models?limit=100",
        state.settings.anthropic_base_url()
    );
    let parsed: ModelsListResponse = with_anthropic_auth(state, state.http_client.get(&url))?
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let models: Vec<OpenAiModel> = parsed
        .data
        .into_iter()
        .filter(|m| !m.id.is_empty())
        .map(|mut m| {
            m.provider = ModelProvider::Anthropic;
            m
        })
        .collect();
    if let Ok(mut known) = state.anthropic_models.lock() {
        for m in &models {
            known.insert(m.id.clone());
        }
    }
    Ok(models)
}

/// List models across all configured LLM providers (OpenAI-compatible
/// and/or Anthropic). In hybrid mode, if one upstream is temporarily
/// unreachable, models from the healthy provider are still returned.
pub async fn list_models(state: &AppState) -> Result<Vec<OpenAiModel>, ChatStreamError> {
    let mut out = Vec::new();
    let mut last_err: Option<ChatStreamError> = None;
    let mut any_ok = false;

    if state.settings.has_openai() {
        match list_openai_models(state).await {
            Ok(v) => {
                any_ok = true;
                out.extend(v);
            }
            Err(e) => {
                tracing::warn!("openai list_models failed: {e}");
                last_err = Some(e);
            }
        }
    }

    if state.settings.has_anthropic() {
        match list_anthropic_models(state).await {
            Ok(v) => {
                any_ok = true;
                out.extend(v);
            }
            Err(e) => {
                tracing::warn!("anthropic list_models failed: {e}");
                last_err = Some(e);
            }
        }
    }

    if any_ok {
        Ok(out)
    } else {
        Err(last_err.unwrap_or(ChatStreamError::NotConfigured(
            "LLM_URL or ANTHROPIC_API_KEY",
        )))
    }
}

/// Classify a model's capabilities from `/v1/models` metadata (when the
/// server provides it) plus configured overrides and well-known family
/// heuristics.
pub fn infer_capabilities(
    state: &AppState,
    model_id: &str,
    meta: Option<&OpenAiModel>,
) -> ModelCapabilities {
    if meta.is_some_and(|m| m.provider == ModelProvider::Anthropic)
        || (meta.is_none() && is_anthropic_model(state, model_id))
    {
        return ModelCapabilities {
            vision: true,
            tools: true,
            chat: true,
            capabilities: vec!["completion".into(), "vision".into(), "tools".into()],
            families: vec!["anthropic".into()],
        };
    }

    let lower = model_id.to_ascii_lowercase();
    let meta_type = meta
        .and_then(|m| m.model_type.as_deref())
        .map(|s| s.to_ascii_lowercase());
    let meta_caps: Vec<String> = meta
        .map(|m| {
            m.capabilities
                .iter()
                .map(|c| c.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let meta_inputs: Vec<String> = meta
        .map(|m| m.input.iter().map(|i| i.to_ascii_lowercase()).collect())
        .unwrap_or_default();

    let is_embedding = matches!(meta_type.as_deref(), Some("embedding" | "embeddings"))
        || meta_caps.iter().any(|c| c == "embedding")
        || state
            .settings
            .embedding_model
            .as_deref()
            .is_some_and(|cfg| cfg.eq_ignore_ascii_case(model_id))
        || lower.contains("embed");

    let is_auxiliary = matches!(
        meta_type.as_deref(),
        Some("rerank" | "reranker" | "draft" | "speculator" | "whisper" | "tts" | "audio" | "ocr")
    ) || lower.contains("rerank")
        || lower.contains("dflash");

    let explicit_chat = meta_caps
        .iter()
        .any(|c| c == "chat" || c == "completion" || c == "text");
    let chat = explicit_chat || (!is_embedding && !is_auxiliary);

    let vision_override = state
        .settings
        .llm_vision_models
        .iter()
        .any(|pat| pat == "*" || lower.contains(&pat.to_ascii_lowercase()));

    let vision_heuristic = chat
        && [
            "gemma4",
            "gemma-4",
            "gemma3",
            "gemma-3",
            "qwen2-vl",
            "qwen2.5-vl",
            "qwen3-vl",
            "qwen3.5",
            "qwen3.6",
            "qwen3.8",
            "qwen4",
            "qwen-4",
            "-vl",
            "_vl",
            "vision",
            "llava",
            "pixtral",
            "minicpm-v",
            "internvl",
            "gpt-4o",
            "gpt-4.1",
            "gpt-5",
            "claude-3",
            "claude-4",
            "claude-sonnet",
            "claude-opus",
            "claude-haiku",
            "gemini",
        ]
        .iter()
        .any(|pat| lower.contains(pat));

    let vision = chat
        && (meta_caps.iter().any(|c| c == "vision")
            || matches!(meta_type.as_deref(), Some("vlm" | "vision" | "multimodal"))
            || meta_inputs.iter().any(|i| i == "image" || i == "vision")
            || vision_override
            || vision_heuristic);

    let tools_heuristic = chat
        && [
            "gemma4", "gemma-4", "qwen2.5", "qwen3", "qwen4", "qwen-4", "llama3", "llama-3",
            "llama-4", "mistral", "devstral", "deepseek", "glm-", "gpt-4", "gpt-5", "o1", "o3",
            "o4", "claude-", "gemini",
        ]
        .iter()
        .any(|pat| lower.contains(pat));

    let tools = chat && (meta_caps.iter().any(|c| c == "tools") || tools_heuristic);

    let mut capabilities = Vec::new();
    if chat {
        capabilities.push("completion".to_string());
    }
    if is_embedding {
        capabilities.push("embedding".to_string());
    }
    if vision {
        capabilities.push("vision".to_string());
    }
    if tools {
        capabilities.push("tools".to_string());
    }

    let mut families = Vec::new();
    if let Some(t) = meta_type {
        families.push(t);
    }

    ModelCapabilities {
        vision,
        tools,
        chat,
        capabilities,
        families,
    }
}

/// Resolve capabilities for a single model. Checks `/v1/models` metadata if
/// reachable, then falls back to name/config inference so `/api/models/caps`
/// works against any configured provider.
pub async fn show_capabilities(
    state: &AppState,
    model: &str,
) -> Result<ModelCapabilities, ChatStreamError> {
    let models = list_models(state).await?;
    let meta = models.iter().find(|m| m.id == model);
    Ok(infer_capabilities(state, model, meta))
}

/// Return installed models that support embeddings (OpenAI-compatible
/// upstream only — Anthropic exposes no embeddings endpoint).
pub async fn list_embedding_models(state: &AppState) -> Result<Vec<String>, ChatStreamError> {
    if !state.settings.has_openai() {
        return Ok(Vec::new());
    }
    let models = list_openai_models(state).await?;
    let mut out = Vec::new();
    for m in models {
        if m.id.is_empty() {
            continue;
        }
        let caps = infer_capabilities(state, &m.id, Some(&m));
        state.caps_cache.set(m.id.clone(), caps.clone()).await;
        if caps.capabilities.iter().any(|c| c == "embedding") {
            out.push(m.id);
        }
    }
    Ok(out)
}

/// Proactively unload the previously active local chat model when a turn
/// switches to a different model (e.g. Gemma 4 → Qwen 4, or local → Claude).
/// Remote Anthropic models are never evicted or tracked as resident locally.
pub async fn evict_if_switched(state: &AppState, next_model: &str) {
    let next_is_remote = is_anthropic_model(state, next_model);
    let previous = {
        let mut guard = state.last_chat_model.lock().await;
        let prev = guard.as_deref().and_then(|p| {
            if next_is_remote || p != next_model {
                Some(p.to_string())
            } else {
                None
            }
        });
        *guard = if next_is_remote {
            None
        } else {
            Some(next_model.to_string())
        };
        prev
    };
    if let Some(prev) = previous {
        tracing::info!(from = %prev, to = %next_model, "switching chat model — evicting previous");
        evict(state, &prev).await;
    }
}

/// Evict the given model plus whichever local chat model was last active (if
/// different) and clear the tracked active model. Used before invoking
/// ComfyUI so diffusion jobs start with maximum free unified memory.
pub async fn evict_before_comfy(state: &AppState, model_hint: &str) {
    let previous = {
        let mut guard = state.last_chat_model.lock().await;
        guard.take()
    };
    if !is_anthropic_model(state, model_hint) {
        evict(state, model_hint).await;
    }
    if let Some(prev) = previous {
        if prev != model_hint && !is_anthropic_model(state, &prev) {
            evict(state, &prev).await;
        }
    }
}

/// Hint the local LLM server to unload `model` from unified memory / VRAM
/// before ComfyUI runs. Best-effort — logs on failure and never propagates.
pub async fn evict(state: &AppState, model: &str) {
    if !state.settings.has_openai() || is_anthropic_model(state, model) {
        return;
    }
    match state.settings.llm_evict_mode {
        EvictMode::None => {}
        EvictMode::Omlx => {
            let _ = evict_omlx(state, model).await;
        }
        EvictMode::Ollama => {
            evict_ollama(state, model).await;
        }
        EvictMode::Auto => {
            if !evict_omlx(state, model).await {
                evict_ollama(state, model).await;
            }
        }
    }
}

/// Returns `true` if the oMLX unload endpoint handled the request (2xx, or
/// a non-404/405 status meaning the route exists); returns `false` on
/// 404/405 so `EvictMode::Auto` can fall back to Ollama.
async fn evict_omlx(state: &AppState, model: &str) -> bool {
    let Some(base) = state.settings.llm_base_url() else {
        return true;
    };
    let raw_url = format!("{base}/admin/api/models/{model}/unload");
    match with_openai_auth(state, state.http_client.post(&raw_url))
        .send()
        .await
    {
        Ok(res) if res.status().is_success() => true,
        Ok(res)
            if matches!(
                res.status(),
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
            ) =>
        {
            if model.contains('/') {
                let encoded = model.replace('/', "%2F");
                let enc_url = format!("{base}/admin/api/models/{encoded}/unload");
                if let Ok(r2) = with_openai_auth(state, state.http_client.post(&enc_url))
                    .send()
                    .await
                {
                    if r2.status().is_success() {
                        return true;
                    }
                    if !matches!(
                        r2.status(),
                        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
                    ) {
                        tracing::warn!("omlx evict({model}) returned {}", r2.status());
                        return true;
                    }
                }
            }
            false
        }
        Ok(res) => {
            tracing::warn!("omlx evict({model}) returned {}", res.status());
            true
        }
        Err(e) => {
            tracing::warn!("omlx evict({model}) request failed: {e}");
            true
        }
    }
}

async fn evict_ollama(state: &AppState, model: &str) {
    let Some(base) = state.settings.llm_base_url() else {
        return;
    };
    let url = format!("{base}/api/generate");
    let body = serde_json::json!({
        "model": model,
        "prompt": "",
        "keep_alive": 0,
        "stream": false,
    });
    match with_openai_auth(state, state.http_client.post(&url).json(&body))
        .send()
        .await
    {
        Ok(res) => {
            if let Err(e) = res.error_for_status() {
                tracing::warn!("ollama evict({model}) upstream returned error: {e}");
            }
        }
        Err(e) => tracing::warn!("ollama evict({model}) request failed: {e}"),
    }
}

#[derive(Debug, Deserialize)]
struct OpenAiChatResponse {
    #[serde(default)]
    choices: Vec<OpenAiChoice>,
}

#[derive(Debug, Deserialize)]
struct OpenAiChoice {
    #[serde(default)]
    message: Option<OpenAiChoiceMessage>,
}

#[derive(Debug, Deserialize)]
struct OpenAiChoiceMessage {
    #[serde(default)]
    content: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AnthropicMessageResponse {
    #[serde(default)]
    content: Vec<AnthropicContentBlock>,
}

#[derive(Debug, Deserialize)]
struct AnthropicContentBlock {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    text: Option<String>,
}

/// Non-streaming chat completion helper shared by title summarization,
/// image description, prompt refinement, and web-search query rewriting.
/// Dispatches to Anthropic or OpenAI based on `model`.
pub async fn complete_chat(
    state: &AppState,
    model: &str,
    messages: &[ChatMessage],
    json_mode: bool,
) -> Result<String, ChatStreamError> {
    if is_anthropic_model(state, model) {
        return complete_anthropic_chat(state, model, messages).await;
    }

    let base = state
        .settings
        .llm_base_url()
        .ok_or(ChatStreamError::NotConfigured("LLM_URL"))?;
    let url = format!("{base}/v1/chat/completions");
    let mut body = serde_json::json!({
        "model": model,
        "messages": serialize_openai_messages(messages),
        "stream": false,
    });
    if json_mode {
        body["response_format"] = serde_json::json!({ "type": "json_object" });
    }

    let res = with_openai_auth(state, state.http_client.post(&url).json(&body))
        .send()
        .await?
        .error_for_status()?;
    let parsed: OpenAiChatResponse = res.json().await?;
    let content = parsed
        .choices
        .into_iter()
        .next()
        .and_then(|c| c.message)
        .and_then(|m| m.content)
        .unwrap_or_default();
    Ok(content)
}

async fn complete_anthropic_chat(
    state: &AppState,
    model: &str,
    messages: &[ChatMessage],
) -> Result<String, ChatStreamError> {
    let url = format!("{}/v1/messages", state.settings.anthropic_base_url());
    let (system, anth_messages) = serialize_anthropic_messages(messages);
    let mut body = serde_json::json!({
        "model": model,
        "max_tokens": state.settings.anthropic_max_tokens,
        "messages": anth_messages,
        "stream": false,
    });
    if let Some(sys) = system {
        body["system"] = sys;
    }

    let res = with_anthropic_auth(state, state.http_client.post(&url).json(&body))?
        .send()
        .await?;
    if !res.status().is_success() {
        let status = res.status();
        let text = res.text().await.unwrap_or_default();
        return Err(ChatStreamError::Upstream(format!(
            "anthropic {status}: {}",
            extract_anthropic_error(&text)
        )));
    }
    let parsed: AnthropicMessageResponse = res.json().await?;
    let mut out = String::new();
    for block in parsed.content {
        if block.kind == "text" {
            if let Some(t) = block.text {
                out.push_str(&t);
            }
        }
    }
    Ok(out)
}

fn extract_anthropic_error(body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
        if let Some(msg) = v
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(|m| m.as_str())
        {
            return msg.to_string();
        }
    }
    body.chars().take(300).collect()
}

/// Ask the model for a 3-6 word title summarizing one back-and-forth.
/// Non-streaming; returns the cleaned title or an error.
pub async fn summarize_title(
    state: Arc<AppState>,
    model: &str,
    user_msg: &str,
    assistant_msg: &str,
) -> Result<String, ChatStreamError> {
    let user_excerpt: String = user_msg.chars().take(500).collect();
    let asst_excerpt: String = assistant_msg.chars().take(500).collect();

    let messages = vec![
        ChatMessage::text(
            "system",
            "You name conversations. Reply with a 3 to 6 word lowercase title \
             summarizing the conversation. No quotes. No punctuation. \
             No markdown. No prefixes like 'title:'. Just the title.",
        ),
        ChatMessage::text(
            "user",
            format!(
                "user: {user_excerpt}\n\nassistant: {asst_excerpt}\n\n\
                 Reply with only the title."
            ),
        ),
    ];

    let raw = complete_chat(&state, model, &messages, false).await?;
    Ok(sanitize_title(&raw))
}

/// Ask a vision-capable chat model to describe a generated image. The
/// description is used as context for follow-up image-gen turns when the
/// user has the prompt-refiner toggle off.
pub async fn describe_image(
    state: Arc<AppState>,
    model: &str,
    image_b64: &str,
) -> Result<String, ChatStreamError> {
    let messages = vec![
        ChatMessage::text(
            "system",
            "Describe the supplied image in one paragraph as if it \
             were a detailed image-generation prompt. Cover subject, \
             composition, framing, lighting, materials, mood, and any \
             distinctive style. Plain text. No preamble, no quotes, no \
             markdown, no commentary.",
        ),
        ChatMessage::user_with_images("describe this image", vec![image_b64.to_string()]),
    ];

    let raw = complete_chat(&state, model, &messages, false).await?;
    Ok(raw.trim().to_string())
}

/// Rewritten positive prompt plus a list of failure modes to drive the
/// negative branch of an inpaint / txt2img workflow.
#[derive(Debug, Clone, Default)]
pub struct RefinedPrompt {
    pub positive: String,
    pub negative: String,
}

/// Expand a user's image-gen prompt into a detailed prompt, using the
/// conversation history so follow-ups ("make it night", "same scene in
/// winter") build on prior turns.
pub async fn refine_image_prompt(
    state: Arc<AppState>,
    model: &str,
    system_prompt: &str,
    history: &[ChatMessage],
) -> Result<RefinedPrompt, ChatStreamError> {
    let composite_system = format!(
        "{system_prompt}\n\nReturn STRICT JSON with two string fields:\n\
         - \"positive\": the rewritten prompt, following all the rules above. \
         One paragraph, plain text, no markdown.\n\
         - \"negative\": a short comma-separated list (6-10 items) of failure modes \
         the image generator should avoid for this kind of request — typical diffusion \
         glitches such as anatomical errors, duplicated objects, broken geometry, \
         floating elements, extra fingers, melted faces, illegible text, etc. \
         Terse phrases, no full sentences.\n\
         Output the JSON object only — no markdown fences, no preamble, no commentary."
    );
    let mut messages = Vec::with_capacity(history.len() + 1);
    messages.push(ChatMessage::text("system", composite_system));
    messages.extend(history.iter().cloned());

    let raw = complete_chat(&state, model, &messages, true).await?;
    Ok(parse_refined_prompt(raw.trim()))
}

fn parse_refined_prompt(raw: &str) -> RefinedPrompt {
    let trimmed = raw.trim();
    let stripped = strip_code_fence(trimmed);
    #[derive(serde::Deserialize)]
    struct Shape {
        #[serde(default)]
        positive: String,
        #[serde(default)]
        negative: String,
    }
    match serde_json::from_str::<Shape>(stripped) {
        Ok(s) => RefinedPrompt {
            positive: s.positive.trim().to_string(),
            negative: s.negative.trim().to_string(),
        },
        Err(e) => {
            tracing::warn!("refiner JSON parse failed: {e}; treating reply as positive-only");
            RefinedPrompt {
                positive: trimmed.to_string(),
                negative: String::new(),
            }
        }
    }
}

fn strip_code_fence(s: &str) -> &str {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix("```json") {
        return rest.trim_start().trim_end_matches("```").trim();
    }
    if let Some(rest) = s.strip_prefix("```") {
        return rest.trim_start().trim_end_matches("```").trim();
    }
    s
}

fn sanitize_title(raw: &str) -> String {
    let cleaned: String = raw
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches(|c: char| c == '"' || c == '\'' || c == '.' || c == '`')
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace() || matches!(*c, '-' | '_' | '/'))
        .collect();
    cleaned
        .split_whitespace()
        .take(8)
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Deserialize)]
struct OpenAiEmbedResponse {
    #[serde(default)]
    data: Vec<OpenAiEmbedItem>,
}

#[derive(Debug, Deserialize)]
struct OpenAiEmbedItem {
    #[serde(default)]
    embedding: Vec<f32>,
}

/// Call `POST /v1/embeddings` on the OpenAI-compatible upstream. Returns
/// the float vector or an empty Vec when no OpenAI upstream is configured
/// or the response came back malformed.
pub async fn embed_text(
    state: &AppState,
    model: &str,
    text: &str,
) -> Result<Vec<f32>, ChatStreamError> {
    let Some(base) = state.settings.llm_base_url() else {
        return Ok(Vec::new());
    };
    let url = format!("{base}/v1/embeddings");
    let body = serde_json::json!({ "model": model, "input": text });
    let res = with_openai_auth(state, state.http_client.post(&url).json(&body))
        .send()
        .await?
        .error_for_status()?;
    let parsed: OpenAiEmbedResponse = res.json().await?;
    Ok(parsed
        .data
        .into_iter()
        .next()
        .map(|d| d.embedding)
        .unwrap_or_default())
}

pub fn resolve_model(state: &AppState, requested: Option<&str>) -> String {
    state
        .settings
        .llm_model_lock
        .clone()
        .or_else(|| requested.map(str::to_string))
        .or_else(|| {
            if !state.settings.has_openai() && state.settings.has_anthropic() {
                state
                    .settings
                    .anthropic_models
                    .first()
                    .cloned()
                    .or_else(|| Some("claude-sonnet-4-6".into()))
            } else {
                None
            }
        })
        .unwrap_or_else(|| "llama3.1".into())
}

#[derive(Debug, Deserialize)]
struct OpenAiStreamChunk {
    #[serde(default)]
    choices: Vec<OpenAiStreamChoice>,
    #[serde(default)]
    usage: Option<OpenAiUsage>,
    #[serde(default)]
    timings: Option<OpenAiTimings>,
}

#[derive(Debug, Deserialize)]
struct OpenAiStreamChoice {
    #[serde(default)]
    delta: Option<OpenAiStreamDelta>,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenAiStreamDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<OpenAiToolCallDelta>,
}

#[derive(Debug, Deserialize)]
struct OpenAiToolCallDelta {
    #[serde(default)]
    index: usize,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<OpenAiFunctionDelta>,
}

#[derive(Debug, Deserialize)]
struct OpenAiFunctionDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenAiUsage {
    #[serde(default)]
    prompt_tokens: Option<u32>,
    #[serde(default)]
    completion_tokens: Option<u32>,
    #[serde(default)]
    completion_tokens_per_second: Option<f32>,
}

#[derive(Debug, Deserialize)]
struct OpenAiTimings {
    #[serde(default)]
    predicted_per_second: Option<f32>,
}

#[derive(Debug)]
pub struct StreamOutcome {
    /// Accumulated assistant text — populated even when the stream was
    /// aborted before completion.
    pub content: String,
    /// Tool invocations requested by the model in this round (empty for a
    /// normal final answer).
    pub tool_calls: Vec<ToolCall>,
    /// `true` if the upstream completed cleanly; `false` if the client
    /// disconnected, the user pressed stop, or the stream ended prematurely.
    pub completed: bool,
    /// Generation stats, populated when the upstream reported `usage`.
    pub stats: Option<ChatStats>,
}

/// Stream a chat completion with no tools.
pub async fn stream_chat<F>(
    state: Arc<AppState>,
    model: &str,
    messages: Vec<ChatMessage>,
    on_delta: F,
) -> Result<StreamOutcome, ChatStreamError>
where
    F: FnMut(&str) -> bool,
{
    stream_chat_with_tools(state, model, &messages, &[], on_delta).await
}

/// Stream a chat completion (OpenAI or Anthropic) with optional tool
/// definitions. `on_delta` is called for each non-empty text chunk;
/// returning `false` aborts the loop and returns partial `content`.
pub async fn stream_chat_with_tools<F>(
    state: Arc<AppState>,
    model: &str,
    messages: &[ChatMessage],
    tools: &[ToolDef],
    on_delta: F,
) -> Result<StreamOutcome, ChatStreamError>
where
    F: FnMut(&str) -> bool,
{
    if is_anthropic_model(&state, model) {
        stream_anthropic_chat(state, model, messages, tools, on_delta).await
    } else {
        stream_openai_chat(state, model, messages, tools, on_delta).await
    }
}

async fn stream_openai_chat<F>(
    state: Arc<AppState>,
    model: &str,
    messages: &[ChatMessage],
    tools: &[ToolDef],
    mut on_delta: F,
) -> Result<StreamOutcome, ChatStreamError>
where
    F: FnMut(&str) -> bool,
{
    let base = state
        .settings
        .llm_base_url()
        .ok_or(ChatStreamError::NotConfigured("LLM_URL"))?;
    let url = format!("{base}/v1/chat/completions");
    let mut body = serde_json::json!({
        "model": model,
        "messages": serialize_openai_messages(messages),
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if !tools.is_empty() {
        body["tools"] = serde_json::Value::Array(serialize_openai_tools(tools));
    }

    let req_started = Instant::now();
    let res = with_openai_auth(&state, state.http_client.post(&url).json(&body))
        .send()
        .await
        .map_err(ChatStreamError::Http)?
        .error_for_status()
        .map_err(ChatStreamError::Http)?;

    let mut stream = res.bytes_stream();
    let mut buf = Vec::<u8>::new();
    let mut full = String::new();
    let mut first_delta_at: Option<Instant> = None;
    let mut saw_done = false;
    let mut saw_finish = false;
    let mut final_usage: Option<OpenAiUsage> = None;
    let mut reported_tps: Option<f32> = None;
    let mut tool_acc: BTreeMap<usize, (String, String, String)> = BTreeMap::new();

    'outer: while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(ChatStreamError::Http)?;
        buf.extend_from_slice(&bytes);

        while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            let line = std::str::from_utf8(&line)
                .unwrap_or("")
                .trim_end_matches(['\r', '\n']);
            if line.is_empty() || line.starts_with(':') {
                continue;
            }
            let Some(raw_data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = raw_data.strip_prefix(' ').unwrap_or(raw_data).trim();
            if data.is_empty() {
                continue;
            }
            if data == "[DONE]" {
                saw_done = true;
                break 'outer;
            }
            let parsed: OpenAiStreamChunk = match serde_json::from_str(data) {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!("malformed sse json chunk: {e}");
                    continue;
                }
            };
            if let Some(t) = parsed.timings.and_then(|t| t.predicted_per_second) {
                if t > 0.0 {
                    reported_tps = Some(t);
                }
            }
            if let Some(u) = parsed.usage {
                if let Some(t) = u.completion_tokens_per_second {
                    if t > 0.0 {
                        reported_tps = Some(t);
                    }
                }
                final_usage = Some(u);
            }
            for choice in parsed.choices {
                if let Some(delta) = choice.delta {
                    if let Some(content) = delta.content {
                        if !content.is_empty() {
                            if first_delta_at.is_none() {
                                first_delta_at = Some(Instant::now());
                            }
                            full.push_str(&content);
                            if !on_delta(&content) {
                                return Ok(StreamOutcome {
                                    content: full,
                                    tool_calls: Vec::new(),
                                    completed: false,
                                    stats: None,
                                });
                            }
                        }
                    }
                    for tc in delta.tool_calls {
                        let entry = tool_acc.entry(tc.index).or_default();
                        if let Some(id) = tc.id {
                            if !id.is_empty() {
                                entry.0 = id;
                            }
                        }
                        if let Some(func) = tc.function {
                            if let Some(name) = func.name {
                                if !name.is_empty() {
                                    entry.1.push_str(&name);
                                }
                            }
                            if let Some(args) = func.arguments {
                                entry.2.push_str(&args);
                            }
                        }
                    }
                }
                if let Some(reason) = choice.finish_reason {
                    tracing::debug!(reason = %reason, "openai stream finish_reason");
                    saw_finish = true;
                }
            }
        }
    }

    let tool_calls = finalize_tool_calls(tool_acc);
    let completed = saw_done || saw_finish;
    let stats = if completed {
        final_usage.and_then(|u| {
            let tokens = u.completion_tokens.unwrap_or(0);
            let prompt_tokens = u.prompt_tokens.unwrap_or(0);
            if tokens == 0 && prompt_tokens == 0 {
                return None;
            }
            let elapsed = first_delta_at
                .unwrap_or(req_started)
                .elapsed()
                .as_secs_f64();
            let tokens_per_sec = reported_tps.unwrap_or_else(|| {
                if tokens > 0 && elapsed > 0.0 {
                    (tokens as f64 / elapsed) as f32
                } else {
                    0.0
                }
            });
            Some(ChatStats {
                tokens,
                prompt_tokens,
                tokens_per_sec,
            })
        })
    } else {
        None
    };

    Ok(StreamOutcome {
        content: full,
        tool_calls,
        completed,
        stats,
    })
}

async fn stream_anthropic_chat<F>(
    state: Arc<AppState>,
    model: &str,
    messages: &[ChatMessage],
    tools: &[ToolDef],
    mut on_delta: F,
) -> Result<StreamOutcome, ChatStreamError>
where
    F: FnMut(&str) -> bool,
{
    let url = format!("{}/v1/messages", state.settings.anthropic_base_url());
    let (system, anth_messages) = serialize_anthropic_messages(messages);
    let mut body = serde_json::json!({
        "model": model,
        "max_tokens": state.settings.anthropic_max_tokens,
        "messages": anth_messages,
        "stream": true,
    });
    if let Some(sys) = system {
        body["system"] = sys;
    }
    if !tools.is_empty() {
        body["tools"] = serde_json::Value::Array(serialize_anthropic_tools(tools));
    }

    let req_started = Instant::now();
    let res = with_anthropic_auth(&state, state.http_client.post(&url).json(&body))?
        .send()
        .await
        .map_err(ChatStreamError::Http)?;
    if !res.status().is_success() {
        let status = res.status();
        let text = res.text().await.unwrap_or_default();
        return Err(ChatStreamError::Upstream(format!(
            "anthropic {status}: {}",
            extract_anthropic_error(&text)
        )));
    }

    let mut stream = res.bytes_stream();
    let mut buf = Vec::<u8>::new();
    let mut full = String::new();
    let mut first_delta_at: Option<Instant> = None;
    let mut saw_done = false;
    let mut saw_finish = false;
    let mut prompt_tokens: u32 = 0;
    let mut output_tokens: u32 = 0;
    let mut current_event = String::new();
    let mut tool_acc: BTreeMap<usize, (String, String, String)> = BTreeMap::new();

    'outer: while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(ChatStreamError::Http)?;
        buf.extend_from_slice(&bytes);

        while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            let line = std::str::from_utf8(&line)
                .unwrap_or("")
                .trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                current_event.clear();
                continue;
            }
            if line.starts_with(':') {
                continue;
            }
            if let Some(ev) = line.strip_prefix("event:") {
                current_event = ev.trim().to_string();
                continue;
            }
            let Some(raw_data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = raw_data.strip_prefix(' ').unwrap_or(raw_data).trim();
            if data.is_empty() {
                continue;
            }
            let val: serde_json::Value = match serde_json::from_str(data) {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!("malformed anthropic sse json chunk: {e}");
                    continue;
                }
            };
            let ev_type = val
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or(current_event.as_str());

            match ev_type {
                "message_start" => {
                    if let Some(u) = val.get("message").and_then(|m| m.get("usage")) {
                        let input = u.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                        let cache_read = u
                            .get("cache_read_input_tokens")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0);
                        let cache_create = u
                            .get("cache_creation_input_tokens")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0);
                        prompt_tokens = (input + cache_read + cache_create) as u32;
                        if let Some(out) = u.get("output_tokens").and_then(|v| v.as_u64()) {
                            output_tokens = output_tokens.max(out as u32);
                        }
                    }
                }
                "content_block_start" => {
                    let index = val.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                    if let Some(cb) = val.get("content_block") {
                        if cb.get("type").and_then(|v| v.as_str()) == Some("tool_use") {
                            let id = cb
                                .get("id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let name = cb
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let initial_input = cb
                                .get("input")
                                .filter(|v| v.is_object() && !v.as_object().unwrap().is_empty())
                                .map(|v| v.to_string())
                                .unwrap_or_default();
                            tool_acc.insert(index, (id, name, initial_input));
                        }
                    }
                }
                "content_block_delta" => {
                    let index = val.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                    if let Some(delta) = val.get("delta") {
                        match delta.get("type").and_then(|v| v.as_str()) {
                            Some("text_delta") => {
                                if let Some(text) = delta.get("text").and_then(|v| v.as_str()) {
                                    if !text.is_empty() {
                                        if first_delta_at.is_none() {
                                            first_delta_at = Some(Instant::now());
                                        }
                                        full.push_str(text);
                                        if !on_delta(text) {
                                            return Ok(StreamOutcome {
                                                content: full,
                                                tool_calls: Vec::new(),
                                                completed: false,
                                                stats: None,
                                            });
                                        }
                                    }
                                }
                            }
                            Some("input_json_delta") => {
                                if let Some(partial) =
                                    delta.get("partial_json").and_then(|v| v.as_str())
                                {
                                    let entry = tool_acc.entry(index).or_default();
                                    entry.2.push_str(partial);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                "message_delta" => {
                    if let Some(out) = val
                        .get("usage")
                        .and_then(|u| u.get("output_tokens"))
                        .and_then(|v| v.as_u64())
                    {
                        output_tokens = output_tokens.max(out as u32);
                    }
                    if let Some(reason) = val
                        .get("delta")
                        .and_then(|d| d.get("stop_reason"))
                        .and_then(|v| v.as_str())
                    {
                        tracing::debug!(reason = %reason, "anthropic stream stop_reason");
                        saw_finish = true;
                    }
                }
                "message_stop" => {
                    saw_done = true;
                    break 'outer;
                }
                "error" => {
                    let msg = val
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(|m| m.as_str())
                        .unwrap_or("anthropic stream error");
                    return Err(ChatStreamError::Upstream(msg.to_string()));
                }
                _ => {}
            }
        }
    }

    let tool_calls = finalize_tool_calls(tool_acc);
    let completed = saw_done || saw_finish;
    let stats = if completed && (output_tokens > 0 || prompt_tokens > 0) {
        let elapsed = first_delta_at
            .unwrap_or(req_started)
            .elapsed()
            .as_secs_f64();
        let tokens_per_sec = if output_tokens > 0 && elapsed > 0.0 {
            (output_tokens as f64 / elapsed) as f32
        } else {
            0.0
        };
        Some(ChatStats {
            tokens: output_tokens,
            prompt_tokens,
            tokens_per_sec,
        })
    } else {
        None
    };

    Ok(StreamOutcome {
        content: full,
        tool_calls,
        completed,
        stats,
    })
}

fn finalize_tool_calls(acc: BTreeMap<usize, (String, String, String)>) -> Vec<ToolCall> {
    acc.into_iter()
        .filter_map(|(idx, (id, name, raw_args))| {
            if name.is_empty() {
                return None;
            }
            let id = if id.is_empty() {
                format!("call_{idx}")
            } else {
                id
            };
            let trimmed = raw_args.trim();
            let arguments = if trimmed.is_empty() {
                serde_json::json!({})
            } else {
                serde_json::from_str::<serde_json::Value>(trimmed).unwrap_or_else(|e| {
                    tracing::warn!(tool = %name, error = %e, "tool arguments were not valid json");
                    serde_json::json!({})
                })
            };
            Some(ToolCall {
                id,
                name,
                arguments,
            })
        })
        .collect()
}

#[derive(thiserror::Error, Debug)]
pub enum ChatStreamError {
    #[error("upstream http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("upstream error: {0}")]
    Upstream(String),
    #[error("provider not configured: {0}")]
    NotConfigured(&'static str),
    #[error("upstream returned no image data")]
    EmptyImage,
    #[error("comfyui job timed out before producing output")]
    ComfyTimeout,
    #[error("client disconnected — comfyui job cancelled")]
    Cancelled,
}

/// Helper to wrap a delta into an SSE event with `event: delta`.
pub fn sse_delta(content: &str) -> sse::Event {
    sse::Event::Data(sse::Data::new(content).event("delta"))
}

/// Helper to emit a typed JSON event.
pub fn sse_json(event: &str, value: &serde_json::Value) -> sse::Event {
    sse::Event::Data(sse::Data::new(value.to_string()).event(event))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::create_test_state;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn state_for(
        url: Option<String>,
        evict_mode: EvictMode,
        api_key: Option<&str>,
    ) -> Arc<AppState> {
        let base = create_test_state();
        let mut settings = base.settings.clone();
        settings.llm_url = url;
        settings.llm_evict_mode = evict_mode;
        settings.llm_api_key = api_key.map(str::to_string);
        Arc::new(AppState {
            settings,
            http_client: reqwest::Client::new(),
            storage: crate::storage::Storage::open(std::path::Path::new(":memory:")).unwrap(),
            oidc: crate::oidc::OidcLazy::new(None),
            caps_cache: crate::CapsCache::new(),
            chat_limit: crate::ratelimit::RateLimiter::per_minute(0),
            auth_limit: crate::ratelimit::RateLimiter::per_minute(0),
            image_sem: Arc::new(tokio::sync::Semaphore::new(1)),
            image_buffer: crate::image_buffer::ImageBuffer::new(),
            embed_models_available: tokio::sync::Mutex::new(None),
            active_prompts: std::sync::Mutex::new(std::collections::HashSet::new()),
            last_chat_model: tokio::sync::Mutex::new(None),
            anthropic_models: std::sync::Mutex::new(std::collections::HashSet::new()),
            mcp_oauth_pending: std::sync::Mutex::new(std::collections::HashMap::new()),
            mcp_confirmations: std::sync::Mutex::new(std::collections::HashMap::new()),
        })
    }

    fn anthropic_state(
        openai_url: Option<String>,
        anthropic_url: String,
        explicit_models: Vec<String>,
    ) -> Arc<AppState> {
        let base = create_test_state();
        let mut settings = base.settings.clone();
        settings.llm_url = openai_url;
        settings.anthropic_api_key = Some("sk-ant-test".into());
        settings.anthropic_url = anthropic_url;
        settings.anthropic_models = explicit_models.clone();
        let initial = explicit_models.into_iter().collect();
        Arc::new(AppState {
            settings,
            http_client: reqwest::Client::new(),
            storage: crate::storage::Storage::open(std::path::Path::new(":memory:")).unwrap(),
            oidc: crate::oidc::OidcLazy::new(None),
            caps_cache: crate::CapsCache::new(),
            chat_limit: crate::ratelimit::RateLimiter::per_minute(0),
            auth_limit: crate::ratelimit::RateLimiter::per_minute(0),
            image_sem: Arc::new(tokio::sync::Semaphore::new(1)),
            image_buffer: crate::image_buffer::ImageBuffer::new(),
            embed_models_available: tokio::sync::Mutex::new(None),
            active_prompts: std::sync::Mutex::new(std::collections::HashSet::new()),
            last_chat_model: tokio::sync::Mutex::new(None),
            anthropic_models: std::sync::Mutex::new(initial),
            mcp_oauth_pending: std::sync::Mutex::new(std::collections::HashMap::new()),
            mcp_confirmations: std::sync::Mutex::new(std::collections::HashMap::new()),
        })
    }

    #[test]
    fn parses_strict_json_refiner_reply() {
        let r = parse_refined_prompt(
            r#"{"positive": "a cat in a tree at golden hour", "negative": "extra fingers, blurry, deformed paws"}"#,
        );
        assert_eq!(r.positive, "a cat in a tree at golden hour");
        assert_eq!(r.negative, "extra fingers, blurry, deformed paws");
    }

    #[test]
    fn parses_json_inside_code_fence() {
        let r = parse_refined_prompt("```json\n{\"positive\":\"p\",\"negative\":\"n\"}\n```");
        assert_eq!(r.positive, "p");
        assert_eq!(r.negative, "n");
    }

    #[test]
    fn falls_back_to_positive_only_when_not_json() {
        let r = parse_refined_prompt("a plain paragraph that's not json at all");
        assert_eq!(r.positive, "a plain paragraph that's not json at all");
        assert_eq!(r.negative, "");
    }

    #[test]
    fn handles_missing_negative_field() {
        let r = parse_refined_prompt(r#"{"positive": "only positive given"}"#);
        assert_eq!(r.positive, "only positive given");
        assert_eq!(r.negative, "");
    }

    #[test]
    fn infers_caps_for_omlx_splash_and_anthropic_models() {
        let state = create_test_state();

        let gemma = infer_capabilities(&state, "mlx-community/gemma-4-26b-a4b-4bit", None);
        assert!(gemma.chat);
        assert!(gemma.vision);
        assert!(gemma.tools);

        let embed = infer_capabilities(&state, "mlx-community/embeddinggemma-300m-bf16", None);
        assert!(!embed.chat);
        assert!(embed.capabilities.contains(&"embedding".to_string()));

        let draft = infer_capabilities(&state, "incoai/Qwen3.8-27B-DFlash2", None);
        assert!(!draft.chat);

        let qwen4 = infer_capabilities(&state, "Qwen4-35B-A3B-UD-IQ4_XS", None);
        assert!(qwen4.chat);
        assert!(qwen4.vision);
        assert!(qwen4.tools);

        let claude_meta = OpenAiModel {
            id: "claude-sonnet-4-6".into(),
            model_type: None,
            capabilities: vec![],
            input: vec![],
            provider: ModelProvider::Anthropic,
        };
        let claude = infer_capabilities(&state, "claude-sonnet-4-6", Some(&claude_meta));
        assert!(claude.chat);
        assert!(claude.vision);
        assert!(claude.tools);
    }

    #[test]
    fn serializes_vision_message_as_openai_parts() {
        let png_b64 = B64.encode(b"\x89PNG\r\n\x1a\n0000");
        let msg = ChatMessage::user_with_images("what is this?", vec![png_b64.clone()]);
        let v = serialize_openai_message(&msg);
        let parts = v["content"].as_array().expect("content array");
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0]["type"], "text");
        assert_eq!(parts[1]["type"], "image_url");
        assert_eq!(
            parts[1]["image_url"]["url"],
            format!("data:image/png;base64,{png_b64}")
        );
    }

    #[test]
    fn serializes_anthropic_messages_merges_consecutive_tool_results() {
        let msgs = vec![
            ChatMessage::text("system", "Be helpful."),
            ChatMessage::text("user", "Check both."),
            ChatMessage::assistant_tool_calls(
                "",
                vec![
                    ToolCall {
                        id: "tu_1".into(),
                        name: "kb__search".into(),
                        arguments: serde_json::json!({"query": "a"}),
                    },
                    ToolCall {
                        id: "tu_2".into(),
                        name: "kb__search".into(),
                        arguments: serde_json::json!({"query": "b"}),
                    },
                ],
            ),
            ChatMessage::tool_result("tu_1", "kb__search", "res a"),
            ChatMessage::tool_result("tu_2", "kb__search", "res b"),
        ];
        let (system, anth) = serialize_anthropic_messages(&msgs);
        assert!(system.is_some());
        assert_eq!(anth.len(), 3, "user, assistant, merged user tool_results");
        assert_eq!(anth[2]["role"], "user");
        assert_eq!(anth[2]["content"].as_array().unwrap().len(), 2);
        assert_eq!(anth[2]["content"][0]["type"], "tool_result");
        assert_eq!(anth[2]["content"][1]["tool_use_id"], "tu_2");
    }

    #[tokio::test]
    async fn streams_openai_sse_and_collects_stats() {
        let server = MockServer::start().await;
        let sse_body = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"hel\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":2,\"completion_tokens_per_second\":42.5}}\n\n",
            "data: [DONE]\n\n",
        );
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(header("authorization", "Bearer secret-key"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse_body),
            )
            .mount(&server)
            .await;

        let state = state_for(
            Some(format!("{}/v1", server.uri())),
            EvictMode::None,
            Some("secret-key"),
        );
        let mut chunks = Vec::new();
        let outcome = stream_chat(
            state,
            "mlx-community/gemma-4-26b-a4b-4bit",
            vec![ChatMessage::text("user", "hi")],
            |delta| {
                chunks.push(delta.to_string());
                true
            },
        )
        .await
        .expect("stream succeeds");

        assert_eq!(outcome.content, "hello");
        assert_eq!(chunks, vec!["hel", "lo"]);
        assert!(outcome.tool_calls.is_empty());
        assert!(outcome.completed);
        let stats = outcome.stats.expect("stats present");
        assert_eq!(stats.prompt_tokens, 12);
        assert_eq!(stats.tokens, 2);
        assert!((stats.tokens_per_sec - 42.5).abs() < 1e-3);
    }

    #[tokio::test]
    async fn streams_openai_tool_calls() {
        let server = MockServer::start().await;
        let sse_body = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"kb__search\",\"arguments\":\"{\\\"qu\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"ery\\\":\\\"omlx\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        );
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse_body),
            )
            .mount(&server)
            .await;

        let state = state_for(Some(server.uri()), EvictMode::None, None);
        let tools = vec![ToolDef {
            name: "kb__search".into(),
            description: "Search KB".into(),
            input_schema: serde_json::json!({"type": "object"}),
        }];
        let outcome = stream_chat_with_tools(
            state,
            "gemma-4-26b-a4b-4bit",
            &[ChatMessage::text("user", "find omlx")],
            &tools,
            |_| true,
        )
        .await
        .expect("stream succeeds");

        assert!(outcome.completed);
        assert_eq!(
            outcome.tool_calls,
            vec![ToolCall {
                id: "call_1".into(),
                name: "kb__search".into(),
                arguments: serde_json::json!({"query": "omlx"}),
            }]
        );
    }

    #[tokio::test]
    async fn streams_anthropic_text_and_tool_use() {
        let server = MockServer::start().await;
        let sse_body = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":100,\"cache_read_input_tokens\":50,\"output_tokens\":1}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Let me check.\"}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_01\",\"name\":\"kb__search\",\"input\":{}}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"query\\\":\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"mini\\\"}\"}}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":25}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        );
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .and(header("x-api-key", "sk-ant-test"))
            .and(header("anthropic-version", ANTHROPIC_VERSION))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse_body),
            )
            .mount(&server)
            .await;

        let state = anthropic_state(None, server.uri(), vec![]);
        let tools = vec![ToolDef {
            name: "kb__search".into(),
            description: "Search KB".into(),
            input_schema: serde_json::json!({"type": "object"}),
        }];
        let mut chunks = Vec::new();
        let outcome = stream_chat_with_tools(
            state,
            "claude-sonnet-4-6",
            &[
                ChatMessage::text("system", "Use KB."),
                ChatMessage::text("user", "What runs on mini?"),
            ],
            &tools,
            |d| {
                chunks.push(d.to_string());
                true
            },
        )
        .await
        .expect("anthropic stream ok");

        assert_eq!(outcome.content, "Let me check.");
        assert_eq!(chunks, vec!["Let me check."]);
        assert!(outcome.completed);
        assert_eq!(
            outcome.tool_calls,
            vec![ToolCall {
                id: "toolu_01".into(),
                name: "kb__search".into(),
                arguments: serde_json::json!({"query": "mini"}),
            }]
        );
        let stats = outcome.stats.expect("stats");
        assert_eq!(stats.prompt_tokens, 150);
        assert_eq!(stats.tokens, 25);
    }

    #[tokio::test]
    async fn lists_models_in_hybrid_openai_and_anthropic_mode() {
        let openai = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{ "id": "gemma-4-26b-a4b-4bit" }]
            })))
            .mount(&openai)
            .await;

        let anthropic = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header("x-api-key", "sk-ant-test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{ "id": "claude-sonnet-4-6" }]
            })))
            .mount(&anthropic)
            .await;

        let state = anthropic_state(Some(openai.uri()), anthropic.uri(), vec![]);
        let models = list_models(&state).await.expect("hybrid list ok");
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["gemma-4-26b-a4b-4bit", "claude-sonnet-4-6"]);
        assert!(!is_anthropic_model(&state, "gemma-4-26b-a4b-4bit"));
        assert!(is_anthropic_model(&state, "claude-sonnet-4-6"));
    }

    #[tokio::test]
    async fn completes_non_streaming_anthropic_chat() {
        let anthropic = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .and(header("x-api-key", "sk-ant-test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "content": [{ "type": "text", "text": "mini server setup" }]
            })))
            .mount(&anthropic)
            .await;

        let state = anthropic_state(None, anthropic.uri(), vec![]);
        let title = summarize_title(
            state,
            "claude-haiku-4-5",
            "how is mini set up?",
            "via pyinfra",
        )
        .await
        .expect("title ok");
        assert_eq!(title, "mini server setup");
    }

    #[tokio::test]
    async fn embeds_via_openai_v1_embeddings() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/embeddings"))
            .and(body_partial_json(serde_json::json!({
                "model": "mlx-community/embeddinggemma-300m-bf16",
                "input": "hello world",
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{ "embedding": [0.25, -0.5, 1.0] }]
            })))
            .mount(&server)
            .await;

        let state = state_for(Some(server.uri()), EvictMode::None, None);
        let vec = embed_text(
            &state,
            "mlx-community/embeddinggemma-300m-bf16",
            "hello world",
        )
        .await
        .expect("embed ok");
        assert_eq!(vec, vec![0.25, -0.5, 1.0]);
    }

    #[tokio::test]
    async fn evict_auto_uses_omlx_then_falls_back_to_ollama() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/admin/api/models/gemma4:26b/unload"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/generate"))
            .and(body_partial_json(serde_json::json!({
                "model": "gemma4:26b",
                "keep_alive": 0,
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .expect(1)
            .mount(&server)
            .await;

        let state = state_for(Some(server.uri()), EvictMode::Auto, None);
        evict(&state, "gemma4:26b").await;
    }

    #[tokio::test]
    async fn evict_omlx_hits_admin_unload_only() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(
                "/admin/api/models/mlx-community/gemma-4-26b-a4b-4bit/unload",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"ok": true})))
            .expect(1)
            .mount(&server)
            .await;

        let state = state_for(Some(server.uri()), EvictMode::Omlx, None);
        evict(&state, "mlx-community/gemma-4-26b-a4b-4bit").await;
    }

    #[tokio::test]
    async fn evict_if_switched_unloads_previous_local_and_never_evicts_claude() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(
                "/admin/api/models/mlx-community/gemma-4-26b-a4b-4bit/unload",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"ok": true})))
            .expect(1)
            .mount(&server)
            .await;

        let mut settings = create_test_state().settings.clone();
        settings.llm_url = Some(server.uri());
        settings.llm_evict_mode = EvictMode::Omlx;
        settings.anthropic_api_key = Some("sk-ant-test".into());
        let state = Arc::new(AppState {
            settings,
            http_client: reqwest::Client::new(),
            storage: crate::storage::Storage::open(std::path::Path::new(":memory:")).unwrap(),
            oidc: crate::oidc::OidcLazy::new(None),
            caps_cache: crate::CapsCache::new(),
            chat_limit: crate::ratelimit::RateLimiter::per_minute(0),
            auth_limit: crate::ratelimit::RateLimiter::per_minute(0),
            image_sem: Arc::new(tokio::sync::Semaphore::new(1)),
            image_buffer: crate::image_buffer::ImageBuffer::new(),
            embed_models_available: tokio::sync::Mutex::new(None),
            active_prompts: std::sync::Mutex::new(std::collections::HashSet::new()),
            last_chat_model: tokio::sync::Mutex::new(None),
            anthropic_models: std::sync::Mutex::new(std::collections::HashSet::new()),
            mcp_oauth_pending: std::sync::Mutex::new(std::collections::HashMap::new()),
            mcp_confirmations: std::sync::Mutex::new(std::collections::HashMap::new()),
        });

        evict_if_switched(&state, "mlx-community/gemma-4-26b-a4b-4bit").await;
        evict_if_switched(&state, "mlx-community/gemma-4-26b-a4b-4bit").await;
        // Switching from local to Claude evicts gemma-4 once, and doesn't track Claude as local.
        evict_if_switched(&state, "claude-sonnet-4-6").await;
        // Switching back to local does NOT try to evict claude-sonnet-4-6.
        evict_if_switched(&state, "Qwen4-35B-A3B-UD-IQ4_XS").await;
    }
}
