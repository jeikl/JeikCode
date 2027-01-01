//! 本地 webui 一次性 token 存储与鉴权中间件。
//!
//! Phase 1：token 随 `/webui` 启动生成，仅存内存、随进程退出失效。
//! Phase 2（官方中转隧道）会把账号 token 接入同一条 `is_valid` 校验链——
//! 故鉴权统一收口在本模块，路由层只调中间件。

use axum::{
    extract::State,
    http::{
        header::{AUTHORIZATION, COOKIE, SET_COOKIE},
        HeaderValue, StatusCode,
    },
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// 浏览器凭据缓存默认周期（7 天，秒）；`0` 表示不落盘缓存。
pub const DEFAULT_WEBUI_TOKEN_TTL_SECS: u64 = 7 * 24 * 60 * 60;

static WEBUI_TOKEN_TTL_SECS: AtomicU64 = AtomicU64::new(DEFAULT_WEBUI_TOKEN_TTL_SECS);

pub fn set_webui_token_ttl_secs(secs: u64) {
    WEBUI_TOKEN_TTL_SECS.store(secs, Ordering::Relaxed);
}

pub fn get_webui_token_ttl_secs() -> u64 {
    WEBUI_TOKEN_TTL_SECS.load(Ordering::Relaxed)
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `X-JeikCode-User-Id` 请求头名，App 端通过中继透传桌面端进行双向校验。
const APP_USER_ID_HEADER: &str = "x-jeikcode-user-id";

/// Name of the HttpOnly cookie that carries the webui token after the
/// `/?token=` handoff (see `serve_webui_index` in lib.rs). Keeping the
/// credential in an HttpOnly cookie — rather than the URL — prevents a
/// malicious browser extension from reading it off `location.search`
/// (CWE-598 / CWE-522).
/// Base cookie name. Intentionally `pub(crate)` and NOT used directly as a
/// cookie name anywhere — the real per-instance name is [`webui_cookie_name`]
/// (port-scoped). Reading/writing the bare base name would 401 against a
/// port-scoped instance, so it's kept crate-private to prevent that footgun.
pub(crate) const WEBUI_COOKIE: &str = "jeikcode_webui";

/// Per-instance webui cookie name: `jeikcode_webui_<port>`.
///
/// Cookies on `localhost` ignore the PORT (RFC 6265 — port is not part of a
/// cookie's identity), so the bare `jeikcode_webui` name would be SHARED across every
/// localhost port. A second `/webui` instance's `/?token=` handoff therefore
/// overwrote the first page's cookie in the shared jar, and the first page's
/// (now-wrong-token) requests all 401'd. Scoping the name by the instance's
/// actual bound port keeps each instance's cookie distinct, so they coexist.
pub fn webui_cookie_name(port: u16) -> String {
    format!("{WEBUI_COOKIE}_{port}")
}

/// 构造浏览器 HttpOnly 会话 Cookie（与原始 `--token` 分层）；`ttl == 0` 返回清空指令。
pub(crate) fn build_browser_session_cookie(
    state: &crate::AppState,
    raw_token: &str,
    is_tls: bool,
) -> String {
    let ttl_secs = get_webui_token_ttl_secs();
    let secure_attr = if is_tls { "; Secure" } else { "" };
    if ttl_secs == 0 {
        return format!(
            "{}=; Path=/; HttpOnly; SameSite=Lax{}; Max-Age=0",
            state.webui_cookie_name, secure_attr
        );
    }
    let cookie_val = state
        .webui_tokens
        .mint_browser_session(raw_token)
        .unwrap_or_else(|| raw_token.to_string());
    format!(
        "{}={}; Path=/; HttpOnly; SameSite=Lax{}; Max-Age={}",
        state.webui_cookie_name, cookie_val, secure_attr, ttl_secs
    )
}

struct BrowserSession {
    token: String,
    issued_at_secs: u64,
}

#[derive(Default)]
struct TokenInner {
    values: HashSet<String>,
    /// Token shown in the desktop panel and in the startup URL.
    display: Option<String>,
    /// 浏览器 HttpOnly 会话凭证（与原始 `--token` 分层，受 `webui_token_ttl_secs` 控制）。
    sessions: HashMap<String, BrowserSession>,
}

/// 进程内有效 webui token 集合。线程安全，可放进 `AppState`。
#[derive(Clone)]
pub struct WebuiTokenStore {
    inner: Arc<RwLock<TokenInner>>,
    /// Token 原子轮换版本号，用于主动断开旧 Token 的 SSE 长连接。
    generation: Arc<tokio::sync::watch::Sender<u64>>,
}

impl Default for WebuiTokenStore {
    fn default() -> Self {
        let (tx, _) = tokio::sync::watch::channel(0u64);
        Self {
            inner: Arc::new(RwLock::new(TokenInner::default())),
            generation: Arc::new(tx),
        }
    }
}

impl WebuiTokenStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn subscribe_generation(&self) -> tokio::sync::watch::Receiver<u64> {
        self.generation.subscribe()
    }

    /// 生成并登记一个新 token，返回其字符串。
    pub fn mint(&self) -> String {
        let token = Uuid::new_v4().simple().to_string();
        let mut guard = self.inner.write().unwrap();
        guard.values.insert(token.clone());
        if guard.display.is_none() {
            guard.display = Some(token.clone());
        }
        token
    }

    /// 登记一个调用方指定的固定 token（`jeikcode serve --token …`）。
    ///
    /// 空串 / 纯空白被拒绝并返回 `false`。已存在的 token 再次 register 仍返回 `true`
    ///（幂等）。客户端把同一字符串当作 OpenAI `api_key` / Anthropic `api_key`
    ///（`Authorization: Bearer` 或 `x-api-key` / `api-key`）。
    pub fn register(&self, token: &str) -> bool {
        let token = token.trim();
        if token.is_empty() {
            return false;
        }
        let mut guard = self.inner.write().unwrap();
        guard.values.insert(token.to_string());
        if guard.display.is_none() {
            guard.display = Some(token.to_string());
        }
        true
    }

    /// 原子替换为单一有效 token，并立即作废所有旧 token 与旧浏览器会话。
    pub fn replace(&self, token: &str) -> bool {
        let token = token.trim();
        if token.is_empty() {
            return false;
        }
        {
            let mut guard = self.inner.write().unwrap();
            guard.values.clear();
            guard.sessions.clear();
            guard.values.insert(token.to_string());
            guard.display = Some(token.to_string());
        }
        self.generation.send_modify(|g| *g = g.wrapping_add(1));
        true
    }

    /// 为通过原始 token 校验的浏览器访问签发独立的不透明会话 ID（`s_<uuid>`）。
    pub fn mint_browser_session(&self, raw_token: &str) -> Option<String> {
        let raw_token = raw_token.trim();
        if raw_token.is_empty() {
            return None;
        }
        let mut guard = self.inner.write().unwrap();
        if !guard.values.contains(raw_token) {
            return None;
        }
        let sid = format!("s_{}", Uuid::new_v4().simple());
        guard.sessions.insert(
            sid.clone(),
            BrowserSession {
                token: raw_token.to_string(),
                issued_at_secs: now_unix_secs(),
            },
        );
        Some(sid)
    }

    /// 校验浏览器会话 ID 是否未到期且底层 token 仍然有效；到期或失效立即移除。
    pub fn is_valid_browser_session(&self, sid: &str, ttl_secs: u64) -> bool {
        self.is_valid_browser_session_at(sid, ttl_secs, now_unix_secs())
    }

    fn is_valid_browser_session_at(&self, sid: &str, ttl_secs: u64, now_secs: u64) -> bool {
        if sid.is_empty() || ttl_secs == 0 {
            if !sid.is_empty() {
                self.inner.write().unwrap().sessions.remove(sid);
            }
            return false;
        }
        let mut guard = self.inner.write().unwrap();
        let Some(entry) = guard.sessions.get(sid) else {
            return false;
        };
        let expired = now_secs.saturating_sub(entry.issued_at_secs) >= ttl_secs;
        let revoked = !guard.values.contains(&entry.token);
        if expired || revoked {
            guard.sessions.remove(sid);
            return false;
        }
        true
    }

    /// Remember which token the panel and the startup URL should show.
    pub fn set_display(&self, token: &str) {
        let token = token.trim();
        if token.is_empty() {
            return;
        }
        self.inner.write().unwrap().display = Some(token.to_string());
    }

    pub fn display(&self) -> Option<String> {
        self.inner.read().unwrap().display.clone()
    }

    /// 校验 token 是否有效。空串始终无效。
    pub fn is_valid(&self, token: &str) -> bool {
        if token.is_empty() {
            return false;
        }
        self.inner.read().unwrap().values.contains(token)
    }
}

pub fn is_loopback_bind_host(host: &str) -> bool {
    crate::cidr_host::HostBindSpec::parse(host)
        .map(|spec| spec.is_loopback_only())
        .unwrap_or(false)
}

/// Resolve authentication for the standalone daemon entrypoints.
///
/// Loopback IDE integrations preserve the historical no-token behavior. Any
/// network-reachable bind must be paired with an explicit token so the
/// protected API surface cannot be exposed accidentally.
pub fn standalone_daemon_tokens(
    host: &str,
    fixed_token: Option<&str>,
) -> Result<Option<WebuiTokenStore>, String> {
    if let Some(token) = fixed_token {
        let token = token.trim();
        if token.is_empty() {
            return Err("daemon access token must not be empty".to_string());
        }
        let store = WebuiTokenStore::new();
        if !store.register(token) {
            return Err("failed to register daemon access token".to_string());
        }
        return Ok(Some(store));
    }

    if is_loopback_bind_host(host) {
        Ok(None)
    } else {
        Err(format!(
            "non-loopback daemon bind '{host}' requires --token or JEIKCODE_SERVER_TOKEN"
        ))
    }
}

/// 从 `Authorization` 头解析 Bearer token（大小写不敏感前缀）。
///
/// - OpenAI 官方 SDK：`Authorization: Bearer <api_key>`
/// - 部分网关 / 代理：裸 `Authorization: <api_key>`（无 scheme）
pub fn token_from_header(value: Option<&str>) -> Option<String> {
    let v = value?;
    let rest = v
        .strip_prefix("Bearer ")
        .or_else(|| v.strip_prefix("bearer "))
        // Some clients send the raw key without a scheme.
        .or_else(|| if v.contains(' ') { None } else { Some(v) })?;
    let rest = rest.trim();
    if rest.is_empty() {
        None
    } else {
        Some(rest.to_string())
    }
}

/// 从裸 API-key 类请求头解析 token（值即 key 本身）。
///
/// 用于：
/// - OpenAI / Azure：`api-key: <key>`
/// - Anthropic 官方 SDK：`x-api-key: <key>`
///
/// HTTP 层会折叠 header 名大小写；本函数只处理**值**。
pub fn token_from_api_key_header(value: Option<&str>) -> Option<String> {
    let v = value?.trim();
    if v.is_empty() {
        None
    } else {
        Some(v.to_string())
    }
}

/// Anthropic 官方 SDK 形：`x-api-key: <api_key>`（别名，语义同 [`token_from_api_key_header`]）。
#[inline]
pub fn token_from_x_api_key_header(value: Option<&str>) -> Option<String> {
    token_from_api_key_header(value)
}

/// 从 `Cookie` 头解析 `jeikcode_webui=<token>`。Cookie 是 `/?token=` 交接后
/// 凭证的主要载体（HttpOnly，前端 JS / 浏览器插件读不到），EventSource/同源
/// fetch 会自动携带。空值视为无。
pub fn token_from_cookie(value: Option<&str>, cookie_name: &str) -> Option<String> {
    let v = value?;
    let prefix = format!("{cookie_name}=");
    for pair in v.split(';') {
        let pair = pair.trim();
        if let Some(tok) = pair.strip_prefix(&prefix) {
            let tok = tok.trim();
            if !tok.is_empty() {
                return Some(tok.to_string());
            }
        }
    }
    None
}

/// JSON 401 so the webui can show the server error instead of
/// `Failed to execute 'json' on 'Response': Unexpected end of JSON input`.
/// Axum `Err(StatusCode::UNAUTHORIZED)` is an empty body.
fn unauthorized_payload() -> (StatusCode, axum::Json<crate::ApiError>) {
    crate::json_error(
        StatusCode::UNAUTHORIZED,
        "Unauthorized: missing or invalid access token",
    )
}

/// Axum 中间件：校验请求是否携带有效的 serve / webui access token。
///
/// 接受（按优先级）：
/// 1. `Authorization: Bearer <token>` — OpenAI SDK / curl / 部分 Anthropic 网关
/// 2. `x-api-key: <token>` — Anthropic 官方 SDK
/// 3. `api-key: <token>` — Azure OpenAI / 部分 OpenAI 兼容客户端
/// 4. HttpOnly webui cookie（`/?token=` 交接后）
///
/// 签名与 `activity_tracker_middleware`（同 crate）保持一致——
/// `axum::extract::Request` + `axum::middleware::Next`，适用于 axum 0.7。
/// 路由层通过 `axum::middleware::from_fn_with_state` 挂载（Task 8）。
pub async fn require_webui_token(
    State(state): State<crate::AppState>,
    req: axum::extract::Request,
    next: Next,
) -> Response {
    if !state.is_token_enforced()
        || state
            .token_optional
            .load(std::sync::atomic::Ordering::Relaxed)
    {
        // 独立 daemon / VSCode 实例不强制 token。WebUI 的「无 token」临时远程
        // 访问会把 token_optional 打开，本进程的监听都不再校验。
        return next.run(req).await;
    }
    let header = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|h| h.to_str().ok());
    // Anthropic: x-api-key；OpenAI Azure: api-key
    let x_api_key = req.headers().get("x-api-key").and_then(|h| h.to_str().ok());
    let api_key = req.headers().get("api-key").and_then(|h| h.to_str().ok());
    let cookie = req.headers().get(COOKIE).and_then(|h| h.to_str().ok());
    let query_token = req.uri().query().and_then(|q| {
        q.split('&').find_map(|pair| {
            let mut parts = pair.split('=');
            if parts.next()? == "token" {
                parts.next().map(|s| s.to_string())
            } else {
                None
            }
        })
    });
    let cookie_token = token_from_cookie(cookie, &state.webui_cookie_name);
    // Read THIS instance's port-scoped cookie name so a sibling `/webui` on a
    // different localhost port (which shares the cookie jar) can't shadow us.
    let direct_token = token_from_header(header)
        .or_else(|| token_from_x_api_key_header(x_api_key))
        .or_else(|| token_from_api_key_header(api_key))
        .or(query_token);
    if let Some(tok) = direct_token {
        if state.webui_tokens.is_valid(&tok) {
            return next.run(req).await;
        }
        return unauthorized_payload().into_response();
    }
    if let Some(tok) = cookie_token {
        let ttl = get_webui_token_ttl_secs();
        let valid = if tok.starts_with("s_") {
            state.webui_tokens.is_valid_browser_session(&tok, ttl)
        } else {
            ttl > 0 && state.webui_tokens.is_valid(&tok)
        };
        if valid {
            return next.run(req).await;
        }
        let mut resp = unauthorized_payload().into_response();
        let clear = format!(
            "{}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0",
            state.webui_cookie_name
        );
        if let Ok(value) = HeaderValue::from_str(&clear) {
            resp.headers_mut().insert(SET_COOKIE, value);
        }
        return resp;
    }
    unauthorized_payload().into_response()
}

/// Axum 中间件：校验 `X-JeikCode-User-Id` 请求头是否与桌面端当前登录账号一致。
///
/// 仅 `/app` 模式下启用（`state.app_user_id` 非空），webui / 独立 daemon 不受影响。
/// App 端经中继透传此头（中继只过滤 `x-jeikcode-token`，`x-jeikcode-user-id` 原样通过），
/// 桌面 daemon 借此验证请求确实来自同一账号的手机客户端。
pub async fn require_app_user_id(
    State(state): State<crate::AppState>,
    req: axum::extract::Request,
    next: Next,
) -> Response {
    let expected = &state.app_user_id;
    if expected.is_empty() {
        // app_user_id 未设置（非 /app 模式 / 桌面未登录）：不校验，放行。
        return next.run(req).await;
    }

    // 从请求头读取 App 端传来的 user_id
    let actual = req
        .headers()
        .get(APP_USER_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    if actual == *expected {
        next.run(req).await
    } else {
        tracing::warn!(
            "app user_id mismatch: expected={:?}, actual={:?}",
            expected,
            actual,
        );
        unauthorized_payload().into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_bearer_token() {
        assert_eq!(
            token_from_header(Some("Bearer abc123")),
            Some("abc123".to_string())
        );
        assert_eq!(
            token_from_header(Some("bearer abc123")),
            Some("abc123".to_string())
        );
        // OpenAI-style raw api_key without scheme (some proxies).
        assert_eq!(
            token_from_header(Some("sk-fixed-token")),
            Some("sk-fixed-token".to_string())
        );
        assert_eq!(token_from_header(Some("Basic x")), None);
        assert_eq!(token_from_header(None), None);
    }

    #[test]
    fn extracts_api_key_header() {
        assert_eq!(
            token_from_api_key_header(Some("  my-secret  ")),
            Some("my-secret".to_string())
        );
        assert_eq!(token_from_api_key_header(Some("")), None);
        assert_eq!(token_from_api_key_header(None), None);
    }

    #[test]
    fn extracts_anthropic_x_api_key_header() {
        // Anthropic official SDK sends x-api-key (same value parsing as api-key).
        assert_eq!(
            token_from_x_api_key_header(Some("sk-ant-fixed")),
            Some("sk-ant-fixed".to_string())
        );
        assert_eq!(
            token_from_x_api_key_header(Some("  sk-ant-fixed  ")),
            Some("sk-ant-fixed".to_string())
        );
        assert_eq!(token_from_x_api_key_header(Some("")), None);
        assert_eq!(token_from_x_api_key_header(None), None);
    }

    #[test]
    fn mints_and_validates_token() {
        let store = WebuiTokenStore::new();
        let tok = store.mint();
        assert!(store.is_valid(&tok), "freshly minted token must validate");
    }

    #[test]
    fn registers_fixed_token() {
        let store = WebuiTokenStore::new();
        assert!(store.register("sk-my-fixed-key"));
        assert!(store.is_valid("sk-my-fixed-key"));
        assert!(store.register("sk-my-fixed-key"), "register is idempotent");
        assert!(!store.register(""));
        assert!(!store.register("   "));
        assert!(!store.is_valid("other"));
    }

    #[test]
    fn standalone_daemon_loopback_without_token_preserves_legacy_no_auth() {
        for host in ["127.0.0.1", "127.0.0.2", "localhost", "::1", "[::1]"] {
            assert!(
                standalone_daemon_tokens(host, None).unwrap().is_none(),
                "{host} should preserve loopback no-token daemon behavior"
            );
        }
    }

    #[test]
    fn standalone_daemon_non_loopback_without_token_is_rejected() {
        for host in ["0.0.0.0", "::", "192.168.1.50"] {
            let err = match standalone_daemon_tokens(host, None) {
                Ok(_) => panic!("{host} must not start without an access token"),
                Err(error) => error,
            };
            assert!(err.contains("requires --token"), "{host}: {err}");
        }
    }

    #[test]
    fn standalone_daemon_non_loopback_with_token_returns_enforcing_store() {
        let store = standalone_daemon_tokens("0.0.0.0", Some("sk-daemon"))
            .unwrap()
            .expect("explicit token should enable daemon auth");
        assert!(store.is_valid("sk-daemon"));
    }

    #[test]
    fn standalone_daemon_loopback_with_explicit_token_enforces_it() {
        let store = standalone_daemon_tokens("127.0.0.1", Some("sk-loopback"))
            .unwrap()
            .expect("explicit token should enable auth even on loopback");
        assert!(store.is_valid("sk-loopback"));
    }

    #[test]
    fn standalone_daemon_rejects_blank_explicit_token() {
        let err = match standalone_daemon_tokens("127.0.0.1", Some("   ")) {
            Ok(_) => panic!("blank explicit token must be rejected"),
            Err(error) => error,
        };
        assert!(err.contains("must not be empty"), "{err}");
    }

    #[test]
    fn rejects_unknown_token() {
        let store = WebuiTokenStore::new();
        store.mint();
        assert!(!store.is_valid("not-a-real-token"));
        assert!(!store.is_valid(""));
    }

    #[test]
    fn mint_is_unique() {
        let store = WebuiTokenStore::new();
        assert_ne!(store.mint(), store.mint());
    }

    #[test]
    fn extracts_token_from_cookie() {
        assert_eq!(
            token_from_cookie(Some("jeikcode_webui=abc123"), "jeikcode_webui"),
            Some("abc123".to_string())
        );
        // Among other cookies, any order.
        assert_eq!(
            token_from_cookie(
                Some("foo=1; jeikcode_webui=abc123; bar=2"),
                "jeikcode_webui"
            ),
            Some("abc123".to_string())
        );
        assert_eq!(
            token_from_cookie(Some("bar=2; jeikcode_webui=xyz"), "jeikcode_webui"),
            Some("xyz".to_string())
        );
    }

    #[test]
    fn cookie_without_token_is_none() {
        assert_eq!(token_from_cookie(None, "jeikcode_webui"), None);
        assert_eq!(token_from_cookie(Some(""), "jeikcode_webui"), None);
        assert_eq!(
            token_from_cookie(Some("foo=1; bar=2"), "jeikcode_webui"),
            None
        );
        assert_eq!(
            token_from_cookie(Some("jeikcode_webui="), "jeikcode_webui"),
            None
        );
        assert_eq!(
            token_from_cookie(Some("jeikcode_webui= "), "jeikcode_webui"),
            None
        );
        // Must not match a different cookie that merely ends with the name.
        assert_eq!(
            token_from_cookie(Some("x_jeikcode_webui=nope"), "jeikcode_webui"),
            None
        );
    }

    #[test]
    fn unauthorized_payload_is_json_with_error_field() {
        let (status, axum::Json(err)) = unauthorized_payload();
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(!err.success);
        assert!(
            err.error.contains("Unauthorized"),
            "webui parses this field; empty 401 bodies become Unexpected end of JSON input"
        );
        let body = serde_json::to_string(&err).expect("ApiError serializes");
        assert!(body.contains("\"error\""), "{body}");
    }

    #[test]
    fn cookie_name_is_port_scoped() {
        assert_eq!(webui_cookie_name(54321), "jeikcode_webui_54321");
        assert_ne!(
            webui_cookie_name(1111),
            webui_cookie_name(2222),
            "different ports must yield different cookie names"
        );
    }

    #[test]
    fn two_instances_on_different_ports_do_not_collide() {
        // The bug: the browser's shared localhost cookie jar holds BOTH instances'
        // cookies (cookies ignore the port). Each server must read ONLY its own
        // port-scoped name, so instance A still sees token A even after B set B.
        let jar = "jeikcode_webui_1111=tokenA; jeikcode_webui_2222=tokenB";
        assert_eq!(
            token_from_cookie(Some(jar), &webui_cookie_name(1111)),
            Some("tokenA".to_string()),
            "instance on port 1111 reads its own cookie, not the other's"
        );
        assert_eq!(
            token_from_cookie(Some(jar), &webui_cookie_name(2222)),
            Some("tokenB".to_string()),
            "instance on port 2222 reads its own cookie"
        );
        // A third instance whose cookie was never set sees nothing (→ 401, correct).
        assert_eq!(token_from_cookie(Some(jar), &webui_cookie_name(3333)), None);
    }

    #[test]
    fn replace_token_revokes_old_token_and_browser_sessions() {
        let store = WebuiTokenStore::new();
        assert!(store.register("old-tok"));
        let sid = store
            .mint_browser_session("old-tok")
            .expect("session minted for valid token");
        assert!(store.is_valid_browser_session_at(&sid, 60, now_unix_secs()));
        let mut gen_rx = store.subscribe_generation();
        assert!(store.replace("new-tok"));
        assert!(!store.is_valid("old-tok"));
        assert!(store.is_valid("new-tok"));
        assert_eq!(store.display().as_deref(), Some("new-tok"));
        assert!(!store.is_valid_browser_session_at(&sid, 60, now_unix_secs()));
        assert!(gen_rx.has_changed().unwrap());
    }

    #[test]
    fn browser_session_expires_after_ttl_without_revoking_fixed_token() {
        let store = WebuiTokenStore::new();
        assert!(store.register("fixed-tok"));
        let sid = store
            .mint_browser_session("fixed-tok")
            .expect("session minted");
        let issued = now_unix_secs();
        assert!(store.is_valid_browser_session_at(&sid, 60, issued + 59));
        assert!(!store.is_valid_browser_session_at(&sid, 60, issued + 60));
        assert!(store.is_valid("fixed-tok"));
    }
}
