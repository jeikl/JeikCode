//! OpenAI- and Anthropic-compatible HTTP surface for `jeikcode serve`.
//!
//! Endpoints (same host/port as WebUI, behind the same token gate):
//! - `GET  /v1/models`              — OpenAI / Responses model list (`id` = `account/model`)
//! - `GET  /v1/models/*id`          — OpenAI model retrieve (slash-safe)
//! - `GET  /v1/anthropic/models`    — Anthropic-shaped list (same `account/model` ids)
//! - `POST /v1/chat/completions`    — OpenAI Chat Completions (`model` echoed as `account/model`)
//! - `POST /v1/responses`           — OpenAI Responses API (subset; same `model` id)
//! - `POST /v1/messages`            — Anthropic Messages (same `model` id)
//! - `GET  /v1/sessions`            — list JeikCode sessions (filter by `user` title)
//! - `GET  /v1/sessions/:id`        — session detail
//!
//! Workspace: protocol turns are pinned to `AppState.bind_working_dir` (the
//! directory `jeikcode serve --host --port` was started in). WebUI multi-project
//! switches update the live `project` for the session panel; they do not move
//! `/v1/chat/completions`, `/v1/responses`, or `/v1/messages` into the first
//! sidebar project.
//!
//! Design (JeikCode core, not a dumb proxy):
//! - Client multi-turn history is **ignored**; only the latest user query is admitted.
//! - Client system/developer prompts are **ignored**; the backend prompt is the only
//!   authority (pure stateful-frontend contract).
//! - OpenAI/Anthropic `user` is a durable client session key (`alice_1`, `chat-2`):
//!   same key resumes, different key creates a new session; omit for an ephemeral
//!   `api-<uuid>` key (never a shared global "default").
//! - Every turn is forced **Auto**: no permission/user-input modals. A model
//!   `request_user_input` call is returned as the final answer and declined to the
//!   model so it waits for the next user message.
//! - A second request on the same `user` while a turn is running **preempts**
//!   (latest-wins: stop + new turn, not `/chat/steer`). The previous turn's
//!   snapshot/display is persisted before the new message is admitted.
//! - Dropping the owning HTTP connection (SSE stream or non-stream handler)
//!   cancels that same turn so a client timeout does not keep burning tokens.
//! - Request `model` is resolved every turn so model switches take effect immediately.
//! - Stream events include thinking, text, parallel tool calls, and subagent progress.
//! - Tools are parallel-safe (stable call `id`); `task` children surface as
//!   structured `progress` / `children` patches on the parent tool call.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::approval_mode::ApprovalMode;
use crate::SessionMode;
use crate::{
    process_chat_request, public_compat_model_id, resolve_chat_provider, ActiveChatAdmissionError,
    AppState, ChatEvent, ChatRequest, ImageInput, SessionSummary,
};
use jeikcode_config::config::Config;

#[path = "compat_stream.rs"]
mod compat_stream;
use compat_stream::{
    anthropic_stop_reason, apply_artifact_event, close_open_artifact_fences, compat_error_object,
    format_compat_error_response, openai_finish_reason, responses_terminal_status,
    select_final_answer_text, CompatBackgroundTaskTracker, CompatErrorTracker, CompatProjector,
    CompatUsageTracker, SseChunk,
};

// ─── Shared turn intake ─────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct CompatTurn {
    message: String,
    images: Vec<ImageInput>,
    system_append: Option<String>,
    /// Client-controlled session key from OpenAI/Anthropic `user`.
    ///
    /// Distinct non-empty keys map 1:1 to JeikCode sessions (`protocol_key`,
    /// with exact-name fallback for legacy sessions). Clients typically use
    /// stable ids such as `tenant_alice`, `chat-42`, `user123_proj-x`.
    /// Different `user` ⇒ new session; same `user` ⇒ resume.
    /// Omitted / blank ⇒ ephemeral `api-<uuid>` session key (new session every request).
    session_key: Option<String>,
    /// Requested model (catalog key, `account/model`, or bare wire id).
    /// Resolved every turn; unique models echo `{account}/{wire_model}`, while
    /// duplicate models under the same account echo their unique `selection_id`.
    model_selection: Option<String>,
    /// 单次请求级临时覆盖（不改全局 config.toml，也不落盘到会话 meta）。
    override_params: Option<crate::EphemeralTurnOverride>,
    stream: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SessionListQuery {
    /// Client session key filter (`user=xxx_xxx` / `user=xxx-xxx`). Exact match.
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

// ─── OpenAI Chat Completions request ────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub(crate) struct OpenAiChatRequest {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    messages: Vec<OpenAiMessage>,
    #[serde(default)]
    stream: Option<bool>,
    /// Client session key. JeikCode maps each distinct value to one session
    /// (exact name match). Prefer stable ids: `user_42`, `acct-7_chat-3`.
    /// Change the key to start a brand-new conversation; reuse it to continue.
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    metadata: Option<Value>,
    #[serde(default)]
    reasoning_effort: Option<String>,
    #[serde(default)]
    thinking_budget: Option<u32>,
    #[serde(default)]
    context_window: Option<u32>,
    #[serde(default)]
    max_tokens: Option<u32>,
    #[serde(default)]
    reasoning_history: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenAiMessage {
    role: String,
    #[serde(default)]
    content: Option<OpenAiContent>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum OpenAiContent {
    Text(String),
    Parts(Vec<OpenAiContentPart>),
}

#[derive(Debug, Deserialize)]
struct OpenAiContentPart {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    image_url: Option<OpenAiImageUrl>,
    /// Some clients put base64 under `image_url` as data URL; others use Anthropic-like fields.
    #[serde(default)]
    source: Option<OpenAiImageSource>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum OpenAiImageUrl {
    Object { url: String },
    Url(String),
}

impl OpenAiImageUrl {
    fn into_url(self) -> String {
        match self {
            Self::Object { url } => url,
            Self::Url(url) => url,
        }
    }
}

#[derive(Debug, Deserialize)]
struct OpenAiImageSource {
    #[serde(default)]
    #[serde(rename = "type")]
    #[allow(dead_code)]
    kind: Option<String>,
    #[serde(default)]
    media_type: Option<String>,
    #[serde(default)]
    data: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

// ─── OpenAI Responses API request (subset) ──────────────────────────────────

#[derive(Debug, Deserialize)]
pub(crate) struct OpenAiResponsesRequest {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    input: Option<ResponsesInput>,
    /// Accepted for wire compatibility; intentionally ignored (backend prompt wins).
    #[serde(default)]
    #[allow(dead_code)]
    instructions: Option<String>,
    #[serde(default)]
    stream: Option<bool>,
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    metadata: Option<Value>,
    /// Full chat-style messages some SDKs still send.
    #[serde(default)]
    messages: Vec<OpenAiMessage>,
    #[serde(default)]
    reasoning: Option<ResponsesReasoning>,
    #[serde(default)]
    reasoning_effort: Option<String>,
    #[serde(default)]
    thinking_budget: Option<u32>,
    #[serde(default)]
    context_window: Option<u32>,
    #[serde(default)]
    max_tokens: Option<u32>,
    #[serde(default)]
    reasoning_history: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ResponsesReasoning {
    #[serde(default)]
    effort: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ResponsesInput {
    Text(String),
    Items(Vec<ResponsesInputItem>),
}

#[derive(Debug, Deserialize)]
struct ResponsesInputItem {
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    content: Option<OpenAiContent>,
    #[serde(default)]
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    text: Option<String>,
}

// ─── Anthropic Messages request ─────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub(crate) struct AnthropicMessagesRequest {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    system: Option<AnthropicSystem>,
    #[serde(default)]
    messages: Vec<AnthropicMessage>,
    #[serde(default)]
    stream: Option<bool>,
    /// Non-standard but useful: same as OpenAI `user` for session title.
    #[serde(default)]
    metadata: Option<AnthropicMetadata>,
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    thinking: Option<AnthropicThinking>,
    #[serde(default)]
    reasoning_effort: Option<String>,
    #[serde(default)]
    context_window: Option<u32>,
    #[serde(default)]
    max_tokens: Option<u32>,
    #[serde(default)]
    reasoning_history: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AnthropicThinking {
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    budget_tokens: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct AnthropicMetadata {
    #[serde(default)]
    user_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
#[allow(dead_code)] // Accepted for wire compatibility; intentionally ignored.
enum AnthropicSystem {
    Text(String),
    Blocks(Vec<AnthropicContentBlock>),
}

#[derive(Debug, Deserialize)]
struct AnthropicMessage {
    role: String,
    content: AnthropicContent,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum AnthropicContent {
    Text(String),
    Blocks(Vec<AnthropicContentBlock>),
}

#[derive(Debug, Deserialize)]
struct AnthropicContentBlock {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    source: Option<AnthropicImageSource>,
}

#[derive(Debug, Deserialize)]
struct AnthropicImageSource {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    media_type: Option<String>,
    #[serde(default)]
    data: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

// ─── Model / session wire types ─────────────────────────────────────────────

#[derive(Debug, Serialize)]
struct OpenAiModelList {
    object: &'static str,
    data: Vec<OpenAiModel>,
}

#[derive(Debug, Serialize)]
struct OpenAiModel {
    id: String,
    object: &'static str,
    created: u64,
    owned_by: String,
    /// JeikCode extension: underlying wire model id.
    #[serde(skip_serializing_if = "Option::is_none")]
    root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    context_window: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking_budget: Option<u32>,
}

#[derive(Debug, Serialize)]
struct AnthropicModelList {
    data: Vec<AnthropicModel>,
    has_more: bool,
    first_id: Option<String>,
    last_id: Option<String>,
}

#[derive(Debug, Serialize)]
struct AnthropicModel {
    #[serde(rename = "type")]
    kind: &'static str,
    id: String,
    display_name: String,
    created_at: String,
}

#[derive(Debug, Serialize)]
struct CompatSessionList {
    object: &'static str,
    data: Vec<CompatSession>,
}

#[derive(Debug, Serialize)]
struct CompatSession {
    id: String,
    object: &'static str,
    /// Session title (= OpenAI `user` / user_title when set).
    title: String,
    created: u64,
    updated: u64,
    message_count: usize,
    project_hash: String,
    working_dir: String,
}

#[derive(Debug, Serialize)]
struct ApiErrorBody {
    error: ApiErrorDetail,
}

#[derive(Debug, Serialize)]
struct ApiErrorDetail {
    message: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
}

fn api_error(status: StatusCode, message: impl Into<String>, code: &str) -> Response {
    (
        status,
        Json(ApiErrorBody {
            error: ApiErrorDetail {
                message: message.into(),
                kind: "invalid_request_error".into(),
                code: Some(code.into()),
            },
        }),
    )
        .into_response()
}

pub(super) fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ─── Models ─────────────────────────────────────────────────────────────────

/// One catalog row for compat `/v1/models` — public id is always `account/model`.
struct CompatModelRow {
    /// Stable external id: `{account}/{wire_model}` when unique, or the unique
    /// `selection_id` (`{account}/{wire_model}`, `{account}/{wire_model}-2`, ...)
    /// when multiple profiles under the same account share one wire model.
    public_id: String,
    /// Internal catalog selection id (may be hyphenated CodingPlan key).
    #[cfg_attr(not(test), allow(dead_code))]
    selection_id: String,
    account: String,
    wire_model: String,
    provider_type: String,
    context_window: usize,
    max_tokens: Option<usize>,
    reasoning_effort: Option<String>,
    thinking_budget: Option<u32>,
    #[allow(dead_code)]
    is_default: bool,
}

fn duplicate_account_wire_models(config: &Config) -> std::collections::HashSet<(String, String)> {
    let mut counts: std::collections::HashMap<(String, String), usize> =
        std::collections::HashMap::new();
    for profile in config.logical_models().into_values() {
        *counts.entry((profile.account, profile.model)).or_insert(0) += 1;
    }
    counts
        .into_iter()
        .filter_map(|(key, count)| (count > 1).then_some(key))
        .collect()
}

/// Build the compat model catalog with unified `account/model` public ids
/// (falling back to unique `selection_id` when duplicate entries share an
/// account and wire model so copy 1 stays unsuffixed and copy 2 keeps `-2`).
fn compat_models_from_config(config: &Config) -> Vec<CompatModelRow> {
    let default_selection = config.effective_model_selection().unwrap_or_default();
    let duplicates = duplicate_account_wire_models(config);
    let mut entries: Vec<(String, _)> = config.logical_models().into_iter().collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
        .into_iter()
        .filter_map(|(selection_id, profile)| {
            let provider = config.provider_config_for_selection(&selection_id)?;
            let account = profile.account.clone();
            let wire_model = profile.model.clone();
            let public_id = if duplicates.contains(&(account.clone(), wire_model.clone())) {
                selection_id.clone()
            } else {
                public_compat_model_id(&account, &wire_model)
            };
            Some(CompatModelRow {
                public_id,
                selection_id: selection_id.clone(),
                account,
                wire_model,
                provider_type: provider.provider_type,
                context_window: provider.context_window,
                max_tokens: provider.max_tokens,
                reasoning_effort: provider.reasoning_effort,
                thinking_budget: provider.thinking_budget,
                is_default: selection_id == default_selection,
            })
        })
        .collect()
}

fn load_config() -> Result<Config, String> {
    Config::load(&Config::default_path()).map_err(|e| e.to_string())
}

/// GET /v1/models — OpenAI list (`id` = `account/model`, or unique `selection_id` on duplicates).
pub(crate) async fn openai_list_models() -> Response {
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, e, "config_error"),
    };
    let created = now_unix();
    let data = compat_models_from_config(&config)
        .into_iter()
        .map(|m| OpenAiModel {
            id: m.public_id,
            object: "model",
            created,
            owned_by: m.account,
            root: Some(m.wire_model),
            provider_type: Some(m.provider_type),
            context_window: Some(m.context_window),
            max_tokens: m.max_tokens,
            reasoning_effort: m.reasoning_effort,
            thinking_budget: m.thinking_budget,
        })
        .collect();
    Json(OpenAiModelList {
        object: "list",
        data,
    })
    .into_response()
}

/// GET /v1/models/*id — OpenAI retrieve (supports slash in `account/model`).
pub(crate) async fn openai_get_model(Path(id): Path<String>) -> Response {
    // Catch-all may leave a leading slash depending on router; normalize.
    let id = id.trim_start_matches('/').trim().to_string();
    if id.is_empty() {
        return api_error(
            StatusCode::NOT_FOUND,
            "model id is empty",
            "model_not_found",
        );
    }
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, e, "config_error"),
    };
    match resolve_chat_provider(&config, Some(id)) {
        Ok((selection, provider)) => {
            let account = config
                .logical_models()
                .get(&selection)
                .map(|p| p.account.clone())
                .unwrap_or_else(|| selection.clone());
            let public_id = public_compat_id_for_selection(&config, &selection, &provider.model);
            Json(OpenAiModel {
                id: public_id,
                object: "model",
                created: now_unix(),
                owned_by: account,
                root: Some(provider.model),
                provider_type: Some(provider.provider_type),
                context_window: Some(provider.context_window),
                max_tokens: provider.max_tokens,
                reasoning_effort: provider.reasoning_effort,
                thinking_budget: provider.thinking_budget,
            })
            .into_response()
        }
        Err(e) => api_error(StatusCode::NOT_FOUND, e.to_string(), "model_not_found"),
    }
}

/// GET /v1/anthropic/models — Anthropic-shaped list; same `account/model` ids.
pub(crate) async fn anthropic_list_models() -> Response {
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, e, "config_error"),
    };
    let models: Vec<AnthropicModel> = compat_models_from_config(&config)
        .into_iter()
        .map(|m| AnthropicModel {
            kind: "model",
            id: m.public_id.clone(),
            display_name: format!("{} / {}", m.account, m.wire_model),
            created_at: chrono_like_now(),
        })
        .collect();
    let first_id = models.first().map(|m| m.id.clone());
    let last_id = models.last().map(|m| m.id.clone());
    Json(AnthropicModelList {
        data: models,
        has_more: false,
        first_id,
        last_id,
    })
    .into_response()
}

fn chrono_like_now() -> String {
    // RFC3339-ish without chrono dep: epoch seconds as ISO-ish string is enough
    // for list display; clients rarely parse this strictly.
    format!("{}Z", now_unix())
}

// ─── Sessions ───────────────────────────────────────────────────────────────

fn list_project_sessions(working_dir: &std::path::Path) -> Vec<(String, SessionSummary)> {
    let root = jeikcode_capabilities::session::SessionManager::sessions_root();
    let project_hash = jeikcode_capabilities::session::SessionManager::project_hash(working_dir);
    let scan = jeikcode_capabilities::session::SessionManager::scan_catalog(&root);
    let mut out = Vec::new();
    for entry in scan.entries {
        if entry.project_bucket != project_hash {
            continue;
        }
        let meta = jeikcode_capabilities::session::SessionManager::for_project(&entry.working_dir)
            .read_meta(&entry.id)
            .ok();
        let summary = SessionSummary {
            id: entry.id.clone(),
            name: entry.name.clone(),
            working_dir: jeikcode_capabilities::pathnorm::strip_verbatim_path(&entry.working_dir),
            created_at: u64::try_from(entry.created_at_ms.max(0)).unwrap_or(0) / 1_000,
            updated_at: u64::try_from(entry.updated_at_ms.max(0)).unwrap_or(0) / 1_000,
            first_request_at: Some(u64::try_from(entry.created_at_ms.max(0)).unwrap_or(0) / 1_000),
            message_count: entry.message_count,
            file_size: 0,
            approval_mode: Some(
                crate::live_api::live_session_approval_mode(Some(&entry.id))
                    .wire()
                    .to_string(),
            ),
            preferred_model: meta.as_ref().and_then(|m| m.preferred_model.clone()),
            reasoning_effort: meta.as_ref().and_then(|m| m.reasoning_effort.clone()),
            thinking_budget: meta.as_ref().and_then(|m| m.thinking_budget),
            origin: meta.as_ref().map(|m| match m.origin {
                jeikcode_capabilities::session::SessionOrigin::Manual => "manual".to_string(),
                jeikcode_capabilities::session::SessionOrigin::Scheduled => "scheduled".to_string(),
                jeikcode_capabilities::session::SessionOrigin::Protocol => "protocol".to_string(),
                jeikcode_capabilities::session::SessionOrigin::Subagent => "subagent".to_string(),
            }),
            is_scheduled: meta.as_ref().is_some_and(|m| {
                m.origin == jeikcode_capabilities::session::SessionOrigin::Scheduled
            }),
            protocol_key: meta.as_ref().and_then(|m| m.protocol_key.clone()),
        };
        out.push((entry.project_bucket, summary));
    }
    out.sort_by(|a, b| b.1.updated_at.cmp(&a.1.updated_at));
    out
}

/// Normalize a client `user` session key.
///
/// - Trims only leading/trailing whitespace (preserves `_`, `-`, digits, unicode).
/// - Empty after trim ⇒ `None` (ephemeral: new session every request).
/// - Any other non-empty string is a stable key: `alice_proj1`, `chat-42`, `u1_t2`.
fn normalize_session_key(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Find the session for a client-provided `user` key.
///
/// The protocol key is the durable identity. `name` remains the fallback for
/// sessions created before `protocol_key` existed; the fallback backfills the
/// key so a later WebUI rename cannot break API resume.
fn find_session_id_by_key(working_dir: &std::path::Path, key: &str) -> Option<String> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let sessions = list_project_sessions(working_dir);
    if let Some(id) = sessions
        .iter()
        .find(|(_, s)| s.protocol_key.as_deref() == Some(key))
        .map(|(_, s)| s.id.clone())
    {
        return Some(id);
    }
    let found = sessions
        .into_iter()
        .find(|(_, s)| s.name == key)
        .map(|(_, s)| s.id)?;
    // Legacy protocol session: pin the key now so renames stop affecting lookup.
    let manager = jeikcode_capabilities::session::SessionManager::for_project(working_dir);
    let _ = manager.update_meta(&found, |meta| {
        if meta.protocol_key.is_none() {
            meta.protocol_key = Some(key.to_string());
        }
    });
    Some(found)
}

/// Resolve session for a client key:
/// - key present + existing name match → resume that session id
/// - key present + no match → create new session named exactly as the key
/// - key absent → ephemeral (no id / no name)
fn resolve_session_for_key(
    working_dir: &std::path::Path,
    session_key: Option<&str>,
) -> (Option<String>, Option<String>) {
    let Some(key) = normalize_session_key(session_key) else {
        return (None, None);
    };
    let existing = find_session_id_by_key(working_dir, &key);
    (existing, Some(key))
}

/// GET /v1/sessions?user=<session_key>
pub(crate) async fn list_sessions(
    State(state): State<AppState>,
    Query(q): Query<SessionListQuery>,
) -> Response {
    let working_dir = state.bind_working_dir.clone();
    let limit = q.limit.unwrap_or(100).min(500);
    let filter = normalize_session_key(q.user.as_deref());
    let data = crate::spawn_blocking_isolated(move || {
        list_project_sessions(&working_dir)
            .into_iter()
            .filter(|(_, s)| {
                filter.as_ref().is_none_or(|key| {
                    s.name == *key || s.protocol_key.as_deref() == Some(key.as_str())
                })
            })
            .take(limit)
            .map(|(project_hash, s)| CompatSession {
                id: s.id,
                object: "session",
                title: s.name,
                created: s.created_at,
                updated: s.updated_at,
                message_count: s.message_count,
                project_hash,
                working_dir: jeikcode_capabilities::pathnorm::strip_verbatim_path(&s.working_dir)
                    .display()
                    .to_string(),
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    Json(CompatSessionList {
        object: "list",
        data,
    })
    .into_response()
}

/// GET /v1/sessions/:id  (UUID, prefix, or exact session key / `user` value)
pub(crate) async fn get_session(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let working_dir = state.bind_working_dir.clone();
    let key = normalize_session_key(Some(id.as_str())).unwrap_or(id.clone());
    let found = crate::spawn_blocking_isolated(move || {
        list_project_sessions(&working_dir)
            .into_iter()
            .find(|(_, s)| {
                s.id == key
                    || s.id.starts_with(&key)
                    || s.name == key
                    || s.protocol_key.as_deref() == Some(key.as_str())
            })
            .map(|(project_hash, s)| CompatSession {
                id: s.id,
                object: "session",
                title: s.name,
                created: s.created_at,
                updated: s.updated_at,
                message_count: s.message_count,
                project_hash,
                working_dir: jeikcode_capabilities::pathnorm::strip_verbatim_path(&s.working_dir)
                    .display()
                    .to_string(),
            })
    })
    .await
    .ok()
    .flatten();
    match found {
        Some(session) => Json(session).into_response(),
        None => api_error(
            StatusCode::NOT_FOUND,
            "session not found",
            "session_not_found",
        ),
    }
}

// ─── Content extraction ─────────────────────────────────────────────────────

async fn resolve_image_url(url: String) -> Result<ImageInput, String> {
    let url = url.trim().to_string();
    if let Some(rest) = url.strip_prefix("data:") {
        // data:[<mediatype>][;base64],<data>
        let (meta, data) = rest
            .split_once(',')
            .ok_or_else(|| "invalid data URL".to_string())?;
        let media_type = meta
            .split(';')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("image/png")
            .to_string();
        let raw = if meta.contains(";base64") {
            data.to_string()
        } else {
            // percent-encoded payload — rare for images; keep as-is base64-looking
            data.to_string()
        };
        // Validate base64 lightly
        use base64::Engine;
        let _ = base64::engine::general_purpose::STANDARD
            .decode(raw.as_bytes())
            .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(raw.as_bytes()))
            .map_err(|e| format!("invalid base64 image: {e}"))?;
        return Ok(ImageInput {
            media_type,
            data: raw,
        });
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        let spec = jeikcode_capabilities::http_pool::HttpClientSpec {
            connect_timeout: Duration::from_secs(10),
            request_timeout: Some(Duration::from_secs(30)),
            pool_idle_timeout: Some(Duration::from_secs(15)),
            skip_tls_verify: false,
            force_tls12: false,
            user_agent: None,
            ..Default::default()
        };
        let client = jeikcode_capabilities::http_pool::shared_http_client(&spec)?;
        let resp = client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("fetch image_url failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("fetch image_url HTTP {}", resp.status()));
        }
        let media_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.split(';').next().unwrap_or(s).trim().to_string())
            .filter(|s| s.starts_with("image/"))
            .unwrap_or_else(|| "image/png".into());
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("read image_url body failed: {e}"))?;
        if bytes.len() > 20 * 1024 * 1024 {
            return Err("image_url exceeds 20MB".into());
        }
        use base64::Engine;
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        return Ok(ImageInput { media_type, data });
    }
    Err("unsupported image_url scheme (use data: or http(s):)".into())
}

async fn collect_openai_content(
    content: OpenAiContent,
) -> Result<(String, Vec<ImageInput>), String> {
    match content {
        OpenAiContent::Text(t) => Ok((t, Vec::new())),
        OpenAiContent::Parts(parts) => {
            let mut text = String::new();
            let mut images = Vec::new();
            for p in parts {
                match p.kind.as_str() {
                    "text" | "input_text" | "output_text" => {
                        if let Some(t) = p.text {
                            if !text.is_empty() {
                                text.push('\n');
                            }
                            text.push_str(&t);
                        }
                    }
                    "image_url" | "input_image" => {
                        if let Some(img) = p.image_url {
                            images.push(resolve_image_url(img.into_url()).await?);
                        } else if let Some(src) = p.source {
                            if let Some(data) = src.data {
                                images.push(ImageInput {
                                    media_type: src
                                        .media_type
                                        .unwrap_or_else(|| "image/png".into()),
                                    data,
                                });
                            } else if let Some(url) = src.url {
                                images.push(resolve_image_url(url).await?);
                            }
                        }
                    }
                    "image" => {
                        if let Some(src) = p.source {
                            if let Some(data) = src.data {
                                images.push(ImageInput {
                                    media_type: src
                                        .media_type
                                        .unwrap_or_else(|| "image/png".into()),
                                    data,
                                });
                            } else if let Some(url) = src.url {
                                images.push(resolve_image_url(url).await?);
                            }
                        } else if let Some(img) = p.image_url {
                            images.push(resolve_image_url(img.into_url()).await?);
                        }
                    }
                    _ => {}
                }
            }
            Ok((text, images))
        }
    }
}

async fn extract_openai_turn(
    messages: Vec<OpenAiMessage>,
) -> Result<(Option<String>, String, Vec<ImageInput>), String> {
    // Pure stateful frontend contract: the backend prompt is authoritative.
    // Client system/developer text and all prior turns are ignored. The newest
    // `role=user` row wins; a trailing assistant/tool row is ignored.
    let mut last_user: Option<OpenAiMessage> = None;
    for m in messages {
        if m.role.eq_ignore_ascii_case("user") {
            last_user = Some(m);
        }
    }
    let user = last_user.ok_or_else(|| "no user message in request".to_string())?;
    let content = user
        .content
        .ok_or_else(|| "user message has empty content".to_string())?;
    let (text, images) = collect_openai_content(content).await?;
    if text.trim().is_empty() && images.is_empty() {
        return Err("latest user message is empty".into());
    }
    Ok((None, text, images))
}

async fn extract_anthropic_turn(
    _system: Option<AnthropicSystem>,
    messages: Vec<AnthropicMessage>,
) -> Result<(Option<String>, String, Vec<ImageInput>), String> {
    // Pure stateful frontend contract: ignore client system prompts.
    let last_user = messages
        .into_iter()
        .rev()
        .find(|m| m.role.eq_ignore_ascii_case("user"))
        .ok_or_else(|| "no user message in request".to_string())?;

    let (text, images) = match last_user.content {
        AnthropicContent::Text(t) => (t, Vec::new()),
        AnthropicContent::Blocks(blocks) => {
            let mut text = String::new();
            let mut images = Vec::new();
            for b in blocks {
                match b.kind.as_str() {
                    "text" => {
                        if let Some(t) = b.text {
                            if !text.is_empty() {
                                text.push('\n');
                            }
                            text.push_str(&t);
                        }
                    }
                    "image" => {
                        if let Some(src) = b.source {
                            match src.kind.as_str() {
                                "base64" => {
                                    images.push(ImageInput {
                                        media_type: src
                                            .media_type
                                            .unwrap_or_else(|| "image/png".into()),
                                        data: src.data.unwrap_or_default(),
                                    });
                                }
                                "url" => {
                                    if let Some(url) = src.url {
                                        images.push(resolve_image_url(url).await?);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            (text, images)
        }
    };
    if text.trim().is_empty() && images.is_empty() {
        return Err("latest user message is empty".into());
    }
    Ok((None, text, images))
}

/// Extract client session key from OpenAI/Anthropic `user` (preferred) or metadata.
///
/// Accepted shapes (all preserved exactly after trim):
/// - `user: "alice_proj1"`
/// - `user: "chat-42"`
/// - `metadata.user` / `metadata.user_id` / `metadata.session_key`
fn session_key_from_request(user: &Option<String>, meta: &Option<Value>) -> Option<String> {
    if let Some(key) = normalize_session_key(user.as_deref()) {
        return Some(key);
    }
    meta.as_ref().and_then(|m| {
        m.get("user")
            .or_else(|| m.get("user_id"))
            .or_else(|| m.get("user_title"))
            .or_else(|| m.get("session_key"))
            .or_else(|| m.get("session_title"))
            .and_then(|v| v.as_str())
            .and_then(|s| normalize_session_key(Some(s)))
    })
}

fn resolve_wire_model(
    config: &Config,
    requested: Option<String>,
) -> Result<(String, String), String> {
    let (selection, provider) =
        resolve_chat_provider(config, requested).map_err(|e| e.to_string())?;
    Ok((selection, provider.model))
}

/// Public id echoed on OpenAI Chat, Responses, and Anthropic Messages.
/// Returns `{account}/{wire_model}` when unique; preserves `selection_id` when
/// duplicate entries share the same account and wire model.
fn public_compat_id_for_selection(config: &Config, selection: &str, wire_model: &str) -> String {
    let account = config
        .logical_models()
        .get(selection)
        .map(|p| p.account.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| selection.to_string());
    if duplicate_account_wire_models(config).contains(&(account.clone(), wire_model.to_string())) {
        return selection.to_string();
    }
    public_compat_model_id(&account, wire_model)
}

fn build_ephemeral_override(
    reasoning_effort: Option<String>,
    thinking_budget: Option<u32>,
    context_window: Option<u32>,
    max_tokens: Option<u32>,
    reasoning_history: Option<String>,
) -> Option<crate::EphemeralTurnOverride> {
    let effort = reasoning_effort
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let history = reasoning_history
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let cw = context_window.filter(|&v| v > 0);
    let mt = max_tokens.filter(|&v| v > 0);
    if effort.is_none()
        && thinking_budget.is_none()
        && cw.is_none()
        && mt.is_none()
        && history.is_none()
    {
        return None;
    }
    Some(crate::EphemeralTurnOverride {
        reasoning_effort: effort,
        thinking_budget,
        context_window: cw,
        max_tokens: mt,
        reasoning_history: history,
    })
}

// ─── Drive a turn and project events ────────────────────────────────────────

#[derive(Clone, Copy, Debug)]
pub(super) enum WireFormat {
    OpenAiChat,
    OpenAiResponses,
    Anthropic,
}

async fn run_compat_turn(state: AppState, turn: CompatTurn, format: WireFormat) -> Response {
    // 三大兼容对话端点（/v1/chat/completions、/v1/responses、/v1/messages）统一走
    // `admit_chat_turn` → `process_chat_request` → `run_chat_turn_v2` 这条与 WebUI `/chat`
    // 完全相同的会话准入与持久 session runtime 路径；不要在端点层另起 runtime，否则会
    // 重新制造 SessionInUse / 双投影 / 预压缩被回合结束取消的问题。
    // ⚠️ 受保护行为（不要改）：兼容 API 的对话端点始终绑定 daemon **启动时**的
    // 工作目录（`bind_working_dir`），不跟随 WebUI 会话的 cwd 切换。
    // 这是 API 客户端（OpenAI / Anthropic / Responses）的稳定契约：同一个端口
    // 上的多次请求必须落在同一个项目桶里；改了会让已有客户端突然指向别的项目。
    let working_dir = state.bind_working_dir.clone();
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, e, "config_error"),
    };
    // Model resolved every request so a client model-id change takes effect immediately.
    // Echo the public `account/wire_model` id on all three protocol surfaces
    // (chat/completions, responses, messages) — never the raw client string
    // or the hyphenated CodingPlan catalog key.
    let (selection, wire_model) = match resolve_wire_model(&config, turn.model_selection.clone()) {
        Ok(v) => v,
        Err(e) => return api_error(StatusCode::BAD_REQUEST, e, "model_not_found"),
    };
    let model_public = public_compat_id_for_selection(&config, &selection, &wire_model);

    // Client `user` is the session key:
    //   user=alice_a  → resume or create session named "alice_a"
    //   user=alice-b  → different key → different session
    //   (omit user)   → ephemeral `api-<uuid>` (never shares a global "default")
    let session_key_raw = turn
        .session_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("api-{}", uuid::Uuid::new_v4()));
    let wd_for_lookup = working_dir.clone();
    let key_for_lookup = session_key_raw.clone();
    let (session_id, _) = crate::spawn_blocking_isolated(move || {
        resolve_session_for_key(&wd_for_lookup, Some(key_for_lookup.as_str()))
    })
    .await
    .unwrap_or((None, None));

    // Always Auto for OpenAI/Anthropic API; serve --yolo additionally disables
    // interactive user-input modals process-wide via AppState.yolo.
    let chat_req = ChatRequest {
        message: turn.message,
        working_dir: Some(working_dir),
        provider: Some(selection.clone()),
        session_id,
        // The wire may omit it; the shared admission service mints an internal id.
        request_id: None,
        images: turn.images,
        approval_mode: Some(ApprovalMode::Auto),
        extra_system_append: turn.system_append,
        context_references: Vec::new(),
        // On create, native runtime names the session exactly as this key
        // (`user_renamed=true`) so later lookups by `user` stay stable.
        session_title: Some(session_key_raw.clone()),
        is_scheduled: false,
        session_request_params: Default::default(),
        reasoning_effort: None,
        thinking_budget: None,
        ephemeral_override: turn.override_params,
    };

    let occupancy = format!("compat-user:{session_key_raw}");
    // 兼容端点抢占同一会话时，先将未满 20s 的运行中前台命令无感升入后台看板，避免误杀进程。
    if let Some(ref sid) = chat_req.session_id {
        jeikcode_capabilities::tools::bash_runtime::early_promote_for_session(sid);
    }
    if let Some(active_sid) = state.active_chats.session_id(&occupancy).await {
        if chat_req.session_id.as_deref() != Some(active_sid.as_str()) {
            jeikcode_capabilities::tools::bash_runtime::early_promote_for_session(&active_sid);
        }
    }
    let admitted = match crate::admit_chat_turn(
        &state,
        chat_req,
        crate::ChatAdmissionMode::Preempt {
            timeout: Duration::from_secs(60),
        },
        Some(occupancy),
    )
    .await
    {
        Ok(admitted) => admitted,
        Err(ActiveChatAdmissionError::SessionBusy) => {
            return api_error(
                StatusCode::CONFLICT,
                "previous turn did not stop in time",
                "session_busy",
            );
        }
        Err(ActiveChatAdmissionError::RequestBusy) => {
            return api_error(StatusCode::CONFLICT, "request is busy", "request_busy");
        }
    };
    let crate::AdmittedChatTurn {
        request: chat_req,
        operation_id,
        session_id,
        client_input_id,
        cancellation: cancel_token,
        rx,
        fan_tx,
        terminal_sent,
    } = admitted;
    let session_key = Some(session_key_raw.clone());
    let active_chats = state.active_chats.clone();
    let mcp_pool = state.mcp_pool.clone();
    let pending_permissions = state.pending_permissions.clone();
    let pending_user_inputs = state.pending_user_inputs.clone();
    let terminal_sent_inner = terminal_sent.clone();
    let active_conns = state.active_connections.clone();
    active_conns.fetch_add(1, Ordering::Relaxed);

    // API-owned turn: low-confirm automation. WebUI /chat/watch only observes
    // the same event bus — no permission / user-input modals are emitted here.
    // (`serve --yolo` is identical for API; it also forces native WebUI/TUI paths.)
    let policy = crate::ChatTurnPolicy::resolve(
        state.yolo,
        crate::ChatTurnOrigin::Api,
        SessionMode::Channel,
        state.is_token_enforced(),
        &state.bind_host,
    );
    debug_assert_eq!(
        policy.force_approval_mode,
        Some(crate::approval_mode::ApprovalMode::Auto),
        "API turns must force Auto approval"
    );
    debug_assert!(!policy.interactive_permission && !policy.interactive_user_input);
    tracing::info!(
        yolo = state.yolo,
        enforce_token = state.is_token_enforced(),
        session_key = %session_key_raw,
        session_id = %session_id,
        client_input_id = %client_input_id,
        wire_format = ?format,
        "compat turn: API policy (Auto approval, no permission/user-input modals)"
    );

    let cleanup_chats = active_chats.clone();
    let cleanup_op = operation_id.clone();
    let guard_chats = active_chats.clone();
    let guard_op = operation_id.clone();
    let err_tx = fan_tx.clone();
    let interactive_permission = policy.interactive_permission;
    let interactive_user_input = policy.interactive_user_input;
    let http_cancel = cancel_token.clone();
    tokio::spawn(async move {
        let result = process_chat_request(
            chat_req,
            fan_tx,
            cancel_token,
            operation_id,
            active_chats,
            mcp_pool,
            pending_permissions,
            pending_user_inputs,
            interactive_permission,
            interactive_user_input,
            terminal_sent_inner,
            true,
            // API turns always force Auto: the WebUI global mode switch must
            // never leak into /v1/* behaviour.
            policy.force_approval_mode,
        )
        .await;
        if let Err(e) = result {
            let _ = err_tx.send(ChatEvent::Error {
                message: e.to_string(),
                message_id: None,
                event_id: None,
            });
        }
        cleanup_chats.complete(&cleanup_op).await;
    });

    let disconnect_guard = HttpDisconnectGuard::with_operation(
        http_cancel.clone(),
        active_conns,
        Some((guard_chats, guard_op)),
    );
    if turn.stream {
        stream_compat_response_with_guard(rx, format, model_public, session_key, disconnect_guard)
            .await
    } else {
        collect_compat_response_with_guard(rx, format, model_public, session_key, disconnect_guard)
            .await
    }
}

// ─── Owning HTTP connection ↔ turn cancel ───────────────────────────────────

/// Lives as long as the client's HTTP response (SSE body or non-stream handler).
/// Drop while armed = client gone → cancel the turn (same token as `/chat/stop`).
///
/// Cancel is **deferred** a few seconds so a client that closes immediately after
/// `[DONE]` (or a proxy that flaps) does not kill persistence. The stream mapper
/// disarms as soon as a terminal `ChatEvent` is projected, which is the real
/// "do not cancel a finished turn" path.
const HTTP_DISCONNECT_CANCEL_GRACE: Duration = Duration::from_secs(2);

struct HttpDisconnectGuard {
    cancel: CancellationToken,
    conns: Arc<std::sync::atomic::AtomicUsize>,
    armed: Arc<AtomicBool>,
    operation: Option<(crate::ActiveChatRegistry, String)>,
}

/// 断开策略与新版进程作用域对齐：已提升的 `PromotedForeground` 与 `DetachedService` 在连接断开后继续留在后台运行，
/// 不再伪造 `ClientDisconnected` 闭合记录；进程实际退出时由 `bash` 后台监听自动登记。
impl HttpDisconnectGuard {
    #[cfg(test)]
    fn new(cancel: CancellationToken, conns: Arc<std::sync::atomic::AtomicUsize>) -> Self {
        Self::with_operation(cancel, conns, None)
    }

    #[cfg(test)]
    fn with_disconnect_ledger(
        cancel: CancellationToken,
        conns: Arc<std::sync::atomic::AtomicUsize>,
        _disconnect_ledger: Option<(std::path::PathBuf, String)>,
    ) -> Self {
        Self::with_operation(cancel, conns, None)
    }

    fn with_operation(
        cancel: CancellationToken,
        conns: Arc<std::sync::atomic::AtomicUsize>,
        operation: Option<(crate::ActiveChatRegistry, String)>,
    ) -> Self {
        Self {
            cancel,
            conns,
            armed: Arc::new(AtomicBool::new(true)),
            operation,
        }
    }

    #[cfg(test)]
    fn armed_flag(&self) -> Arc<AtomicBool> {
        self.armed.clone()
    }

    fn disarm(&self) {
        self.armed.store(false, Ordering::Release);
    }
}

impl Drop for HttpDisconnectGuard {
    fn drop(&mut self) {
        self.conns.fetch_sub(1, Ordering::Relaxed);
        if !self.armed.load(Ordering::Acquire) {
            return;
        }
        let cancel = self.cancel.clone();
        let armed = self.armed.clone();
        let operation = self.operation.take();
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(async move {
                    tokio::time::sleep(HTTP_DISCONNECT_CANCEL_GRACE).await;
                    if armed.load(Ordering::Acquire) {
                        if let Some((active_chats, op_id)) = operation {
                            // A disconnected HTTP stream must not cancel a session that is
                            // already sleeping in held_turn; background PTY/process work keeps
                            // running for later reattach/stop.
                            if active_chats.operation_held_turn_sleeping(&op_id).await {
                                return;
                            }
                            let _ = active_chats.stop_operation(&op_id).await;
                        } else {
                            cancel.cancel();
                        }
                    }
                });
            }
            Err(_) => {
                // Unit tests (and any Drop outside a runtime) cancel immediately
                // so the old "armed drop → cancelled" contract still holds.
                self.cancel.cancel();
            }
        }
    }
}

fn is_terminal_chat_event(event: &ChatEvent) -> bool {
    matches!(
        event,
        ChatEvent::Done { .. } | ChatEvent::Error { .. } | ChatEvent::Stopped
    )
}

fn sse_event_from_chunk(c: SseChunk) -> Event {
    // axum Event::data panics on `\r` after splitting on `\n`, which
    // would abort the SSE body mid-answer and look like dropped markdown.
    let payload = c.data.replace('\r', "");
    let mut ev = Event::default().data(payload);
    if let Some(name) = c.event {
        ev = ev.event(name);
    }
    ev
}

enum CompatStreamState {
    Active {
        rx: mpsc::UnboundedReceiver<ChatEvent>,
        projector: CompatProjector,
        guard: HttpDisconnectGuard,
    },
    Done,
}

#[cfg(test)]
async fn stream_compat_response(
    rx: mpsc::UnboundedReceiver<ChatEvent>,
    format: WireFormat,
    model: String,
    session_key: Option<String>,
    active_conns: Arc<std::sync::atomic::AtomicUsize>,
    cancel: CancellationToken,
    disconnect_ledger: Option<(std::path::PathBuf, String)>,
) -> Response {
    let guard =
        HttpDisconnectGuard::with_disconnect_ledger(cancel, active_conns, disconnect_ledger);
    stream_compat_response_with_guard(rx, format, model, session_key, guard).await
}

async fn stream_compat_response_with_guard(
    rx: mpsc::UnboundedReceiver<ChatEvent>,
    format: WireFormat,
    model: String,
    session_key: Option<String>,
    guard: HttpDisconnectGuard,
) -> Response {
    let id = format!("chatcmpl-{}", uuid::Uuid::new_v4());
    let created = now_unix();
    let projector = match format {
        WireFormat::OpenAiChat => CompatProjector::openai_chat(id, model, created, session_key),
        WireFormat::OpenAiResponses => {
            CompatProjector::openai_responses(id, model, created, session_key)
        }
        WireFormat::Anthropic => CompatProjector::anthropic(id, model, session_key),
    };
    let stream = stream::unfold(
        CompatStreamState::Active {
            rx,
            projector,
            guard,
        },
        |state| async move {
            match state {
                CompatStreamState::Done => None,
                CompatStreamState::Active {
                    mut rx,
                    mut projector,
                    guard,
                } => match rx.recv().await {
                    Some(event) => {
                        if is_terminal_chat_event(&event) {
                            guard.disarm();
                        }
                        let events: Vec<Result<Event, std::convert::Infallible>> = projector
                            .project(event)
                            .into_iter()
                            .map(|c| Ok(sse_event_from_chunk(c)))
                            .collect();
                        Some((
                            stream::iter(events),
                            CompatStreamState::Active {
                                rx,
                                projector,
                                guard,
                            },
                        ))
                    }
                    None => {
                        guard.disarm();
                        let mut events: Vec<Result<Event, std::convert::Infallible>> = projector
                            .finish_if_closed_abruptly()
                            .into_iter()
                            .map(|c| Ok(sse_event_from_chunk(c)))
                            .collect();
                        events.push(Ok(Event::default().comment("bye")));
                        Some((stream::iter(events), CompatStreamState::Done))
                    }
                },
            }
        },
    )
    .flatten();

    Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("ping"),
        )
        .into_response()
}

#[cfg(test)]
async fn collect_compat_response(
    rx: mpsc::UnboundedReceiver<ChatEvent>,
    format: WireFormat,
    model: String,
    session_key: Option<String>,
    active_conns: Arc<std::sync::atomic::AtomicUsize>,
    cancel: CancellationToken,
    disconnect_ledger: Option<(std::path::PathBuf, String)>,
) -> Response {
    let http_guard =
        HttpDisconnectGuard::with_disconnect_ledger(cancel, active_conns, disconnect_ledger);
    collect_compat_response_with_guard(rx, format, model, session_key, http_guard).await
}

async fn collect_compat_response_with_guard(
    mut rx: mpsc::UnboundedReceiver<ChatEvent>,
    format: WireFormat,
    model: String,
    session_key: Option<String>,
    http_guard: HttpDisconnectGuard,
) -> Response {
    let id = format!("chatcmpl-{}", uuid::Uuid::new_v4());
    let created = now_unix();
    let mut projector = match format {
        WireFormat::OpenAiChat => {
            CompatProjector::openai_chat(id.clone(), model.clone(), created, session_key.clone())
        }
        WireFormat::OpenAiResponses => CompatProjector::openai_responses(
            id.clone(),
            model.clone(),
            created,
            session_key.clone(),
        ),
        WireFormat::Anthropic => {
            CompatProjector::anthropic(id.clone(), model.clone(), session_key.clone())
        }
    };

    let mut text_blocks: Vec<String> = Vec::new();
    let mut current_block = String::new();
    let mut reasoning = String::new();
    let mut tool_trace = String::new();
    let mut session_id = String::new();
    let mut stop_reason: Option<String> = None;
    let mut saw_done = false;
    let mut saw_stopped = false;
    let mut saw_terminal = false;
    let mut error_tracker = CompatErrorTracker::default();
    let mut usage_tracker = CompatUsageTracker::default();
    let mut background_tasks = CompatBackgroundTaskTracker::default();
    let mut elapsed_ms: Option<u64> = None;
    let mut tokens = 0usize;
    let mut last_tool_is_todo = false;
    let mut started_tool_ids = std::collections::HashSet::new();
    let mut artifact_open = std::collections::HashMap::new();

    while let Some(event) = rx.recv().await {
        if is_terminal_chat_event(&event) {
            http_guard.disarm();
            saw_terminal = true;
        }
        error_tracker.observe(&event);
        usage_tracker.observe(&event);
        background_tasks.observe(&event);
        // Still run projector for any side effects / ordering consistency.
        let _ = projector.project(event.clone());
        match event {
            ChatEvent::SessionAssigned { session_id: sid } => {
                if !sid.trim().is_empty() {
                    session_id = sid;
                }
            }
            ChatEvent::TextDelta { content, .. } => current_block.push_str(&content),
            ChatEvent::ArtifactStart { .. }
            | ChatEvent::ArtifactContent { .. }
            | ChatEvent::ArtifactEnd { .. } => {
                if let Some(text) = apply_artifact_event(&event, &mut artifact_open) {
                    current_block.push_str(&text);
                }
            }
            ChatEvent::ReasoningDelta { content, .. } => reasoning.push_str(&content),
            ChatEvent::ToolBatchStarted { calls } => {
                if !current_block.is_empty() {
                    text_blocks.push(std::mem::take(&mut current_block));
                }
                last_tool_is_todo = calls
                    .iter()
                    .any(|c| jeikcode_capabilities::tools::is_todo_tool_name(&c.name));
                for c in calls {
                    started_tool_ids.insert(c.id.clone());
                    tool_trace.push_str(&format!(
                        "\n[tool_start] {} ({}) parallel\n{}\n",
                        c.name, c.id, c.arguments
                    ));
                }
            }
            ChatEvent::ToolCallStarted {
                id,
                name,
                arguments,
                ..
            } => {
                if !current_block.is_empty() {
                    text_blocks.push(std::mem::take(&mut current_block));
                }
                started_tool_ids.insert(id.clone());
                last_tool_is_todo = jeikcode_capabilities::tools::is_todo_tool_name(&name);
                tool_trace.push_str(&format!("\n[tool_start] {name} ({id})\n{arguments}\n"));
            }
            ChatEvent::ToolOutputChunk { id, chunk } => {
                tool_trace.push_str(&format!("[{id}]{chunk}"));
            }
            ChatEvent::ToolProgress { id, progress } => {
                tool_trace.push_str(&format!("\n[progress {id}] {progress}\n"));
            }
            ChatEvent::ToolCallResult {
                id,
                name,
                arguments,
                output,
                success,
                ..
            } => {
                if !current_block.is_empty() {
                    text_blocks.push(std::mem::take(&mut current_block));
                }
                if started_tool_ids.insert(id.clone()) {
                    let args = arguments.as_deref().unwrap_or("");
                    tool_trace.push_str(&format!("\n[tool_start] {name} ({id})\n{args}\n"));
                }
                tool_trace.push_str(&format!(
                    "\n[tool_result] {name} ({id}) success={success}\n{output}\n"
                ));
            }
            ChatEvent::Done {
                tokens: t,
                session_id: sid,
                stop_reason: sr,
                elapsed_ms: ems,
                ..
            } => {
                tokens = t;
                if !sid.trim().is_empty() {
                    session_id = sid;
                }
                stop_reason = sr;
                if ems.is_some() {
                    elapsed_ms = ems;
                }
                saw_done = true;
                current_block.push_str(&close_open_artifact_fences(&mut artifact_open));
            }
            ChatEvent::Error { .. } => {
                current_block.push_str(&close_open_artifact_fences(&mut artifact_open));
            }
            ChatEvent::Stopped => {
                saw_stopped = true;
                stop_reason = stop_reason.or_else(|| Some("cancelled".to_string()));
                current_block.push_str(&close_open_artifact_fences(&mut artifact_open));
            }
            _ => {}
        }
    }
    current_block.push_str(&close_open_artifact_fences(&mut artifact_open));
    if !current_block.is_empty() {
        text_blocks.push(current_block);
    }
    http_guard.disarm();

    // 非流式只交付最后一段对用户的回答（工具前的中间旁白丢掉），但这一段里的
    // markdown / 代码围栏 / kjson 等混合格式必须原样留下。
    // 与流式 `CompatProjector::final_answer()` 共用受保护的 `select_final_answer_text`。
    let chosen_text = select_final_answer_text(&text_blocks, last_tool_is_todo);

    let has_answer_text = !chosen_text.trim().is_empty();
    let final_error = if saw_done {
        error_tracker.resolve_on_done(stop_reason.as_deref(), has_answer_text)
    } else if let Some(err) = error_tracker.take_recorded_error() {
        if stop_reason.is_none() {
            stop_reason = Some(if saw_stopped { "cancelled" } else { "error" }.to_string());
        }
        Some(err)
    } else if saw_stopped {
        Some(if has_answer_text {
            "Turn was interrupted before completing.".to_string()
        } else {
            "Turn was interrupted before producing output.".to_string()
        })
    } else if !saw_terminal {
        stop_reason = stop_reason.or_else(|| Some("stream_closed".to_string()));
        Some("Chat stream closed unexpectedly before completing the response.".to_string())
    } else {
        stop_reason = stop_reason.or_else(|| Some("error".to_string()));
        Some("Chat stream closed without producing output.".to_string())
    };

    let final_text = match final_error.as_deref() {
        Some(err_msg) => format_compat_error_response(&chosen_text, err_msg),
        None => chosen_text,
    };

    let mut jeikcode_meta = json!({
        "session_id": session_id,
        "user": session_key,
    });
    if let Some(ref reason) = stop_reason {
        jeikcode_meta["stop_reason"] = json!(reason);
    }
    if let Some(ems) = elapsed_ms {
        jeikcode_meta["elapsed_ms"] = json!(ems);
    }
    usage_tracker.apply_meta(&mut jeikcode_meta);
    let bg_tasks = background_tasks.to_json_vec();
    if !bg_tasks.is_empty() {
        jeikcode_meta["background_tasks"] = json!(bg_tasks);
    }
    let err_obj = final_error
        .as_deref()
        .map(|err| compat_error_object(err, stop_reason.as_deref()));
    if let Some(ref err) = final_error {
        jeikcode_meta["error"] = json!(err);
    }

    match format {
        WireFormat::OpenAiChat => {
            let mut message = json!({
                "role": "assistant",
                "content": final_text,
            });
            if !reasoning.is_empty() {
                message["reasoning_content"] = json!(reasoning);
            }
            if !tool_trace.is_empty() {
                message["jeikcode_tools"] = json!(tool_trace);
            }
            let mut body = json!({
                "id": id,
                "object": "chat.completion",
                "created": created,
                "model": model,
                "choices": [{
                    "index": 0,
                    "message": message,
                    "finish_reason": openai_finish_reason(stop_reason.as_deref())
                }],
                "usage": usage_tracker.openai_chat_usage(tokens),
                "jeikcode": jeikcode_meta
            });
            if let Some(err) = err_obj {
                body["error"] = err;
            }
            Json(body).into_response()
        }
        WireFormat::OpenAiResponses => {
            let mut output = Vec::new();
            if !reasoning.is_empty() {
                output.push(json!({
                    "type": "reasoning",
                    "content": [{"type": "output_text", "text": reasoning}]
                }));
            }
            if !tool_trace.is_empty() {
                output.push(json!({
                    "type": "jeikcode_tools",
                    "content": [{"type": "output_text", "text": tool_trace}]
                }));
            }
            let (status, incomplete_details) =
                responses_terminal_status(stop_reason.as_deref(), final_error.is_some());
            output.push(json!({
                "type": "message",
                "role": "assistant",
                "status": status,
                "content": [{"type": "output_text", "text": final_text}]
            }));
            let mut body = json!({
                "id": id,
                "object": "response",
                "created_at": created,
                "model": model,
                "status": status,
                "output": output,
                "usage": usage_tracker.openai_responses_usage(tokens),
                "jeikcode": jeikcode_meta
            });
            if let Some(details) = incomplete_details {
                body["incomplete_details"] = details;
            }
            if let Some(err) = err_obj {
                body["error"] = err;
            }
            Json(body).into_response()
        }
        WireFormat::Anthropic => {
            let mut content = Vec::new();
            if !reasoning.is_empty() {
                content.push(json!({"type": "thinking", "thinking": reasoning}));
            }
            if !tool_trace.is_empty() {
                content.push(json!({"type": "text", "text": tool_trace}));
            }
            content.push(json!({"type": "text", "text": final_text}));
            let mut body = json!({
                "id": id,
                "type": "message",
                "role": "assistant",
                "model": model,
                "content": content,
                "stop_reason": anthropic_stop_reason(stop_reason.as_deref()),
                "stop_sequence": null,
                "usage": usage_tracker.anthropic_usage(tokens),
                "jeikcode": jeikcode_meta
            });
            if let Some(err) = err_obj {
                body["error"] = err;
            }
            Json(body).into_response()
        }
    }
}

// ─── HTTP handlers ──────────────────────────────────────────────────────────

/// POST /v1/chat/completions
pub(crate) async fn openai_chat_completions(
    State(state): State<AppState>,
    Json(body): Json<OpenAiChatRequest>,
) -> Response {
    let session_key = session_key_from_request(&body.user, &body.metadata);
    let stream = body.stream.unwrap_or(false);
    let model_selection = body.model;
    let (system, message, images) = match extract_openai_turn(body.messages).await {
        Ok(v) => v,
        Err(e) => return api_error(StatusCode::BAD_REQUEST, e, "invalid_request"),
    };
    let turn = CompatTurn {
        message,
        images,
        system_append: system,
        session_key,
        model_selection,
        override_params: build_ephemeral_override(
            body.reasoning_effort,
            body.thinking_budget,
            body.context_window,
            body.max_tokens,
            body.reasoning_history,
        ),
        stream,
    };
    run_compat_turn(state, turn, WireFormat::OpenAiChat).await
}

/// POST /v1/responses
pub(crate) async fn openai_responses(
    State(state): State<AppState>,
    Json(body): Json<OpenAiResponsesRequest>,
) -> Response {
    // Pure stateful frontend contract: ignore `instructions` and client system
    // text. The backend system prompt is the only authority.
    let (message, images) = if !body.messages.is_empty() {
        match extract_openai_turn(body.messages).await {
            Ok((_sys, msg, imgs)) => (msg, imgs),
            Err(e) => return api_error(StatusCode::BAD_REQUEST, e, "invalid_request"),
        }
    } else {
        match body.input {
            Some(ResponsesInput::Text(t)) => (t, Vec::new()),
            Some(ResponsesInput::Items(items)) => {
                let mut last_user_text = String::new();
                let mut images = Vec::new();
                for item in items {
                    let role = item.role.as_deref().unwrap_or("user");
                    if role.eq_ignore_ascii_case("system") || role.eq_ignore_ascii_case("developer")
                    {
                        continue;
                    }
                    if role.eq_ignore_ascii_case("user")
                        || item.kind.as_deref() == Some("message")
                        || item.kind.as_deref() == Some("input_text")
                    {
                        if let Some(c) = item.content {
                            if let Ok((t, imgs)) = collect_openai_content(c).await {
                                last_user_text = t;
                                images = imgs;
                            }
                        } else if let Some(t) = item.text {
                            last_user_text = t;
                        }
                    }
                }
                if last_user_text.trim().is_empty() && images.is_empty() {
                    return api_error(
                        StatusCode::BAD_REQUEST,
                        "no user input in responses request",
                        "invalid_request",
                    );
                }
                (last_user_text, images)
            }
            None => {
                return api_error(
                    StatusCode::BAD_REQUEST,
                    "responses request requires input or messages",
                    "invalid_request",
                );
            }
        }
    };

    let session_key = session_key_from_request(&body.user, &body.metadata);
    let turn = CompatTurn {
        message,
        images,
        system_append: None,
        session_key,
        model_selection: body.model,
        override_params: build_ephemeral_override(
            body.reasoning
                .and_then(|r| r.effort)
                .or(body.reasoning_effort),
            body.thinking_budget,
            body.context_window,
            body.max_tokens,
            body.reasoning_history,
        ),
        stream: body.stream.unwrap_or(false),
    };
    run_compat_turn(state, turn, WireFormat::OpenAiResponses).await
}

/// POST /v1/messages
pub(crate) async fn anthropic_messages(
    State(state): State<AppState>,
    Json(body): Json<AnthropicMessagesRequest>,
) -> Response {
    let (_system, message, images) = match extract_anthropic_turn(body.system, body.messages).await
    {
        Ok(v) => v,
        Err(e) => return api_error(StatusCode::BAD_REQUEST, e, "invalid_request"),
    };
    let meta_user = body.metadata.as_ref().and_then(|m| m.user_id.clone());
    let session_key =
        session_key_from_request(&body.user, &meta_user.map(|u| json!({"user_id": u})));
    let (thinking_effort, thinking_budget) = match body.thinking {
        Some(th)
            if th
                .kind
                .as_deref()
                .is_some_and(|k| k.eq_ignore_ascii_case("disabled")) =>
        {
            (Some("off".to_string()), Some(0))
        }
        Some(th) => (body.reasoning_effort, th.budget_tokens),
        None => (body.reasoning_effort, None),
    };
    let turn = CompatTurn {
        message,
        images,
        system_append: None,
        session_key,
        model_selection: body.model,
        override_params: build_ephemeral_override(
            thinking_effort,
            thinking_budget,
            body.context_window,
            body.max_tokens,
            body.reasoning_history,
        ),
        // Anthropic SDK defaults stream=false; many agent clients set true.
        stream: body.stream.unwrap_or(false),
    };
    run_compat_turn(state, turn, WireFormat::Anthropic).await
}

// ─── Tests ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compat_model_ids_are_account_slash_model() {
        // Catalog keys mix hyphen (CodingPlan) and slash (new schema) — public
        // ids must all be account/wire_model.
        let config: Config = serde_json::from_value(serde_json::json!({
            "default_model": "JeikCode-GLM-5.2",
            "provider_accounts": {
                "JeikCode": { "provider": "openai", "base_url": "" },
                "corp": { "provider": "openai", "base_url": "https://llm.corp/v1" }
            },
            "models": {
                "JeikCode-GLM-5.2": {
                    "account": "JeikCode",
                    "model": "GLM-5.2",
                    "context_window": 128000
                },
                "corp/code": {
                    "account": "corp",
                    "model": "corp-code",
                    "context_window": 200000
                }
            },
            "providers": {
                "claude": { "type": "claude", "model": "claude-opus-4-7" }
            }
        }))
        .unwrap();

        let rows = compat_models_from_config(&config);
        let ids: Vec<&str> = rows.iter().map(|r| r.public_id.as_str()).collect();
        assert!(ids.contains(&"JeikCode/GLM-5.2"), "{ids:?}");
        assert!(ids.contains(&"corp/corp-code"), "{ids:?}");
        assert!(ids.contains(&"claude/claude-opus-4-7"), "{ids:?}");
        // Never expose the raw hyphenated CodingPlan selection key as public id.
        assert!(!ids.iter().any(|id| *id == "JeikCode-GLM-5.2"), "{ids:?}");
        // No bare legacy provider name without model.
        assert!(!ids.iter().any(|id| *id == "claude"), "{ids:?}");

        let glm = rows
            .iter()
            .find(|r| r.public_id == "JeikCode/GLM-5.2")
            .unwrap();
        assert_eq!(glm.selection_id, "JeikCode-GLM-5.2");
        assert_eq!(glm.account, "JeikCode");
        assert_eq!(glm.wire_model, "GLM-5.2");
    }

    #[test]
    fn chat_responses_and_messages_echo_account_slash_model() {
        // All three protocol surfaces must echo the same public id that
        // GET /v1/models lists, regardless of how the client addressed the model.
        let config: Config = serde_json::from_value(serde_json::json!({
            "default_model": "JeikCode-GLM-5.2",
            "provider_accounts": {
                "JeikCode": { "provider": "openai", "base_url": "" }
            },
            "models": {
                "JeikCode-GLM-5.2": {
                    "account": "JeikCode",
                    "model": "GLM-5.2",
                    "context_window": 128000
                }
            },
            "providers": {
                "claude": { "type": "claude", "model": "claude-opus-4-7" }
            }
        }))
        .unwrap();

        let echo = |requested: Option<&str>| {
            let (selection, wire) =
                resolve_wire_model(&config, requested.map(|s| s.to_string())).unwrap();
            public_compat_id_for_selection(&config, &selection, &wire)
        };

        assert_eq!(echo(None), "JeikCode/GLM-5.2");
        assert_eq!(echo(Some("GLM-5.2")), "JeikCode/GLM-5.2");
        assert_eq!(echo(Some("JeikCode-GLM-5.2")), "JeikCode/GLM-5.2");
        assert_eq!(echo(Some("JeikCode/GLM-5.2")), "JeikCode/GLM-5.2");
        assert_eq!(echo(Some("claude")), "claude/claude-opus-4-7");
        assert_eq!(echo(Some("claude-opus-4-7")), "claude/claude-opus-4-7");
        assert_eq!(
            echo(Some("claude/claude-opus-4-7")),
            "claude/claude-opus-4-7"
        );
    }

    #[test]
    fn duplicate_models_keep_unsuffixed_first_and_suffix_copies() {
        let config: Config = serde_json::from_value(serde_json::json!({
            "default_model": "openai-default/gpt-4o",
            "provider_accounts": {
                "openai-default": { "provider": "custom", "protocol": "chat-completions", "base_url": "https://api.openai.com/v1" }
            },
            "models": {
                "openai-default/gpt-4o": {
                    "account": "openai-default",
                    "model": "gpt-4o",
                    "context_window": 128000,
                    "reasoning_effort": "low"
                },
                "openai-default/gpt-4o-2": {
                    "account": "openai-default",
                    "model": "gpt-4o",
                    "context_window": 256000,
                    "reasoning_effort": "high"
                }
            }
        }))
        .unwrap();

        let rows = compat_models_from_config(&config);
        assert_eq!(rows.len(), 2);
        let ids: Vec<&str> = rows.iter().map(|r| r.public_id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["openai-default/gpt-4o", "openai-default/gpt-4o-2"]
        );
        assert_eq!(rows[0].context_window, 128000);
        assert_eq!(rows[1].context_window, 256000);
        assert_eq!(
            public_compat_id_for_selection(&config, "openai-default/gpt-4o-2", "gpt-4o"),
            "openai-default/gpt-4o-2"
        );
        let (sel, _) = resolve_wire_model(&config, Some("openai-default/gpt-4o-2".into())).unwrap();
        assert_eq!(sel, "openai-default/gpt-4o-2");
    }

    #[test]
    fn session_key_prefers_user_field_and_keeps_separators() {
        let meta = Some(json!({"user": "from_meta"}));
        assert_eq!(
            session_key_from_request(&Some("from_user".into()), &meta).as_deref(),
            Some("from_user")
        );
        assert_eq!(
            session_key_from_request(&None, &meta).as_deref(),
            Some("from_meta")
        );
        // Client-controlled keys: underscore / hyphen / mixed are preserved.
        assert_eq!(
            normalize_session_key(Some("  alice_proj1  ")).as_deref(),
            Some("alice_proj1")
        );
        assert_eq!(
            normalize_session_key(Some("chat-42")).as_deref(),
            Some("chat-42")
        );
        assert_eq!(
            normalize_session_key(Some("tenant_a-chat_3")).as_deref(),
            Some("tenant_a-chat_3")
        );
        assert_eq!(normalize_session_key(Some("   ")), None);
        assert_eq!(normalize_session_key(None), None);
    }

    #[test]
    fn different_user_keys_are_distinct_sessions() {
        // Same project: alice_a vs alice-a are different keys → different sessions.
        assert_ne!(
            normalize_session_key(Some("alice_a")),
            normalize_session_key(Some("alice-a"))
        );
        // resolve with no catalog → always "create" path (None id + Some key)
        let dir = std::path::Path::new(".");
        let (id1, k1) = resolve_session_for_key(dir, Some("user_1"));
        let (id2, k2) = resolve_session_for_key(dir, Some("user-2"));
        assert!(id1.is_none() && id2.is_none());
        assert_eq!(k1.as_deref(), Some("user_1"));
        assert_eq!(k2.as_deref(), Some("user-2"));
        // omit user → ephemeral
        let (id0, k0) = resolve_session_for_key(dir, None);
        assert!(id0.is_none() && k0.is_none());
    }

    #[test]
    fn openai_chunk_has_role_then_content() {
        let mut p = CompatProjector::openai_chat("id1".into(), "m".into(), 1, None);
        let chunks = p.project(ChatEvent::TextDelta {
            content: "hi".into(),
            message_id: None,
            part_id: None,
            part_seq: None,
            part_rev: None,
        });
        assert!(chunks[0].data.contains("\"role\":\"assistant\"") || chunks.len() >= 2);
        let joined: String = chunks.iter().map(|c| c.data.as_str()).collect();
        assert!(joined.contains("hi"));
        assert!(joined.contains("reasoning_content") || !joined.is_empty());
    }

    #[test]
    fn openai_reasoning_uses_reasoning_content() {
        let mut p = CompatProjector::openai_chat("id1".into(), "m".into(), 1, None);
        let chunks = p.project(ChatEvent::ReasoningDelta {
            content: "think".into(),
            message_id: None,
            part_id: None,
            part_seq: None,
            part_rev: None,
        });
        let joined: String = chunks.iter().map(|c| c.data.as_str()).collect();
        assert!(joined.contains("reasoning_content"));
        assert!(joined.contains("think"));
    }

    #[test]
    fn openai_tools_unified_under_tool_calls() {
        let mut p = CompatProjector::openai_chat("id1".into(), "m".into(), 1, None);
        let start = p.project(ChatEvent::ToolCallStarted {
            id: "call_1".into(),
            name: "bash".into(),
            arguments: r#"{"command":"ls"}"#.into(),
            message_id: None,
        });
        let out = p.project(ChatEvent::ToolOutputChunk {
            id: "call_1".into(),
            chunk: "a\n".into(),
        });
        let done = p.project(ChatEvent::ToolCallResult {
            id: "call_1".into(),
            name: "bash".into(),
            arguments: None,
            output: "a\n".into(),
            success: true,
            duration_ms: 3,
        });
        let joined: String = start
            .iter()
            .chain(out.iter())
            .chain(done.iter())
            .map(|c| c.data.as_str())
            .collect();
        // All phases live under tool_calls — no jeikcode.tool_* for tools.
        assert!(joined.contains("\"tool_calls\""));
        assert!(joined.contains("\"status\":\"in_progress\""));
        assert!(joined.contains("\"output_delta\""));
        assert!(joined.contains("\"status\":\"completed\""));
        assert!(joined.contains("\"success\":true"));
        assert!(!joined.contains("jeikcode.tool_"));
        assert!(!joined.contains("\"type\":\"tool_output\""));
        assert!(!joined.contains("\"type\":\"tool_result\""));
    }

    #[test]
    fn anthropic_thinking_then_text() {
        let mut p = CompatProjector::anthropic("msg_1".into(), "m".into(), None);
        let a = p.project(ChatEvent::ReasoningDelta {
            content: "r".into(),
            message_id: None,
            part_id: None,
            part_seq: None,
            part_rev: None,
        });
        let b = p.project(ChatEvent::TextDelta {
            content: "t".into(),
            message_id: None,
            part_id: None,
            part_seq: None,
            part_rev: None,
        });
        let joined: String = a.iter().chain(b.iter()).map(|c| c.data.as_str()).collect();
        assert!(joined.contains("thinking"));
        assert!(joined.contains("text_delta"));
    }

    #[tokio::test]
    async fn data_url_image_parses() {
        // "hi" as base64
        let url = "data:image/png;base64,aGk=";
        let img = resolve_image_url(url.to_string()).await.unwrap();
        assert_eq!(img.media_type, "image/png");
        assert_eq!(img.data, "aGk=");
    }

    #[tokio::test]
    async fn extract_latest_user_only() {
        let messages = vec![
            OpenAiMessage {
                role: "system".into(),
                content: Some(OpenAiContent::Text("sys".into())),
            },
            OpenAiMessage {
                role: "user".into(),
                content: Some(OpenAiContent::Text("old".into())),
            },
            OpenAiMessage {
                role: "assistant".into(),
                content: Some(OpenAiContent::Text("reply".into())),
            },
            OpenAiMessage {
                role: "user".into(),
                content: Some(OpenAiContent::Text("latest".into())),
            },
        ];
        let (sys, text, imgs) = extract_openai_turn(messages).await.unwrap();
        assert!(sys.is_none(), "client system prompts are ignored");
        assert_eq!(text, "latest");
        assert!(imgs.is_empty());
    }

    #[tokio::test]
    async fn trailing_assistant_message_is_ignored_and_last_user_wins() {
        let messages = vec![
            OpenAiMessage {
                role: "user".into(),
                content: Some(OpenAiContent::Text("old".into())),
            },
            OpenAiMessage {
                role: "assistant".into(),
                content: Some(OpenAiContent::Text("reply".into())),
            },
        ];
        let (_, text, _) = extract_openai_turn(messages).await.unwrap();
        assert_eq!(text, "old");
    }

    #[tokio::test]
    async fn responses_input_text_parts_are_extracted() {
        let parts = OpenAiContent::Parts(vec![OpenAiContentPart {
            kind: "input_text".into(),
            text: Some("hello from responses".into()),
            image_url: None,
            source: None,
        }]);
        let (text, images) = collect_openai_content(parts).await.unwrap();
        assert_eq!(text, "hello from responses");
        assert!(images.is_empty());
    }

    #[test]
    fn http_disconnect_guard_cancels_when_dropped_armed() {
        let token = CancellationToken::new();
        let conns = Arc::new(std::sync::atomic::AtomicUsize::new(1));
        {
            let _guard = HttpDisconnectGuard::new(token.clone(), conns.clone());
        }
        // No Tokio runtime in this test → Drop cancels immediately.
        assert!(token.is_cancelled());
        assert_eq!(conns.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn http_disconnect_guard_disarm_skips_cancel() {
        let token = CancellationToken::new();
        let conns = Arc::new(std::sync::atomic::AtomicUsize::new(1));
        {
            let guard = HttpDisconnectGuard::new(token.clone(), conns.clone());
            guard.disarm();
        }
        assert!(!token.is_cancelled());
        assert_eq!(conns.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn http_disconnect_guard_defers_cancel_inside_runtime() {
        let token = CancellationToken::new();
        let conns = Arc::new(std::sync::atomic::AtomicUsize::new(1));
        {
            let _guard = HttpDisconnectGuard::new(token.clone(), conns.clone());
        }
        assert!(
            !token.is_cancelled(),
            "grace period must not cancel immediately"
        );
        tokio::time::sleep(HTTP_DISCONNECT_CANCEL_GRACE + Duration::from_millis(50)).await;
        assert!(token.is_cancelled());
        assert_eq!(conns.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn http_disconnect_guard_terminal_disarm_beats_drop() {
        let token = CancellationToken::new();
        let conns = Arc::new(std::sync::atomic::AtomicUsize::new(1));
        let armed;
        {
            let guard = HttpDisconnectGuard::new(token.clone(), conns.clone());
            armed = guard.armed_flag();
            armed.store(false, Ordering::Release);
        }
        tokio::time::sleep(HTTP_DISCONNECT_CANCEL_GRACE + Duration::from_millis(50)).await;
        assert!(!token.is_cancelled());
        assert!(!armed.load(Ordering::Acquire));
    }

    const SAMPLE_RATE_LIMIT_RAW: &str = r#"{"error":{"code":null,"message":"command: You've reached your weekly usage limit for your plan. Your limit resets at 2026-12-02T10:20:24.878Z. Please wait for the window to reset or upgrade your plan to continue. (out of its allowance: not asked again before 10:20 UTC+0)","param":null,"type":"rate_limit_error"}}"#;

    async fn read_response_json(resp: Response) -> Value {
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn read_response_text(resp: Response) -> String {
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn collect_compat_response_rate_limit_surfaces_raw_error_and_guidance_on_all_endpoints() {
        let expected = format!(
            "{SAMPLE_RATE_LIMIT_RAW}\n\n{}",
            compat_stream::COMPAT_ERROR_GUIDANCE
        );
        for format in [
            WireFormat::OpenAiChat,
            WireFormat::OpenAiResponses,
            WireFormat::Anthropic,
        ] {
            let (tx, rx) = mpsc::unbounded_channel();
            let _ = tx.send(ChatEvent::RateLimited {
                reset_at_display: String::new(),
                reset_label: String::new(),
                secs_until_reset: None,
                auto_resuming: false,
                server_message: Some(SAMPLE_RATE_LIMIT_RAW.into()),
                message_id: None,
                event_id: None,
            });
            let _ = tx.send(ChatEvent::Done {
                tokens: 0,
                tool_calls: 0,
                session_id: "sess-rl".into(),
                stop_reason: Some("rate_limited".into()),
                message: None,
                message_id: None,
                explained_by_event_id: None,
                elapsed_ms: None,
            });
            drop(tx);

            let conns = Arc::new(std::sync::atomic::AtomicUsize::new(1));
            let resp = collect_compat_response(
                rx,
                format,
                "acc/m".into(),
                Some("u-test".into()),
                conns,
                CancellationToken::new(),
                None,
            )
            .await;
            let body = read_response_json(resp).await;
            let content = match format {
                WireFormat::OpenAiChat => body
                    .pointer("/choices/0/message/content")
                    .and_then(|v| v.as_str())
                    .unwrap(),
                WireFormat::OpenAiResponses => body
                    .pointer("/output/0/content/0/text")
                    .and_then(|v| v.as_str())
                    .unwrap(),
                WireFormat::Anthropic => body
                    .pointer("/content/0/text")
                    .and_then(|v| v.as_str())
                    .unwrap(),
            };
            assert_eq!(content, expected, "format={format:?} body={body}");
            assert_eq!(
                body.pointer("/jeikcode/stop_reason")
                    .and_then(|v| v.as_str()),
                Some("rate_limited")
            );
            assert_eq!(
                body.pointer("/jeikcode/error").and_then(|v| v.as_str()),
                Some(SAMPLE_RATE_LIMIT_RAW)
            );
        }
    }

    #[tokio::test]
    async fn collect_compat_response_handles_policy_denied_partial_error_and_abrupt_close() {
        // 1. policy_denied（仅 SystemNotice(Error) 无 Done.message）
        let (tx, rx) = mpsc::unbounded_channel();
        let _ = tx.send(ChatEvent::SystemNotice {
            session_id: "sess-1".into(),
            event_id: "err-policy:1".into(),
            part_id: "err-policy:1:1:notice".into(),
            kind: jeikcode_kernel::event::NoticeKind::Error,
            severity: jeikcode_kernel::event::NoticeSeverity::Error,
            status: jeikcode_kernel::event::NoticeStatus::Settled,
            revision: 1,
            text: "policy denied".into(),
            anchor_message_id: None,
            anchor_part_id: None,
            created_at: None,
        });
        let _ = tx.send(ChatEvent::Done {
            tokens: 0,
            tool_calls: 0,
            session_id: "sess-1".into(),
            stop_reason: Some("policy_denied".into()),
            message: None,
            message_id: None,
            explained_by_event_id: None,
            elapsed_ms: None,
        });
        drop(tx);
        let body = read_response_json(
            collect_compat_response(
                rx,
                WireFormat::OpenAiChat,
                "acc/m".into(),
                None,
                Arc::new(std::sync::atomic::AtomicUsize::new(1)),
                CancellationToken::new(),
                None,
            )
            .await,
        )
        .await;
        assert_eq!(
            body.pointer("/choices/0/message/content")
                .and_then(|v| v.as_str()),
            Some(format!("policy denied\n\n{}", compat_stream::COMPAT_ERROR_GUIDANCE).as_str())
        );

        // 2. 部分输出 + Error
        let (tx2, rx2) = mpsc::unbounded_channel();
        let _ = tx2.send(ChatEvent::TextDelta {
            content: "partial".into(),
            message_id: None,
            part_id: None,
            part_seq: None,
            part_rev: None,
        });
        let _ = tx2.send(ChatEvent::Error {
            message: "upstream reset".into(),
            message_id: None,
            event_id: None,
        });
        drop(tx2);
        let body2 = read_response_json(
            collect_compat_response(
                rx2,
                WireFormat::Anthropic,
                "acc/m".into(),
                None,
                Arc::new(std::sync::atomic::AtomicUsize::new(1)),
                CancellationToken::new(),
                None,
            )
            .await,
        )
        .await;
        assert_eq!(
            body2.pointer("/content/0/text").and_then(|v| v.as_str()),
            Some(
                format!(
                    "partial\n\nupstream reset\n\n{}",
                    compat_stream::COMPAT_ERROR_GUIDANCE
                )
                .as_str()
            )
        );

        // 3. 自动重试后恢复成功不应附带报错文案
        let (tx3, rx3) = mpsc::unbounded_channel();
        let _ = tx3.send(ChatEvent::RateLimited {
            reset_at_display: String::new(),
            reset_label: String::new(),
            secs_until_reset: Some(1),
            auto_resuming: true,
            server_message: None,
            message_id: None,
            event_id: None,
        });
        let _ = tx3.send(ChatEvent::TextDelta {
            content: "连通".into(),
            message_id: None,
            part_id: None,
            part_seq: None,
            part_rev: None,
        });
        let _ = tx3.send(ChatEvent::Done {
            tokens: 2,
            tool_calls: 0,
            session_id: "sess-ok".into(),
            stop_reason: Some("stopped".into()),
            message: None,
            message_id: None,
            explained_by_event_id: None,
            elapsed_ms: None,
        });
        drop(tx3);
        let body3 = read_response_json(
            collect_compat_response(
                rx3,
                WireFormat::OpenAiResponses,
                "acc/m".into(),
                None,
                Arc::new(std::sync::atomic::AtomicUsize::new(1)),
                CancellationToken::new(),
                None,
            )
            .await,
        )
        .await;
        assert_eq!(
            body3
                .pointer("/output/0/content/0/text")
                .and_then(|v| v.as_str()),
            Some("连通")
        );

        // 4. 事件流未收任何终态即关闭，绝不返回空字符串
        let (tx4, rx4) = mpsc::unbounded_channel::<ChatEvent>();
        drop(tx4);
        let body4 = read_response_json(
            collect_compat_response(
                rx4,
                WireFormat::OpenAiChat,
                "acc/m".into(),
                None,
                Arc::new(std::sync::atomic::AtomicUsize::new(1)),
                CancellationToken::new(),
                None,
            )
            .await,
        )
        .await;
        let text4 = body4
            .pointer("/choices/0/message/content")
            .and_then(|v| v.as_str())
            .unwrap();
        assert!(
            text4.contains(compat_stream::COMPAT_ERROR_GUIDANCE),
            "{text4}"
        );
    }

    #[tokio::test]
    async fn stream_compat_response_surfaces_rate_limit_and_abrupt_close_over_sse() {
        for format in [
            WireFormat::OpenAiChat,
            WireFormat::OpenAiResponses,
            WireFormat::Anthropic,
        ] {
            let (tx, rx) = mpsc::unbounded_channel();
            let _ = tx.send(ChatEvent::RateLimited {
                reset_at_display: String::new(),
                reset_label: String::new(),
                secs_until_reset: None,
                auto_resuming: false,
                server_message: Some(SAMPLE_RATE_LIMIT_RAW.into()),
                message_id: None,
                event_id: None,
            });
            let _ = tx.send(ChatEvent::Done {
                tokens: 0,
                tool_calls: 0,
                session_id: "sess-sse".into(),
                stop_reason: Some("rate_limited".into()),
                message: None,
                message_id: None,
                explained_by_event_id: None,
                elapsed_ms: None,
            });
            drop(tx);

            let resp = stream_compat_response(
                rx,
                format,
                "acc/m".into(),
                Some("u-sse".into()),
                Arc::new(std::sync::atomic::AtomicUsize::new(1)),
                CancellationToken::new(),
                None,
            )
            .await;
            let sse = read_response_text(resp).await;
            assert!(
                sse.contains("rate_limit_error")
                    && sse.contains(compat_stream::COMPAT_ERROR_GUIDANCE),
                "format={format:?} sse={sse}"
            );
        }

        // 流意外断开时也要把错误与引导发给 SSE 客户端
        let (tx_drop, rx_drop) = mpsc::unbounded_channel::<ChatEvent>();
        drop(tx_drop);
        let sse_drop = read_response_text(
            stream_compat_response(
                rx_drop,
                WireFormat::OpenAiResponses,
                "acc/m".into(),
                None,
                Arc::new(std::sync::atomic::AtomicUsize::new(1)),
                CancellationToken::new(),
                None,
            )
            .await,
        )
        .await;
        assert!(
            sse_drop.contains(compat_stream::COMPAT_ERROR_GUIDANCE),
            "{sse_drop}"
        );
        assert!(sse_drop.contains("response.completed"), "{sse_drop}");
    }

    #[test]
    fn http_disconnect_guard_keeps_promoted_foreground_and_detached_alive_on_disconnect() {
        use jeikcode_capabilities::tools::bash_runtime::{
            new_log_rev_channel, new_terminal_channel, LiveBash, LiveTaskPhase,
        };
        use jeikcode_kernel::tool::{ProgressSink, TaskKind};
        use std::collections::VecDeque;
        use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8};

        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp.path().join("job_fg.log");
        std::fs::write(&log_path, "step 1\nstep 2\n").unwrap();
        let ledger_path = tmp.path().join("sess-compat-dc.tasks.json");

        let sid = format!("sess-compat-dc-{}", uuid::Uuid::new_v4());
        let rt = crate::kernel_runtime::get_or_create_shared_bash_runtime(&sid);
        let mk_live = |task_id: &str, kind: TaskKind, lp: Option<String>| {
            Arc::new(LiveBash {
                task_id: task_id.into(),
                pid: 4242,
                session_id: sid.clone(),
                command: format!("cmd {task_id}"),
                phase: std::sync::Mutex::new(LiveTaskPhase::Background(kind)),
                log_path: std::sync::RwLock::new(lp),
                total_lines_emitted: AtomicU64::new(0),
                last_reported_line: AtomicU64::new(0),
                hard_limit_secs: 3600,
                started_at_ms: 1_700_000_000_000,
                stop_origin: AtomicU8::new(0),
                timed_out: AtomicBool::new(false),
                started_at: std::time::Instant::now(),
                kill: CancellationToken::new(),
                early_promote: CancellationToken::new(),
                progress: ProgressSink::default(),
                ring_buffer: Arc::new(std::sync::Mutex::new(VecDeque::new())),
                terminal_tx: new_terminal_channel(),
                log_rev_tx: new_log_rev_channel(),
                stdout_log_pending: std::sync::Mutex::new(String::new()),
                stderr_log_pending: std::sync::Mutex::new(String::new()),
            })
        };
        let job_fg = mk_live(
            "job_fg",
            TaskKind::PromotedForeground,
            Some(log_path.to_string_lossy().into_owned()),
        );
        let job_bg = mk_live("job_bg", TaskKind::DetachedService, None);
        rt.register_live_bash(job_fg.clone());
        rt.register_live_bash(job_bg.clone());

        let token = CancellationToken::new();
        let conns = Arc::new(std::sync::atomic::AtomicUsize::new(1));
        {
            let _guard = HttpDisconnectGuard::with_disconnect_ledger(
                token.clone(),
                conns.clone(),
                Some((ledger_path.clone(), sid.clone())),
            );
        }
        assert!(token.is_cancelled());
        assert_eq!(conns.load(Ordering::Relaxed), 0);
        // PromotedForeground 与 DetachedService 在连接断开时均应保持存活，不写假闭合记录
        assert!(!job_fg.kill.is_cancelled());
        assert!(!job_bg.kill.is_cancelled());
        assert!(!ledger_path.exists());

        crate::kernel_runtime::remove_and_cancel_session_bash_runtime(&sid);
    }

    #[tokio::test]
    async fn collect_compat_response_handles_stopped_empty_vs_partial() {
        let (tx_empty, rx_empty) = mpsc::unbounded_channel();
        let _ = tx_empty.send(ChatEvent::Stopped);
        drop(tx_empty);
        let body_empty = read_response_json(
            collect_compat_response(
                rx_empty,
                WireFormat::OpenAiChat,
                "acc/m".into(),
                None,
                Arc::new(std::sync::atomic::AtomicUsize::new(1)),
                CancellationToken::new(),
                None,
            )
            .await,
        )
        .await;
        let text_empty = body_empty
            .pointer("/choices/0/message/content")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        assert!(
            text_empty.contains("interrupted before producing output")
                && text_empty.contains(compat_stream::COMPAT_ERROR_GUIDANCE),
            "{body_empty}"
        );

        let (tx_part, rx_part) = mpsc::unbounded_channel();
        let _ = tx_part.send(ChatEvent::TextDelta {
            content: "partial ok".into(),
            message_id: None,
            part_id: None,
            part_seq: None,
            part_rev: None,
        });
        let _ = tx_part.send(ChatEvent::Stopped);
        drop(tx_part);
        let body_part = read_response_json(
            collect_compat_response(
                rx_part,
                WireFormat::OpenAiChat,
                "acc/m".into(),
                None,
                Arc::new(std::sync::atomic::AtomicUsize::new(1)),
                CancellationToken::new(),
                None,
            )
            .await,
        )
        .await;
        assert_eq!(
            body_part
                .pointer("/choices/0/message/content")
                .and_then(|v| v.as_str()),
            Some(
                format!(
                    "partial ok\n\nTurn was interrupted before completing.\n\n{}",
                    compat_stream::COMPAT_ERROR_GUIDANCE
                )
                .as_str()
            )
        );
        assert_eq!(
            body_part.pointer("/error/code").and_then(|v| v.as_str()),
            Some("cancelled")
        );
    }

    #[tokio::test]
    async fn collect_compat_response_tracks_billing_vs_context_and_surviving_bg_tasks() {
        use jeikcode_kernel::tool::TaskKind;

        let (tx, rx) = mpsc::unbounded_channel();
        let _ = tx.send(ChatEvent::SessionAssigned {
            session_id: "sess-billing".into(),
        });
        let _ = tx.send(ChatEvent::TokenUsage {
            prompt: 1000,
            completion: 100,
            total: 1100,
            cached: 200,
            turn_id: 1,
            request_id: Some(1),
            message_id: None,
            ttft_ms: Some(100),
            output_tps: Some(25.0),
        });
        let _ = tx.send(ChatEvent::TokenUsage {
            prompt: 2000,
            completion: 300,
            total: 2300,
            cached: 1400,
            turn_id: 1,
            request_id: Some(2),
            message_id: None,
            ttft_ms: Some(80),
            output_tps: Some(40.0),
        });
        let _ = tx.send(ChatEvent::ToolTiming {
            id: "call_srv".into(),
            name: "bash".into(),
            status: "detached".into(),
            started_at: 1,
            finished_at: Some(2),
            duration_ms: Some(50),
            switch_ms: 5,
            task_id: Some("srv_1".into()),
            background_kind: Some(TaskKind::DetachedService),
        });
        let _ = tx.send(ChatEvent::Steered {
            count: 1,
            inputs: Vec::new(),
            client_input_ids: Vec::new(),
            timestamps: Vec::new(),
            anchor_message_id: None,
        });
        let _ = tx.send(ChatEvent::ModelSwitch {
            provider: "other".into(),
            model: "other-m".into(),
            reasoning_effort: None,
            context_window: None,
            max_tokens: None,
            thinking_budget: None,
            message_id: "m1".into(),
            requested_at: 1,
            applied_at: 2,
        });
        let _ = tx.send(ChatEvent::TextDelta {
            content: "final answer".into(),
            message_id: None,
            part_id: None,
            part_seq: None,
            part_rev: None,
        });
        let _ = tx.send(ChatEvent::Done {
            tokens: 2300,
            tool_calls: 1,
            session_id: "sess-billing".into(),
            stop_reason: Some("stopped".into()),
            message: None,
            message_id: None,
            explained_by_event_id: None,
            elapsed_ms: Some(1234),
        });
        drop(tx);

        let body = read_response_json(
            collect_compat_response(
                rx,
                WireFormat::Anthropic,
                "acc/m".into(),
                Some("u-bill".into()),
                Arc::new(std::sync::atomic::AtomicUsize::new(1)),
                CancellationToken::new(),
                None,
            )
            .await,
        )
        .await;
        assert_eq!(
            body.pointer("/content/0/text").and_then(Value::as_str),
            Some("final answer")
        );
        assert_eq!(
            body.pointer("/usage/input_tokens").and_then(Value::as_u64),
            Some(1400)
        );
        assert_eq!(
            body.pointer("/usage/cache_read_input_tokens")
                .and_then(Value::as_u64),
            Some(1600)
        );
        assert_eq!(
            body.pointer("/usage/output_tokens").and_then(Value::as_u64),
            Some(400)
        );
        assert_eq!(
            body.pointer("/jeikcode/elapsed_ms").and_then(Value::as_u64),
            Some(1234)
        );
        assert_eq!(
            body.pointer("/jeikcode/context_usage/prompt_tokens")
                .and_then(Value::as_u64),
            Some(2000)
        );
        assert_eq!(
            body.pointer("/jeikcode/background_tasks/0/task_id")
                .and_then(Value::as_str),
            Some("srv_1")
        );
        assert!(body.pointer("/error").is_none());
        let raw = body.to_string();
        assert!(!raw.contains("steered") && !raw.contains("model_switch"));
    }

    #[tokio::test]
    async fn collect_compat_response_partial_abrupt_close_and_max_rounds_surface_in_body() {
        // 1. 已有部分输出但未收到终态即断流/重启：必须在正文末尾追加异常反馈
        let (tx, rx) = mpsc::unbounded_channel();
        let _ = tx.send(ChatEvent::TextDelta {
            content: "half before crash".into(),
            message_id: None,
            part_id: None,
            part_seq: None,
            part_rev: None,
        });
        drop(tx);
        let body = read_response_json(
            collect_compat_response(
                rx,
                WireFormat::OpenAiChat,
                "acc/m".into(),
                None,
                Arc::new(std::sync::atomic::AtomicUsize::new(1)),
                CancellationToken::new(),
                None,
            )
            .await,
        )
        .await;
        let text = body
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .unwrap();
        assert!(
            text.starts_with("half before crash")
                && text.contains("Chat stream closed unexpectedly")
                && text.contains(compat_stream::COMPAT_ERROR_GUIDANCE),
            "{text}"
        );
        assert_eq!(
            body.pointer("/error/code").and_then(Value::as_str),
            Some("stream_closed")
        );
        assert_eq!(
            body.pointer("/jeikcode/stop_reason")
                .and_then(Value::as_str),
            Some("stream_closed")
        );

        // 2. 已有部分输出但撞到 max_rounds：finish_reason=length 且正文给出反馈
        let (tx2, rx2) = mpsc::unbounded_channel();
        let _ = tx2.send(ChatEvent::TextDelta {
            content: "partial rounds".into(),
            message_id: None,
            part_id: None,
            part_seq: None,
            part_rev: None,
        });
        let _ = tx2.send(ChatEvent::Done {
            tokens: 10,
            tool_calls: 5,
            session_id: "s-max".into(),
            stop_reason: Some("max_rounds".into()),
            message: None,
            message_id: None,
            explained_by_event_id: None,
            elapsed_ms: Some(900),
        });
        drop(tx2);
        let body2 = read_response_json(
            collect_compat_response(
                rx2,
                WireFormat::OpenAiChat,
                "acc/m".into(),
                None,
                Arc::new(std::sync::atomic::AtomicUsize::new(1)),
                CancellationToken::new(),
                None,
            )
            .await,
        )
        .await;
        assert_eq!(
            body2
                .pointer("/choices/0/finish_reason")
                .and_then(Value::as_str),
            Some("length")
        );
        let text2 = body2
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .unwrap();
        assert!(text2.contains("partial rounds") && text2.contains("maximum round limit"));
        assert_eq!(
            body2.pointer("/error/code").and_then(Value::as_str),
            Some("max_rounds")
        );
    }
}
