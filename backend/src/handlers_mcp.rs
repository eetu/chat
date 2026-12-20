//! HTTP handlers for MCP server configuration, OAuth 2.1 + PKCE, and
//! live write-tool confirmation during `/api/chat` turns.

use std::sync::Arc;

use actix_web::{web, HttpRequest, HttpResponse};
use serde::Deserialize;

use crate::auth::AuthUser;
use crate::mcp_client::{self, McpError};
use crate::settings::McpAuthType;
use crate::storage::StorageError;
use crate::AppState;

fn storage_err(e: StorageError) -> HttpResponse {
    match e {
        StorageError::NotFound => {
            HttpResponse::NotFound().json(serde_json::json!({"error": "not found"}))
        }
        StorageError::Forbidden => {
            HttpResponse::Forbidden().json(serde_json::json!({"error": "forbidden"}))
        }
        StorageError::Invalid(msg) => {
            HttpResponse::BadRequest().json(serde_json::json!({"error": msg}))
        }
        StorageError::Sqlite(e) => {
            tracing::error!("sqlite error: {e}");
            HttpResponse::InternalServerError().json(serde_json::json!({"error": "storage error"}))
        }
    }
}

fn sanitize_return_to(raw: Option<&str>) -> String {
    match raw {
        Some(s) if s.starts_with('/') && !s.starts_with("//") && !s.contains('\\') => s.to_string(),
        _ => "/settings".to_string(),
    }
}

fn callback_url(state: &AppState, req: &HttpRequest) -> String {
    if let Some(origin) = state.settings.configured_public_origin() {
        return format!("{origin}/api/mcp/oauth/callback");
    }
    let ci = req.connection_info();
    format!("{}://{}/api/mcp/oauth/callback", ci.scheme(), ci.host())
}

pub async fn list_servers(state: web::Data<Arc<AppState>>, user: AuthUser) -> HttpResponse {
    match mcp_client::list_server_views(&state, &user.sub) {
        Ok(servers) => HttpResponse::Ok().json(serde_json::json!({ "servers": servers })),
        Err(e) => storage_err(e),
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateServerBody {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub auth_type: McpAuthType,
    #[serde(default)]
    pub bearer_token: Option<String>,
}

pub async fn create_server(
    state: web::Data<Arc<AppState>>,
    user: AuthUser,
    body: web::Json<CreateServerBody>,
) -> HttpResponse {
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return HttpResponse::BadRequest()
            .json(serde_json::json!({"error": "name must be 1 to 80 characters"}));
    }
    let url = match mcp_client::validate_server_url_shape(&body.url) {
        Ok(u) => u.to_string(),
        Err(e) => {
            return HttpResponse::BadRequest().json(serde_json::json!({"error": e.to_string()}))
        }
    };
    let bearer_enc = if body.auth_type == McpAuthType::Bearer {
        body.bearer_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|tok| mcp_client::seal_secret(&state.settings.session_key_hex, tok))
    } else {
        None
    };

    match state.storage.create_user_mcp_server(
        &user.sub,
        name,
        &url,
        body.auth_type.as_str(),
        bearer_enc.as_deref(),
    ) {
        Ok(created) => {
            let connected = match body.auth_type {
                McpAuthType::None => true,
                McpAuthType::Bearer => bearer_enc.is_some(),
                McpAuthType::OAuth => false,
            };
            HttpResponse::Created().json(mcp_client::McpServerView {
                id: created.id,
                name: created.name,
                url: created.url,
                scope: "user",
                auth_type: body.auth_type,
                connected,
                default_enabled: false,
            })
        }
        Err(e) => storage_err(e),
    }
}

#[derive(Debug, Deserialize)]
pub struct UpdateServerBody {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub auth_type: McpAuthType,
    /// Omit to keep existing bearer token; empty string clears it.
    #[serde(default)]
    pub bearer_token: Option<String>,
}

pub async fn update_server(
    state: web::Data<Arc<AppState>>,
    user: AuthUser,
    path: web::Path<String>,
    body: web::Json<UpdateServerBody>,
) -> HttpResponse {
    let id = path.into_inner();
    if state.settings.mcp_servers.iter().any(|s| s.id == id) {
        return HttpResponse::Forbidden()
            .json(serde_json::json!({"error": "org servers cannot be edited here"}));
    }
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return HttpResponse::BadRequest()
            .json(serde_json::json!({"error": "name must be 1 to 80 characters"}));
    }
    let url = match mcp_client::validate_server_url_shape(&body.url) {
        Ok(u) => u.to_string(),
        Err(e) => {
            return HttpResponse::BadRequest().json(serde_json::json!({"error": e.to_string()}))
        }
    };
    let sealed_owned: Option<Option<String>> = match body.auth_type {
        McpAuthType::Bearer => body.bearer_token.as_deref().map(|raw| {
            let t = raw.trim();
            if t.is_empty() {
                None
            } else {
                Some(mcp_client::seal_secret(&state.settings.session_key_hex, t))
            }
        }),
        McpAuthType::None | McpAuthType::OAuth => Some(None),
    };
    let bearer_arg = sealed_owned.as_ref().map(|opt| opt.as_deref());

    match state.storage.update_user_mcp_server(
        &user.sub,
        &id,
        name,
        &url,
        body.auth_type.as_str(),
        bearer_arg,
    ) {
        Ok(updated) => {
            let oauth_connected = state
                .storage
                .get_mcp_oauth_token(&user.sub, &updated.id)
                .ok()
                .flatten()
                .is_some();
            let connected = match body.auth_type {
                McpAuthType::None => true,
                McpAuthType::Bearer => updated.bearer_enc.is_some(),
                McpAuthType::OAuth => oauth_connected,
            };
            HttpResponse::Ok().json(mcp_client::McpServerView {
                id: updated.id,
                name: updated.name,
                url: updated.url,
                scope: "user",
                auth_type: body.auth_type,
                connected,
                default_enabled: false,
            })
        }
        Err(e) => storage_err(e),
    }
}

pub async fn delete_server(
    state: web::Data<Arc<AppState>>,
    user: AuthUser,
    path: web::Path<String>,
) -> HttpResponse {
    let id = path.into_inner();
    if state.settings.mcp_servers.iter().any(|s| s.id == id) {
        return HttpResponse::Forbidden()
            .json(serde_json::json!({"error": "org servers cannot be deleted"}));
    }
    match state.storage.delete_user_mcp_server(&user.sub, &id) {
        Ok(()) => HttpResponse::NoContent().finish(),
        Err(e) => storage_err(e),
    }
}

pub async fn disconnect_server(
    state: web::Data<Arc<AppState>>,
    user: AuthUser,
    path: web::Path<String>,
) -> HttpResponse {
    let id = path.into_inner();
    match state.storage.delete_mcp_oauth_token(&user.sub, &id) {
        Ok(()) => HttpResponse::NoContent().finish(),
        Err(e) => storage_err(e),
    }
}

pub async fn test_server(
    state: web::Data<Arc<AppState>>,
    user: AuthUser,
    path: web::Path<String>,
) -> HttpResponse {
    let id = path.into_inner();
    let server = match mcp_client::resolve_server(&state, &user.sub, &id) {
        Ok(s) => s,
        Err(McpError::NotFound) => {
            return HttpResponse::NotFound().json(serde_json::json!({"error": "server not found"}))
        }
        Err(e) => {
            return HttpResponse::BadRequest().json(serde_json::json!({"error": e.to_string()}))
        }
    };
    match mcp_client::connect_and_list_tools(&state, &user.sub, server).await {
        Ok(conn) => HttpResponse::Ok().json(serde_json::json!({
            "ok": true,
            "server_name": conn.server_name,
            "tool_count": conn.tools.len(),
            "tools": conn.tools.iter().map(|t| serde_json::json!({
                "name": t.name,
                "description": t.description,
                "read_only": t.read_only,
                "destructive": t.destructive,
            })).collect::<Vec<_>>(),
        })),
        Err(McpError::AuthRequired) => HttpResponse::Ok().json(serde_json::json!({
            "ok": false,
            "needs_auth": true,
            "error": "authentication required — connect with OAuth first",
        })),
        Err(e) => HttpResponse::Ok().json(serde_json::json!({
            "ok": false,
            "error": e.to_string(),
        })),
    }
}

#[derive(Debug, Deserialize)]
pub struct OAuthStartQuery {
    pub return_to: Option<String>,
}

pub async fn oauth_start(
    state: web::Data<Arc<AppState>>,
    user: AuthUser,
    req: HttpRequest,
    path: web::Path<String>,
    q: web::Query<OAuthStartQuery>,
) -> HttpResponse {
    let id = path.into_inner();
    let return_to = sanitize_return_to(q.return_to.as_deref());
    let redirect_uri = callback_url(&state, &req);
    match mcp_client::start_oauth(&state, &user.sub, &id, &redirect_uri, &return_to).await {
        Ok(authorize_url) => HttpResponse::Found()
            .insert_header(("Location", authorize_url))
            .finish(),
        Err(e) => {
            tracing::warn!(server = %id, error = %e, "mcp oauth start failed");
            let sep = if return_to.contains('?') { '&' } else { '?' };
            let target = format!(
                "{return_to}{sep}mcp_error={}",
                url::form_urlencoded::byte_serialize(e.to_string().as_bytes()).collect::<String>()
            );
            HttpResponse::Found()
                .insert_header(("Location", target))
                .finish()
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct OAuthCallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

pub async fn oauth_callback(
    state: web::Data<Arc<AppState>>,
    user: AuthUser,
    q: web::Query<OAuthCallbackQuery>,
) -> HttpResponse {
    if let Some(err) = q.error.as_deref() {
        let detail = q.error_description.as_deref().unwrap_or(err);
        let encoded: String = url::form_urlencoded::byte_serialize(detail.as_bytes()).collect();
        return HttpResponse::Found()
            .insert_header(("Location", format!("/settings?mcp_error={encoded}")))
            .finish();
    }
    let (Some(code), Some(oauth_state)) = (q.code.as_deref(), q.state.as_deref()) else {
        return HttpResponse::Found()
            .insert_header(("Location", "/settings?mcp_error=missing+oauth+parameters"))
            .finish();
    };
    match mcp_client::finish_oauth(&state, &user.sub, oauth_state, code).await {
        Ok((server_id, return_to)) => {
            let sep = if return_to.contains('?') { '&' } else { '?' };
            let encoded: String =
                url::form_urlencoded::byte_serialize(server_id.as_bytes()).collect();
            HttpResponse::Found()
                .insert_header((
                    "Location",
                    format!("{return_to}{sep}mcp_connected={encoded}"),
                ))
                .finish()
        }
        Err(e) => {
            tracing::warn!(error = %e, "mcp oauth callback failed");
            let encoded: String =
                url::form_urlencoded::byte_serialize(e.to_string().as_bytes()).collect();
            HttpResponse::Found()
                .insert_header(("Location", format!("/settings?mcp_error={encoded}")))
                .finish()
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct ToolConfirmBody {
    pub approve: bool,
}

pub async fn confirm_tool(
    state: web::Data<Arc<AppState>>,
    user: AuthUser,
    path: web::Path<String>,
    body: web::Json<ToolConfirmBody>,
) -> HttpResponse {
    let confirm_id = path.into_inner();
    let entry = {
        let mut map = state.mcp_confirmations.lock().unwrap();
        match map.get(&confirm_id) {
            Some(p) if p.user_sub != user.sub => {
                return HttpResponse::Forbidden().json(serde_json::json!({"error": "forbidden"}));
            }
            Some(_) => map.remove(&confirm_id),
            None => None,
        }
    };
    match entry {
        Some(pending) => {
            let _ = pending.tx.send(body.approve);
            HttpResponse::NoContent().finish()
        }
        None => HttpResponse::NotFound()
            .json(serde_json::json!({"error": "confirmation expired or already handled"})),
    }
}
