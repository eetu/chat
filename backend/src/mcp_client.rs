//! Streamable HTTP MCP client, OAuth 2.1 + PKCE flow, and encrypted
//! per-user credential storage.
//!
//! Supports both org-wide MCP servers configured via `MCP_SERVERS` env var
//! and user-defined custom servers stored in SQLite (`mcp_servers`).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD as B64URL};
use base64::Engine;
use chrono::Utc;
use rand::RngCore;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;
use url::Url;

use crate::settings::McpAuthType;
use crate::storage::StoredMcpOAuthToken;
use crate::AppState;

const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
const OAUTH_FLOW_TTL: Duration = Duration::from_secs(600);
const MCP_REQUEST_TIMEOUT: Duration = Duration::from_secs(45);
/// Truncate individual tool outputs past this character limit so a giant
/// file or dump cannot blow out a local model's context window.
pub const MAX_TOOL_OUTPUT_CHARS: usize = 32_000;

#[derive(Debug, thiserror::Error)]
pub enum McpError {
    #[error("invalid server url: {0}")]
    InvalidUrl(String),
    #[error("refused to connect to a non-public address")]
    BlockedAddress,
    #[error("authentication required")]
    AuthRequired,
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("mcp protocol error: {0}")]
    Protocol(String),
    #[error("oauth error: {0}")]
    OAuth(String),
    #[error("server not found")]
    NotFound,
}

/// Public view returned by `GET /api/mcp/servers` (never contains secrets).
#[derive(Debug, Clone, Serialize)]
pub struct McpServerView {
    pub id: String,
    pub name: String,
    pub url: String,
    pub scope: &'static str,
    pub auth_type: McpAuthType,
    pub connected: bool,
    pub default_enabled: bool,
}

/// Internal resolved server definition combining org env + user SQLite.
#[derive(Debug, Clone)]
pub struct ResolvedMcpServer {
    pub id: String,
    pub name: String,
    pub url: String,
    pub is_org: bool,
    pub auth_type: McpAuthType,
    pub static_bearer: Option<String>,
    pub default_enabled: bool,
}

/// One tool returned by MCP `tools/list`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
    pub read_only: bool,
    pub destructive: bool,
}

/// Result of initializing and listing tools on a connected MCP server.
#[derive(Debug, Clone)]
pub struct McpConnection {
    pub server: ResolvedMcpServer,
    pub session_id: Option<String>,
    pub server_name: Option<String>,
    pub instructions: Option<String>,
    pub tools: Vec<McpTool>,
}

/// Result of a single MCP `tools/call` execution.
#[derive(Debug, Clone)]
pub struct McpToolOutput {
    pub text: String,
    pub is_error: bool,
}

/// In-flight OAuth 2.1 + PKCE authorization state held in memory until
/// `/api/mcp/oauth/callback` redeems it.
#[derive(Debug)]
pub struct PendingOAuth {
    pub user_sub: String,
    pub server_id: String,
    pub token_endpoint: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub redirect_uri: String,
    pub code_verifier: String,
    pub return_to: String,
    pub created_at: Instant,
}

/// In-flight confirmation waiting for the user to click Allow or Deny on a
/// non-read-only tool call.
pub struct PendingConfirmation {
    pub user_sub: String,
    pub tx: oneshot::Sender<bool>,
}

// --- Symmetric encryption at rest (AES-256-GCM keyed from SESSION_KEY) ---

fn derive_crypto_key(session_key_hex: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"chat-mcp-credential-v1|");
    hasher.update(session_key_hex.as_bytes());
    let digest = hasher.finalize();
    let mut key = [0u8; 32];
    key.copy_from_slice(&digest);
    key
}

pub fn seal_secret(session_key_hex: &str, plaintext: &str) -> String {
    let key = derive_crypto_key(session_key_hex);
    let cipher = Aes256Gcm::new_from_slice(&key).expect("32-byte aes key");
    let mut nonce_bytes = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ct = cipher
        .encrypt(nonce, plaintext.as_bytes())
        .expect("aes-gcm encrypt");
    let mut combined = Vec::with_capacity(12 + ct.len());
    combined.extend_from_slice(&nonce_bytes);
    combined.extend_from_slice(&ct);
    B64.encode(combined)
}

pub fn open_secret(session_key_hex: &str, sealed: &str) -> Option<String> {
    let raw = B64.decode(sealed.as_bytes()).ok()?;
    if raw.len() < 13 {
        return None;
    }
    let (nonce_bytes, ct) = raw.split_at(12);
    let key = derive_crypto_key(session_key_hex);
    let cipher = Aes256Gcm::new_from_slice(&key).ok()?;
    let pt = cipher.decrypt(Nonce::from_slice(nonce_bytes), ct).ok()?;
    String::from_utf8(pt).ok()
}

// --- URL validation & SSRF guard ---

pub fn validate_server_url_shape(raw: &str) -> Result<Url, McpError> {
    let trimmed = raw.trim();
    let url = Url::parse(trimmed).map_err(|e| McpError::InvalidUrl(e.to_string()))?;
    match url.scheme() {
        "http" | "https" => {}
        _ => return Err(McpError::InvalidUrl("scheme must be http or https".into())),
    }
    if url.host_str().is_none() {
        return Err(McpError::InvalidUrl("missing host".into()));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(McpError::InvalidUrl(
            "credentials in url not allowed".into(),
        ));
    }
    Ok(url)
}

async fn check_network_allowed(state: &AppState, url: &Url, is_org: bool) -> Result<(), McpError> {
    if is_org || state.settings.mcp_allow_private_urls {
        return Ok(());
    }
    let host = url
        .host_str()
        .ok_or_else(|| McpError::InvalidUrl("missing host".into()))?
        .to_string();
    let port = url.port_or_known_default().unwrap_or(443);
    let addrs: Vec<_> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| McpError::InvalidUrl(format!("dns lookup failed: {e}")))?
        .collect();
    if addrs.is_empty()
        || addrs
            .iter()
            .any(|a| !crate::safefetch::is_public_ip(a.ip()))
    {
        return Err(McpError::BlockedAddress);
    }
    Ok(())
}

// --- Resolving org + user MCP servers ---

pub fn list_server_views(
    state: &AppState,
    user_sub: &str,
) -> Result<Vec<McpServerView>, crate::storage::StorageError> {
    let connected_oauth: HashSet<String> = state
        .storage
        .list_connected_mcp_server_ids(user_sub)?
        .into_iter()
        .collect();

    let mut out = Vec::new();
    for org in &state.settings.mcp_servers {
        let connected = match org.auth {
            McpAuthType::OAuth => connected_oauth.contains(&org.id),
            McpAuthType::Bearer => org.bearer_token.as_deref().is_some_and(|s| !s.is_empty()),
            McpAuthType::None => true,
        };
        out.push(McpServerView {
            id: org.id.clone(),
            name: org.name.clone(),
            url: org.url.clone(),
            scope: "org",
            auth_type: org.auth,
            connected,
            default_enabled: org.default_enabled,
        });
    }

    for usr in state.storage.list_user_mcp_servers(user_sub)? {
        let auth_type = McpAuthType::parse(&usr.auth_type).unwrap_or(McpAuthType::None);
        let connected = match auth_type {
            McpAuthType::OAuth => connected_oauth.contains(&usr.id),
            McpAuthType::Bearer => usr.bearer_enc.is_some(),
            McpAuthType::None => true,
        };
        out.push(McpServerView {
            id: usr.id,
            name: usr.name,
            url: usr.url,
            scope: "user",
            auth_type,
            connected,
            default_enabled: false,
        });
    }

    Ok(out)
}

pub fn resolve_server(
    state: &AppState,
    user_sub: &str,
    server_id: &str,
) -> Result<ResolvedMcpServer, McpError> {
    if let Some(org) = state
        .settings
        .mcp_servers
        .iter()
        .find(|s| s.id == server_id)
    {
        return Ok(ResolvedMcpServer {
            id: org.id.clone(),
            name: org.name.clone(),
            url: org.url.clone(),
            is_org: true,
            auth_type: org.auth,
            static_bearer: org.bearer_token.clone(),
            default_enabled: org.default_enabled,
        });
    }

    let stored = state
        .storage
        .get_user_mcp_server(user_sub, server_id)
        .map_err(|_| McpError::NotFound)?;
    let auth_type = McpAuthType::parse(&stored.auth_type).unwrap_or(McpAuthType::None);
    let static_bearer = stored
        .bearer_enc
        .as_deref()
        .and_then(|enc| open_secret(&state.settings.session_key_hex, enc));
    Ok(ResolvedMcpServer {
        id: stored.id,
        name: stored.name,
        url: stored.url,
        is_org: false,
        auth_type,
        static_bearer,
        default_enabled: false,
    })
}

// --- OAuth 2.1 + PKCE ---

#[derive(Debug, Deserialize)]
struct ProtectedResourceMetadata {
    #[serde(default)]
    authorization_servers: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct AuthServerMetadata {
    authorization_endpoint: String,
    token_endpoint: String,
    #[serde(default)]
    registration_endpoint: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DynamicClientRegistration {
    client_id: String,
    #[serde(default)]
    client_secret: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OAuthTokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<i64>,
}

fn random_b64url(len_bytes: usize) -> String {
    let mut bytes = vec![0u8; len_bytes];
    rand::thread_rng().fill_bytes(&mut bytes);
    B64URL.encode(bytes)
}

fn pkce_challenge_s256(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    B64URL.encode(digest)
}

async fn discover_oauth(
    state: &AppState,
    server: &ResolvedMcpServer,
) -> Result<AuthServerMetadata, McpError> {
    let url = validate_server_url_shape(&server.url)?;
    check_network_allowed(state, &url, server.is_org).await?;
    let origin = url.origin().ascii_serialization();
    let path = url.path().trim_end_matches('/');

    // 1. Try RFC 9728 protected resource metadata (path-scoped, then root).
    let mut auth_server: Option<String> = None;
    let mut candidates = Vec::new();
    if !path.is_empty() && path != "/" {
        candidates.push(format!(
            "{origin}/.well-known/oauth-protected-resource{path}"
        ));
    }
    candidates.push(format!("{origin}/.well-known/oauth-protected-resource"));

    for meta_url in candidates {
        if let Ok(res) = state
            .http_client
            .get(&meta_url)
            .timeout(MCP_REQUEST_TIMEOUT)
            .send()
            .await
        {
            if res.status().is_success() {
                if let Ok(pr) = res.json::<ProtectedResourceMetadata>().await {
                    if let Some(first) = pr.authorization_servers.into_iter().next() {
                        auth_server = Some(first);
                        break;
                    }
                }
            }
        }
    }

    let issuer = auth_server.unwrap_or(origin);
    let issuer_url = validate_server_url_shape(&issuer)?;
    check_network_allowed(state, &issuer_url, server.is_org).await?;
    let issuer_trim = issuer.trim_end_matches('/');

    // 2. Fetch RFC 8414 authorization server metadata (fallback to OIDC discovery).
    for suffix in [
        "/.well-known/oauth-authorization-server",
        "/.well-known/openid-configuration",
    ] {
        let meta_url = format!("{issuer_trim}{suffix}");
        if let Ok(res) = state
            .http_client
            .get(&meta_url)
            .timeout(MCP_REQUEST_TIMEOUT)
            .send()
            .await
        {
            if res.status().is_success() {
                if let Ok(meta) = res.json::<AuthServerMetadata>().await {
                    return Ok(meta);
                }
            }
        }
    }

    Err(McpError::OAuth(format!(
        "could not discover OAuth metadata for {}",
        server.url
    )))
}

/// Start OAuth 2.1 + PKCE authorization for `(user_sub, server_id)` and
/// return the browser redirect URL.
pub async fn start_oauth(
    state: &AppState,
    user_sub: &str,
    server_id: &str,
    redirect_uri: &str,
    return_to: &str,
) -> Result<String, McpError> {
    let server = resolve_server(state, user_sub, server_id)?;
    let meta = discover_oauth(state, &server).await?;

    let reg_url = meta.registration_endpoint.as_deref().ok_or_else(|| {
        McpError::OAuth("authorization server does not support dynamic client registration".into())
    })?;
    let reg_parsed = validate_server_url_shape(reg_url)?;
    check_network_allowed(state, &reg_parsed, server.is_org).await?;

    let reg_res = state
        .http_client
        .post(reg_url)
        .timeout(MCP_REQUEST_TIMEOUT)
        .json(&serde_json::json!({
            "client_name": "chat",
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        }))
        .send()
        .await?;
    if !reg_res.status().is_success() {
        let status = reg_res.status();
        let body = reg_res.text().await.unwrap_or_default();
        return Err(McpError::OAuth(format!(
            "client registration failed ({status}): {body}"
        )));
    }
    let reg: DynamicClientRegistration = reg_res
        .json()
        .await
        .map_err(|e| McpError::OAuth(format!("invalid registration response: {e}")))?;

    let oauth_state = random_b64url(24);
    let code_verifier = random_b64url(32);
    let code_challenge = pkce_challenge_s256(&code_verifier);

    let mut auth_url =
        Url::parse(&meta.authorization_endpoint).map_err(|e| McpError::OAuth(e.to_string()))?;
    {
        let mut q = auth_url.query_pairs_mut();
        q.append_pair("response_type", "code");
        q.append_pair("client_id", &reg.client_id);
        q.append_pair("redirect_uri", redirect_uri);
        q.append_pair("state", &oauth_state);
        q.append_pair("code_challenge", &code_challenge);
        q.append_pair("code_challenge_method", "S256");
    }

    {
        let mut map = state.mcp_oauth_pending.lock().unwrap();
        map.retain(|_, v| v.created_at.elapsed() < OAUTH_FLOW_TTL);
        map.insert(
            oauth_state,
            PendingOAuth {
                user_sub: user_sub.to_string(),
                server_id: server.id,
                token_endpoint: meta.token_endpoint,
                client_id: reg.client_id,
                client_secret: reg.client_secret,
                redirect_uri: redirect_uri.to_string(),
                code_verifier,
                return_to: return_to.to_string(),
                created_at: Instant::now(),
            },
        );
    }

    Ok(auth_url.to_string())
}

/// Complete OAuth 2.1 callback: redeem `code` for tokens and store them
/// encrypted in SQLite. Returns `(server_id, return_to)`.
pub async fn finish_oauth(
    state: &AppState,
    user_sub: &str,
    oauth_state: &str,
    code: &str,
) -> Result<(String, String), McpError> {
    let pending = {
        let mut map = state.mcp_oauth_pending.lock().unwrap();
        map.retain(|_, v| v.created_at.elapsed() < OAUTH_FLOW_TTL);
        map.remove(oauth_state)
    }
    .ok_or_else(|| McpError::OAuth("oauth state expired or unknown".into()))?;

    if pending.user_sub != user_sub {
        return Err(McpError::OAuth("oauth session user mismatch".into()));
    }

    let mut form: Vec<(&str, String)> = vec![
        ("grant_type", "authorization_code".into()),
        ("code", code.to_string()),
        ("client_id", pending.client_id.clone()),
        ("redirect_uri", pending.redirect_uri.clone()),
        ("code_verifier", pending.code_verifier.clone()),
    ];
    if let Some(secret) = &pending.client_secret {
        form.push(("client_secret", secret.clone()));
    }

    let res = state
        .http_client
        .post(&pending.token_endpoint)
        .timeout(MCP_REQUEST_TIMEOUT)
        .form(&form)
        .send()
        .await?;
    if !res.status().is_success() {
        let status = res.status();
        let body = res.text().await.unwrap_or_default();
        return Err(McpError::OAuth(format!(
            "token exchange failed ({status}): {body}"
        )));
    }
    let tok: OAuthTokenResponse = res
        .json()
        .await
        .map_err(|e| McpError::OAuth(format!("invalid token response: {e}")))?;

    let expires_at = tok.expires_in.map(|secs| Utc::now().timestamp() + secs);
    let key = &state.settings.session_key_hex;
    let stored = StoredMcpOAuthToken {
        server_id: pending.server_id.clone(),
        token_endpoint: pending.token_endpoint,
        client_id: pending.client_id,
        client_secret_enc: pending
            .client_secret
            .as_deref()
            .map(|s| seal_secret(key, s)),
        access_token_enc: seal_secret(key, &tok.access_token),
        refresh_token_enc: tok.refresh_token.as_deref().map(|r| seal_secret(key, r)),
        expires_at,
    };
    state
        .storage
        .upsert_mcp_oauth_token(user_sub, &stored)
        .map_err(|e| McpError::OAuth(format!("failed to persist oauth token: {e}")))?;

    Ok((pending.server_id, pending.return_to))
}

async fn refresh_oauth_token(
    state: &AppState,
    user_sub: &str,
    existing: &StoredMcpOAuthToken,
) -> Result<String, McpError> {
    let key = &state.settings.session_key_hex;
    let refresh_token = existing
        .refresh_token_enc
        .as_deref()
        .and_then(|enc| open_secret(key, enc))
        .ok_or(McpError::AuthRequired)?;

    let mut form: Vec<(&str, String)> = vec![
        ("grant_type", "refresh_token".into()),
        ("refresh_token", refresh_token.clone()),
        ("client_id", existing.client_id.clone()),
    ];
    if let Some(secret) = existing
        .client_secret_enc
        .as_deref()
        .and_then(|enc| open_secret(key, enc))
    {
        form.push(("client_secret", secret));
    }

    let res = state
        .http_client
        .post(&existing.token_endpoint)
        .timeout(MCP_REQUEST_TIMEOUT)
        .form(&form)
        .send()
        .await?;
    if !res.status().is_success() {
        // Clear dead token so the UI shows "Connect" again.
        let _ = state
            .storage
            .delete_mcp_oauth_token(user_sub, &existing.server_id);
        return Err(McpError::AuthRequired);
    }
    let tok: OAuthTokenResponse = res
        .json()
        .await
        .map_err(|e| McpError::OAuth(format!("invalid refresh response: {e}")))?;

    let expires_at = tok.expires_in.map(|secs| Utc::now().timestamp() + secs);
    let next_refresh = tok.refresh_token.unwrap_or(refresh_token);
    let updated = StoredMcpOAuthToken {
        server_id: existing.server_id.clone(),
        token_endpoint: existing.token_endpoint.clone(),
        client_id: existing.client_id.clone(),
        client_secret_enc: existing.client_secret_enc.clone(),
        access_token_enc: seal_secret(key, &tok.access_token),
        refresh_token_enc: Some(seal_secret(key, &next_refresh)),
        expires_at,
    };
    let _ = state.storage.upsert_mcp_oauth_token(user_sub, &updated);
    Ok(tok.access_token)
}

async fn resolve_bearer(
    state: &AppState,
    user_sub: &str,
    server: &ResolvedMcpServer,
    force_refresh: bool,
) -> Result<Option<String>, McpError> {
    match server.auth_type {
        McpAuthType::None => Ok(None),
        McpAuthType::Bearer => Ok(server.static_bearer.clone()),
        McpAuthType::OAuth => {
            let existing = state
                .storage
                .get_mcp_oauth_token(user_sub, &server.id)
                .map_err(|e| McpError::OAuth(e.to_string()))?
                .ok_or(McpError::AuthRequired)?;
            let now = Utc::now().timestamp();
            let expiring = existing.expires_at.is_some_and(|exp| exp <= now + 60);
            if force_refresh || expiring {
                match refresh_oauth_token(state, user_sub, &existing).await {
                    Ok(token) => return Ok(Some(token)),
                    Err(e)
                        if force_refresh || existing.expires_at.is_some_and(|exp| exp <= now) =>
                    {
                        return Err(e);
                    }
                    Err(_) => {}
                }
            }
            let access = open_secret(&state.settings.session_key_hex, &existing.access_token_enc)
                .ok_or(McpError::AuthRequired)?;
            Ok(Some(access))
        }
    }
}

// --- Streamable HTTP JSON-RPC ---

/// Send one JSON-RPC request over Streamable HTTP and parse either an
/// `application/json` body or a `text/event-stream` SSE response.
async fn rpc_call(
    state: &AppState,
    user_sub: &str,
    server: &ResolvedMcpServer,
    session_id: Option<&str>,
    method: &str,
    params: serde_json::Value,
    is_notification: bool,
) -> Result<(Option<serde_json::Value>, Option<String>), McpError> {
    let url = validate_server_url_shape(&server.url)?;
    check_network_allowed(state, &url, server.is_org).await?;

    let mut payload = serde_json::json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": params,
    });
    if !is_notification {
        payload["id"] = serde_json::json!(1);
    }

    for attempt in 0..2 {
        let bearer = resolve_bearer(state, user_sub, server, attempt == 1).await?;
        let mut req = state
            .http_client
            .post(url.clone())
            .timeout(MCP_REQUEST_TIMEOUT)
            .header("Accept", "application/json, text/event-stream")
            .header("Content-Type", "application/json")
            .header("MCP-Protocol-Version", MCP_PROTOCOL_VERSION);
        if let Some(sid) = session_id {
            req = req.header("Mcp-Session-Id", sid);
        }
        if let Some(token) = bearer.as_deref() {
            req = req.bearer_auth(token);
        }

        let res = req.json(&payload).send().await?;
        if res.status() == StatusCode::UNAUTHORIZED {
            if attempt == 0 && server.auth_type == McpAuthType::OAuth {
                continue;
            }
            return Err(McpError::AuthRequired);
        }
        if !res.status().is_success() {
            let status = res.status();
            let text = res.text().await.unwrap_or_default();
            return Err(McpError::Protocol(format!(
                "http {status}: {}",
                text.chars().take(300).collect::<String>()
            )));
        }

        let next_session = res
            .headers()
            .get("mcp-session-id")
            .and_then(|h| h.to_str().ok())
            .map(str::to_string);

        if is_notification
            || res.status() == StatusCode::ACCEPTED
            || res.status() == StatusCode::NO_CONTENT
        {
            return Ok((None, next_session));
        }

        let content_type = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let body_text = res.text().await?;
        if body_text.trim().is_empty() {
            return Ok((None, next_session));
        }

        let trimmed_body = body_text.trim_start();
        let rpc_val = if content_type.contains("text/event-stream")
            || trimmed_body.starts_with("event:")
            || trimmed_body.starts_with("data:")
        {
            extract_sse_jsonrpc(&body_text)?
        } else {
            serde_json::from_str::<serde_json::Value>(&body_text)
                .map_err(|e| McpError::Protocol(format!("invalid json-rpc body: {e}")))?
        };

        if let Some(err) = rpc_val.get("error") {
            let msg = err
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("unknown json-rpc error");
            return Err(McpError::Protocol(msg.to_string()));
        }

        return Ok((rpc_val.get("result").cloned(), next_session));
    }

    Err(McpError::AuthRequired)
}

fn extract_sse_jsonrpc(raw: &str) -> Result<serde_json::Value, McpError> {
    let mut last_result: Option<serde_json::Value> = None;
    let mut data_lines: Vec<&str> = Vec::new();

    let flush = |lines: &mut Vec<&str>, target: &mut Option<serde_json::Value>| {
        if lines.is_empty() {
            return;
        }
        let joined = lines.join("\n");
        lines.clear();
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(joined.trim()) {
            if v.get("result").is_some() || v.get("error").is_some() {
                *target = Some(v);
            }
        }
    };

    for line in raw.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() {
            flush(&mut data_lines, &mut last_result);
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("data:") {
            data_lines.push(rest.strip_prefix(' ').unwrap_or(rest));
        }
    }
    flush(&mut data_lines, &mut last_result);

    last_result
        .ok_or_else(|| McpError::Protocol("sse stream contained no json-rpc response".into()))
}

/// Initialize an MCP connection and list its tools.
pub async fn connect_and_list_tools(
    state: &AppState,
    user_sub: &str,
    server: ResolvedMcpServer,
) -> Result<McpConnection, McpError> {
    let (init_res, session_id) = rpc_call(
        state,
        user_sub,
        &server,
        None,
        "initialize",
        serde_json::json!({
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {
                "name": "chat",
                "version": env!("CARGO_PKG_VERSION"),
            }
        }),
        false,
    )
    .await?;

    let server_name = init_res
        .as_ref()
        .and_then(|v| v.get("serverInfo"))
        .and_then(|s| s.get("name"))
        .and_then(|n| n.as_str())
        .map(str::to_string);
    let instructions = init_res
        .as_ref()
        .and_then(|v| v.get("instructions"))
        .and_then(|i| i.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    // Best-effort initialized notification (stateless servers may ignore or 202).
    let _ = rpc_call(
        state,
        user_sub,
        &server,
        session_id.as_deref(),
        "notifications/initialized",
        serde_json::json!({}),
        true,
    )
    .await;

    let (tools_res, next_session) = rpc_call(
        state,
        user_sub,
        &server,
        session_id.as_deref(),
        "tools/list",
        serde_json::json!({}),
        false,
    )
    .await?;

    let tools = tools_res
        .as_ref()
        .and_then(|v| v.get("tools"))
        .and_then(|t| t.as_array())
        .map(|arr| arr.iter().filter_map(parse_mcp_tool).collect())
        .unwrap_or_default();

    Ok(McpConnection {
        server,
        session_id: next_session.or(session_id),
        server_name,
        instructions,
        tools,
    })
}

fn parse_mcp_tool(v: &serde_json::Value) -> Option<McpTool> {
    let name = v.get("name")?.as_str()?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let description = v
        .get("description")
        .and_then(|d| d.as_str())
        .unwrap_or("")
        .to_string();
    let input_schema = v
        .get("inputSchema")
        .cloned()
        .filter(|s| s.is_object())
        .unwrap_or_else(|| serde_json::json!({ "type": "object", "properties": {} }));
    let annotations = v.get("annotations");
    let read_only = annotations
        .and_then(|a| a.get("readOnlyHint"))
        .and_then(|b| b.as_bool())
        .unwrap_or(false);
    let destructive = annotations
        .and_then(|a| a.get("destructiveHint"))
        .and_then(|b| b.as_bool())
        .unwrap_or(false);

    Some(McpTool {
        name,
        description,
        input_schema,
        read_only,
        destructive,
    })
}

/// Invoke one tool on a connected MCP server and flatten its content blocks
/// into text for the LLM tool result message.
pub async fn call_tool(
    state: &AppState,
    user_sub: &str,
    conn: &McpConnection,
    tool_name: &str,
    arguments: &serde_json::Value,
) -> Result<McpToolOutput, McpError> {
    let args = if arguments.is_object() {
        arguments.clone()
    } else {
        serde_json::json!({})
    };
    let (res, _) = rpc_call(
        state,
        user_sub,
        &conn.server,
        conn.session_id.as_deref(),
        "tools/call",
        serde_json::json!({
            "name": tool_name,
            "arguments": args,
        }),
        false,
    )
    .await?;

    let Some(val) = res else {
        return Ok(McpToolOutput {
            text: String::new(),
            is_error: false,
        });
    };
    let is_error = val
        .get("isError")
        .and_then(|b| b.as_bool())
        .unwrap_or(false);

    let mut parts: Vec<String> = Vec::new();
    if let Some(items) = val.get("content").and_then(|c| c.as_array()) {
        for item in items {
            match item.get("type").and_then(|t| t.as_str()) {
                Some("text") => {
                    if let Some(t) = item.get("text").and_then(|t| t.as_str()) {
                        parts.push(t.to_string());
                    }
                }
                Some("image") => {
                    let mime = item
                        .get("mimeType")
                        .and_then(|m| m.as_str())
                        .unwrap_or("image");
                    parts.push(format!("[image attachment: {mime}]"));
                }
                Some("resource") => {
                    if let Some(t) = item
                        .get("resource")
                        .and_then(|r| r.get("text"))
                        .and_then(|t| t.as_str())
                    {
                        parts.push(t.to_string());
                    }
                }
                _ => {}
            }
        }
    }

    let mut text = if parts.is_empty() {
        val.to_string()
    } else {
        parts.join("\n\n")
    };

    if text.chars().count() > MAX_TOOL_OUTPUT_CHARS {
        let mut truncated: String = text.chars().take(MAX_TOOL_OUTPUT_CHARS).collect();
        truncated.push_str("\n\n[truncated]");
        text = truncated;
    }

    Ok(McpToolOutput { text, is_error })
}

/// Build a safe OpenAI/Anthropic function name (`[a-zA-Z0-9_-]{1,64}`) for
/// a tool belonging to server index `server_idx`.
pub fn namespaced_tool_name(server_idx: usize, tool_name: &str) -> String {
    let clean: String = tool_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let full = format!("mcp{server_idx}__{clean}");
    full.chars().take(64).collect()
}

/// Helper to build a map from namespaced LLM tool names back to their MCP
/// connection + tool metadata.
pub struct ToolRegistry {
    pub connections: Vec<McpConnection>,
    pub defs: Vec<crate::llm::ToolDef>,
    pub lookup: HashMap<String, (usize, McpTool)>,
}

impl ToolRegistry {
    pub fn from_connections(connections: Vec<McpConnection>) -> Self {
        let mut defs = Vec::new();
        let mut lookup = HashMap::new();
        for (idx, conn) in connections.iter().enumerate() {
            for tool in &conn.tools {
                let llm_name = namespaced_tool_name(idx, &tool.name);
                let desc = if tool.description.is_empty() {
                    format!("[{}] {}", conn.server.name, tool.name)
                } else {
                    format!("[{}] {}", conn.server.name, tool.description)
                };
                defs.push(crate::llm::ToolDef {
                    name: llm_name.clone(),
                    description: desc,
                    input_schema: tool.input_schema.clone(),
                });
                lookup.insert(llm_name, (idx, tool.clone()));
            }
        }
        Self {
            connections,
            defs,
            lookup,
        }
    }

    pub fn system_instructions(&self) -> Option<String> {
        let mut blocks = Vec::new();
        for conn in &self.connections {
            if let Some(instr) = &conn.instructions {
                blocks.push(format!(
                    "Instructions for connected MCP server \"{}\":\n{}",
                    conn.server.name, instr
                ));
            }
        }
        if blocks.is_empty() {
            None
        } else {
            Some(blocks.join("\n\n"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::create_test_state;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn secret_seal_and_open_round_trips() {
        let key = "a".repeat(128);
        let sealed = seal_secret(&key, "super-secret-token");
        assert_ne!(sealed, "super-secret-token");
        assert_eq!(
            open_secret(&key, &sealed).as_deref(),
            Some("super-secret-token")
        );
        assert!(open_secret(&"b".repeat(128), &sealed).is_none());
    }

    #[test]
    fn validates_server_urls() {
        assert!(validate_server_url_shape("https://kb.example.com/mcp").is_ok());
        assert!(validate_server_url_shape("http://127.0.0.1:8080/mcp").is_ok());
        assert!(validate_server_url_shape("ftp://example.com").is_err());
        assert!(validate_server_url_shape("https://user:pass@example.com/mcp").is_err());
    }

    #[test]
    fn parses_sse_jsonrpc_response() {
        let sse =
            "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"tools\":[]}}\n\n";
        let v = extract_sse_jsonrpc(sse).expect("parsed");
        assert!(v["result"]["tools"].is_array());
    }

    #[tokio::test]
    async fn connects_lists_tools_and_calls_tool_over_streamable_http() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/mcp"))
            .and(header("authorization", "Bearer tok-123"))
            .respond_with(|req: &wiremock::Request| {
                let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
                match body["method"].as_str().unwrap_or("") {
                    "initialize" => ResponseTemplate::new(200)
                        .insert_header("mcp-session-id", "sess-1")
                        .set_body_json(serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": 1,
                            "result": {
                                "protocolVersion": MCP_PROTOCOL_VERSION,
                                "serverInfo": { "name": "test-kb" },
                                "instructions": "Search before answering."
                            }
                        })),
                    "notifications/initialized" => ResponseTemplate::new(202),
                    "tools/list" => ResponseTemplate::new(200).set_body_json(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "result": {
                            "tools": [
                                {
                                    "name": "search",
                                    "description": "Search pages",
                                    "inputSchema": { "type": "object", "properties": { "query": { "type": "string" } } },
                                    "annotations": { "readOnlyHint": true, "destructiveHint": false }
                                },
                                {
                                    "name": "propose_page",
                                    "description": "Propose edit",
                                    "inputSchema": { "type": "object" },
                                    "annotations": { "readOnlyHint": false, "destructiveHint": false }
                                }
                            ]
                        }
                    })),
                    "tools/call" => ResponseTemplate::new(200).set_body_raw(
                        "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"found page mini\"}]}}\n\n",
                        "text/event-stream",
                    ),
                    _ => ResponseTemplate::new(400),
                }
            })
            .mount(&server)
            .await;

        let state = create_test_state();
        let resolved = ResolvedMcpServer {
            id: "kb".into(),
            name: "KB".into(),
            url: format!("{}/mcp", server.uri()),
            is_org: true,
            auth_type: McpAuthType::Bearer,
            static_bearer: Some("tok-123".into()),
            default_enabled: true,
        };
        let conn = connect_and_list_tools(&state, "u1", resolved)
            .await
            .expect("connect ok");
        assert_eq!(conn.session_id.as_deref(), Some("sess-1"));
        assert_eq!(
            conn.instructions.as_deref(),
            Some("Search before answering.")
        );
        assert_eq!(conn.tools.len(), 2);
        assert!(conn.tools[0].read_only);
        assert!(!conn.tools[1].read_only);

        let out = call_tool(
            &state,
            "u1",
            &conn,
            "search",
            &serde_json::json!({"query": "mini"}),
        )
        .await
        .expect("call ok");
        assert_eq!(out.text, "found page mini");
        assert!(!out.is_error);
    }

    #[tokio::test]
    async fn oauth_discovery_registration_and_code_exchange_round_trip() {
        let auth = MockServer::start().await;
        let uri = auth.uri();
        Mock::given(method("GET"))
            .and(path("/.well-known/oauth-protected-resource/mcp"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "resource": format!("{uri}/mcp"),
                "authorization_servers": [uri],
            })))
            .mount(&auth)
            .await;
        Mock::given(method("GET"))
            .and(path("/.well-known/oauth-authorization-server"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "authorization_endpoint": format!("{uri}/oauth/authorize"),
                "token_endpoint": format!("{uri}/oauth/token"),
                "registration_endpoint": format!("{uri}/oauth/register"),
            })))
            .mount(&auth)
            .await;
        Mock::given(method("POST"))
            .and(path("/oauth/register"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "client_id": "kbc.test",
            })))
            .mount(&auth)
            .await;
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "acc-1",
                "refresh_token": "ref-1",
                "expires_in": 3600,
            })))
            .mount(&auth)
            .await;

        let base = create_test_state();
        base.storage.upsert_user("u1", "alice").unwrap();
        let mut settings = base.settings.clone();
        settings.mcp_servers.push(crate::settings::OrgMcpServer {
            id: "kb".into(),
            name: "KB".into(),
            url: format!("{uri}/mcp"),
            auth: McpAuthType::OAuth,
            bearer_token: None,
            default_enabled: true,
        });
        let state = std::sync::Arc::new(AppState {
            settings,
            http_client: reqwest::Client::new(),
            storage: base.storage.clone(),
            oidc: crate::oidc::OidcLazy::new(None),
            caps_cache: crate::CapsCache::new(),
            chat_limit: crate::ratelimit::RateLimiter::per_minute(0),
            auth_limit: crate::ratelimit::RateLimiter::per_minute(0),
            image_sem: std::sync::Arc::new(tokio::sync::Semaphore::new(1)),
            image_buffer: crate::image_buffer::ImageBuffer::new(),
            embed_models_available: tokio::sync::Mutex::new(None),
            active_prompts: std::sync::Mutex::new(std::collections::HashSet::new()),
            last_chat_model: tokio::sync::Mutex::new(None),
            anthropic_models: std::sync::Mutex::new(std::collections::HashSet::new()),
            mcp_oauth_pending: std::sync::Mutex::new(HashMap::new()),
            mcp_confirmations: std::sync::Mutex::new(HashMap::new()),
        });

        let redirect_url = start_oauth(
            &state,
            "u1",
            "kb",
            "https://chat.example.test/api/mcp/oauth/callback",
            "/settings",
        )
        .await
        .expect("start_oauth ok");
        let parsed = Url::parse(&redirect_url).unwrap();
        let oauth_state = parsed
            .query_pairs()
            .find(|(k, _)| k == "state")
            .map(|(_, v)| v.to_string())
            .expect("state param");

        let (sid, ret) = finish_oauth(&state, "u1", &oauth_state, "code-xyz")
            .await
            .expect("finish_oauth ok");
        assert_eq!(sid, "kb");
        assert_eq!(ret, "/settings");

        let views = list_server_views(&state, "u1").unwrap();
        assert_eq!(views.len(), 1);
        assert!(views[0].connected);
    }
}
