//! OpenAI-compatible (`/v1/*`) LLM upstream client with configurable model
//! eviction hooks for oMLX and Ollama.
//!
//! Speaks standard OpenAI endpoints so the backend works interchangeably with
//! oMLX (+ Splash), Ollama (`/v1/*`), llama.cpp, vLLM, or cloud providers:
//!   - `GET  /v1/models`
//!   - `POST /v1/chat/completions` (streaming SSE + non-streaming)
//!   - `POST /v1/embeddings`
//!
//! Pre-ComfyUI model eviction has no standard OpenAI endpoint, so [`evict`]
//! dispatches according to `LLM_EVICT_MODE` (`auto` | `omlx` | `ollama` |
//! `none`).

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

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
    /// Base64-encoded images (no `data:` prefix). Serialized into OpenAI
    /// multimodal `image_url` content parts when non-empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<Vec<String>>,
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

/// One model entry from `GET /v1/models`. Extra optional metadata fields
/// (`model_type`/`type`, `capabilities`, `input`) are populated by servers
/// like oMLX when available and safely ignored when absent.
#[derive(Debug, Deserialize, Clone)]
pub struct OpenAiModel {
    pub id: String,
    #[serde(default, alias = "type")]
    pub model_type: Option<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub input: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ModelsListResponse {
    #[serde(default)]
    data: Vec<OpenAiModel>,
}

fn with_auth(state: &AppState, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    match state.settings.llm_api_key.as_deref() {
        Some(key) => req.bearer_auth(key),
        None => req,
    }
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

fn serialize_message(msg: &ChatMessage) -> serde_json::Value {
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

fn serialize_messages(messages: &[ChatMessage]) -> Vec<serde_json::Value> {
    messages.iter().map(serialize_message).collect()
}

/// List all models exposed by `GET /v1/models`.
pub async fn list_models(state: &AppState) -> Result<Vec<OpenAiModel>, reqwest::Error> {
    let url = format!("{}/v1/models", state.settings.llm_base_url());
    let parsed: ModelsListResponse = with_auth(state, state.http_client.get(&url))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(parsed.data)
}

/// Classify a model's capabilities from `/v1/models` metadata (when the
/// server provides it) plus configured overrides and well-known family
/// heuristics. Standard OpenAI `/v1/models` has no universal capability
/// schema, so this keeps vision, chat, and embedding filtering working
/// cleanly across oMLX, Ollama `/v1/*`, vLLM, and cloud hosts.
pub fn infer_capabilities(
    state: &AppState,
    model_id: &str,
    meta: Option<&OpenAiModel>,
) -> ModelCapabilities {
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

    let tools = meta_caps.iter().any(|c| c == "tools");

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
/// works against any OpenAI-compatible server.
pub async fn show_capabilities(
    state: &AppState,
    model: &str,
) -> Result<ModelCapabilities, reqwest::Error> {
    let models = list_models(state).await?;
    let meta = models.iter().find(|m| m.id == model);
    Ok(infer_capabilities(state, model, meta))
}

/// Return installed models that support embeddings.
pub async fn list_embedding_models(state: &AppState) -> Result<Vec<String>, reqwest::Error> {
    let models = list_models(state).await?;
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

/// Proactively unload the previously active chat model when a turn switches
/// to a different model (e.g. Gemma 4 → Qwen 4 / Qwen 3.8). Prevents memory
/// spikes on 24 GB Apple Silicon when switching between large MLX and Splash
/// models. Consecutive turns on the same model are a no-op so hot KV caches
/// stay resident.
pub async fn evict_if_switched(state: &AppState, next_model: &str) {
    let previous = {
        let mut guard = state.last_chat_model.lock().await;
        let prev = guard.as_deref().and_then(|p| {
            if p != next_model {
                Some(p.to_string())
            } else {
                None
            }
        });
        *guard = Some(next_model.to_string());
        prev
    };
    if let Some(prev) = previous {
        tracing::info!(from = %prev, to = %next_model, "switching chat model — evicting previous");
        evict(state, &prev).await;
    }
}

/// Evict the given model plus whichever chat model was last active (if
/// different) and clear the tracked active model. Used before invoking
/// ComfyUI so diffusion jobs start with maximum free unified memory.
pub async fn evict_before_comfy(state: &AppState, model_hint: &str) {
    let previous = {
        let mut guard = state.last_chat_model.lock().await;
        guard.take()
    };
    evict(state, model_hint).await;
    if let Some(prev) = previous {
        if prev != model_hint {
            evict(state, &prev).await;
        }
    }
}

/// Hint the LLM server to unload `model` from unified memory / VRAM before
/// ComfyUI runs. Best-effort — logs on failure and never propagates.
pub async fn evict(state: &AppState, model: &str) {
    match state.settings.llm_evict_mode {
        EvictMode::None => {}
        EvictMode::Omlx => {
            let _ = evict_omlx(state, model).await;
        }
        EvictMode::Ollama => {
            evict_ollama(state, model).await;
        }
        EvictMode::Auto => {
            // Try oMLX first; if the upstream doesn't implement the oMLX
            // unload route (404 / 405), fall back to Ollama's keep_alive: 0.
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
    let base = state.settings.llm_base_url();
    // oMLX's FastAPI route accepts `{model_id:path}` (with raw slashes like
    // `mlx-community/gemma-4-26b-a4b-4bit`). If a proxy or version expects
    // percent-encoded slashes, retry once with `%2F`.
    let raw_url = format!("{base}/admin/api/models/{model}/unload");
    match with_auth(state, state.http_client.post(&raw_url))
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
                if let Ok(r2) = with_auth(state, state.http_client.post(&enc_url))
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
    let url = format!("{}/api/generate", state.settings.llm_base_url());
    let body = serde_json::json!({
        "model": model,
        "prompt": "",
        "keep_alive": 0,
        "stream": false,
    });
    match with_auth(state, state.http_client.post(&url).json(&body))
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

/// Non-streaming `POST /v1/chat/completions` helper shared by title
/// summarization, image description, prompt refinement, and web-search
/// query rewriting.
pub async fn complete_chat(
    state: &AppState,
    model: &str,
    messages: &[ChatMessage],
    json_mode: bool,
) -> Result<String, reqwest::Error> {
    let url = format!("{}/v1/chat/completions", state.settings.llm_base_url());
    let mut body = serde_json::json!({
        "model": model,
        "messages": serialize_messages(messages),
        "stream": false,
    });
    if json_mode {
        body["response_format"] = serde_json::json!({ "type": "json_object" });
    }

    let res = with_auth(state, state.http_client.post(&url).json(&body))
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

/// Ask the model for a 3-6 word title summarizing one back-and-forth.
/// Non-streaming; returns the cleaned title or an error.
pub async fn summarize_title(
    state: Arc<AppState>,
    model: &str,
    user_msg: &str,
    assistant_msg: &str,
) -> Result<String, reqwest::Error> {
    let user_excerpt: String = user_msg.chars().take(500).collect();
    let asst_excerpt: String = assistant_msg.chars().take(500).collect();

    let messages = vec![
        ChatMessage {
            role: "system".into(),
            content: "You name conversations. Reply with a 3 to 6 word lowercase title \
                 summarizing the conversation. No quotes. No punctuation. \
                 No markdown. No prefixes like 'title:'. Just the title."
                .into(),
            images: None,
        },
        ChatMessage {
            role: "user".into(),
            content: format!(
                "user: {user_excerpt}\n\nassistant: {asst_excerpt}\n\n\
                 Reply with only the title."
            ),
            images: None,
        },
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
) -> Result<String, reqwest::Error> {
    let messages = vec![
        ChatMessage {
            role: "system".into(),
            content: "Describe the supplied image in one paragraph as if it \
                were a detailed image-generation prompt. Cover subject, \
                composition, framing, lighting, materials, mood, and any \
                distinctive style. Plain text. No preamble, no quotes, no \
                markdown, no commentary."
                .into(),
            images: None,
        },
        ChatMessage {
            role: "user".into(),
            content: "describe this image".into(),
            images: Some(vec![image_b64.to_string()]),
        },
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
) -> Result<RefinedPrompt, reqwest::Error> {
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
    messages.push(ChatMessage {
        role: "system".into(),
        content: composite_system,
        images: None,
    });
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

/// Call `POST /v1/embeddings`. Returns the float vector or an empty Vec
/// when the upstream came back malformed.
pub async fn embed_text(
    state: &AppState,
    model: &str,
    text: &str,
) -> Result<Vec<f32>, reqwest::Error> {
    let url = format!("{}/v1/embeddings", state.settings.llm_base_url());
    let body = serde_json::json!({ "model": model, "input": text });
    let res = with_auth(state, state.http_client.post(&url).json(&body))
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
    /// `true` if the upstream emitted `[DONE]` or a `finish_reason`;
    /// `false` if the client disconnected, the user pressed stop, or the
    /// stream ended prematurely.
    pub completed: bool,
    /// Generation stats, populated when the upstream reported `usage`
    /// (via `stream_options.include_usage`).
    pub stats: Option<ChatStats>,
}

/// Stream a chat completion over OpenAI SSE (`POST /v1/chat/completions`).
/// `on_delta` is called for each non-empty content chunk; returning `false`
/// aborts the loop and returns partial `content` so it can be persisted.
pub async fn stream_chat<F>(
    state: Arc<AppState>,
    model: &str,
    messages: Vec<ChatMessage>,
    mut on_delta: F,
) -> Result<StreamOutcome, ChatStreamError>
where
    F: FnMut(&str) -> bool,
{
    let url = format!("{}/v1/chat/completions", state.settings.llm_base_url());
    let body = serde_json::json!({
        "model": model,
        "messages": serialize_messages(&messages),
        "stream": true,
        "stream_options": { "include_usage": true },
    });

    let req_started = Instant::now();
    let res = with_auth(&state, state.http_client.post(&url).json(&body))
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
                if let Some(content) = choice.delta.and_then(|d| d.content) {
                    if !content.is_empty() {
                        if first_delta_at.is_none() {
                            first_delta_at = Some(Instant::now());
                        }
                        full.push_str(&content);
                        if !on_delta(&content) {
                            return Ok(StreamOutcome {
                                content: full,
                                completed: false,
                                stats: None,
                            });
                        }
                    }
                }
                if let Some(reason) = choice.finish_reason {
                    tracing::debug!(reason = %reason, "llm stream finish_reason");
                    saw_finish = true;
                }
            }
        }
    }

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
        completed,
        stats,
    })
}

#[derive(thiserror::Error, Debug)]
pub enum ChatStreamError {
    #[error("upstream http error: {0}")]
    Http(#[from] reqwest::Error),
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

    fn state_for(url: String, evict_mode: EvictMode, api_key: Option<&str>) -> Arc<AppState> {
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
    fn infers_caps_for_omlx_and_splash_models() {
        let state = create_test_state();

        let gemma = infer_capabilities(&state, "mlx-community/gemma-4-26b-a4b-4bit", None);
        assert!(gemma.chat);
        assert!(gemma.vision);

        let embed = infer_capabilities(&state, "mlx-community/embeddinggemma-300m-bf16", None);
        assert!(!embed.chat);
        assert!(embed.capabilities.contains(&"embedding".to_string()));

        let draft = infer_capabilities(&state, "incoai/Qwen3.8-27B-DFlash2", None);
        assert!(!draft.chat);

        let qwen4 = infer_capabilities(&state, "Qwen4-35B-A3B-UD-IQ4_XS", None);
        assert!(qwen4.chat);
        assert!(qwen4.vision);

        let splash = infer_capabilities(&state, "Qwen3.8-27B-UD-Q4_K_M", None);
        assert!(splash.chat);
        assert!(splash.vision);
    }

    #[test]
    fn serializes_vision_message_as_openai_parts() {
        // Minimal PNG header base64
        let png_b64 = B64.encode(b"\x89PNG\r\n\x1a\n0000");
        let msg = ChatMessage {
            role: "user".into(),
            content: "what is this?".into(),
            images: Some(vec![png_b64.clone()]),
        };
        let v = serialize_message(&msg);
        let parts = v["content"].as_array().expect("content array");
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0]["type"], "text");
        assert_eq!(parts[1]["type"], "image_url");
        assert_eq!(
            parts[1]["image_url"]["url"],
            format!("data:image/png;base64,{png_b64}")
        );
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
            format!("{}/v1", server.uri()),
            EvictMode::None,
            Some("secret-key"),
        );
        let mut chunks = Vec::new();
        let outcome = stream_chat(
            state,
            "mlx-community/gemma-4-26b-a4b-4bit",
            vec![ChatMessage {
                role: "user".into(),
                content: "hi".into(),
                images: None,
            }],
            |delta| {
                chunks.push(delta.to_string());
                true
            },
        )
        .await
        .expect("stream succeeds");

        assert_eq!(outcome.content, "hello");
        assert_eq!(chunks, vec!["hel", "lo"]);
        assert!(outcome.completed);
        let stats = outcome.stats.expect("stats present");
        assert_eq!(stats.prompt_tokens, 12);
        assert_eq!(stats.tokens, 2);
        assert!((stats.tokens_per_sec - 42.5).abs() < 1e-3);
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

        let state = state_for(server.uri(), EvictMode::None, None);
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

        let state = state_for(server.uri(), EvictMode::Auto, None);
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

        let state = state_for(server.uri(), EvictMode::Omlx, None);
        evict(&state, "mlx-community/gemma-4-26b-a4b-4bit").await;
    }

    #[tokio::test]
    async fn evict_if_switched_unloads_previous_only_on_model_change() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(
                "/admin/api/models/mlx-community/gemma-4-26b-a4b-4bit/unload",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"ok": true})))
            .expect(1)
            .mount(&server)
            .await;

        let state = state_for(server.uri(), EvictMode::Omlx, None);
        // First turn records gemma-4 without evicting anything.
        evict_if_switched(&state, "mlx-community/gemma-4-26b-a4b-4bit").await;
        // Same model again: no eviction.
        evict_if_switched(&state, "mlx-community/gemma-4-26b-a4b-4bit").await;
        // Switching to Qwen4 unloads gemma-4 exactly once.
        evict_if_switched(&state, "Qwen4-35B-A3B-UD-IQ4_XS").await;
    }
}
