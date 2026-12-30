use axum::extract::State;
use axum::{response::IntoResponse, Json};
use jeikcode_config::config::provider::ProviderConfig;
use jeikcode_config::config::Config;
use jeikcode_config::ConfigStore;

use crate::{json_error, AppState, ConfigResponse, ProviderInfo};

/// Load config from disk.
pub(crate) fn load_config() -> Result<Config, String> {
    let path = Config::default_path();
    match Config::load(&path) {
        Ok(config) => Ok(config),
        Err(e) => {
            let is_missing = e.chain().any(|cause| {
                cause
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
            });
            if is_missing {
                Ok(empty_config())
            } else {
                Err(format!("Failed to load config: {:#}", e))
            }
        }
    }
}

fn empty_config() -> Config {
    Config::default()
}

/// Build a sanitized ConfigResponse from a loaded Config.
///
/// Lists the unified model catalog (`logical_models`) so new-schema and folded
/// CodingPlan models — which no longer live in `config.providers` — are still
/// selectable in the webui. Each selection id is reconstructed into a
/// `ProviderConfig` view via the resolution boundary.
/// Build sorted API views of all logical models and accounts for `/config` and `/providers`.
pub(crate) fn catalog_providers_and_accounts(
    config: &Config,
) -> (String, Vec<ProviderInfo>, Vec<crate::AccountInfo>) {
    let default_selection = config.effective_model_selection().unwrap_or_default();
    let logical_models = config.logical_models();
    let activity = crate::provider_activity::snapshot();

    let mut providers: Vec<ProviderInfo> = logical_models
        .keys()
        .filter_map(|id| {
            config.provider_config_for_selection(id).map(|p| {
                let mut info = model_provider_info_from_catalog(
                    &logical_models,
                    &activity,
                    id,
                    &p,
                    &default_selection,
                );
                if let Some(account_id) = &info.account {
                    info.provider_id = config_account_provider_id(config, account_id);
                }
                if let Some(model) = config.models.get(id) {
                    info.endpoint = model.endpoint.clone();
                    info.context_window_override = model.context_window;
                }
                info
            })
        })
        .collect();
    let latest_model_used_ts = providers
        .iter()
        .filter_map(|p| p.last_used_at)
        .max()
        .unwrap_or(0);
    providers.sort_by(|a, b| {
        crate::provider_activity::compare_activity_order(
            a.is_default,
            a.use_count,
            a.last_used_at,
            a.created_at,
            a.display_name.as_deref().unwrap_or(&a.name),
            b.is_default,
            b.use_count,
            b.last_used_at,
            b.created_at,
            b.display_name.as_deref().unwrap_or(&b.name),
            latest_model_used_ts,
        )
    });

    let logical_accounts = config.logical_accounts();
    let mut accounts_with_default: Vec<(bool, crate::AccountInfo)> = logical_accounts
        .keys()
        .map(|id| {
            let a = &logical_accounts[id];
            let model_ids: Vec<&str> = providers
                .iter()
                .filter(|p| p.account.as_deref() == Some(id.as_str()))
                .map(|p| p.name.as_str())
                .collect();
            let has_default = providers
                .iter()
                .any(|p| p.account.as_deref() == Some(id.as_str()) && p.is_default);
            let (last_used_at, created_at, use_count) =
                crate::provider_activity::effective_account_activity(&activity, id, &model_ids);
            (
                has_default,
                crate::AccountInfo {
                    id: id.clone(),
                    provider: a.provider.clone(),
                    provider_type: a.protocol.clone().unwrap_or_else(|| a.provider.clone()),
                    protocol: a.protocol.clone(),
                    default_endpoint: a.default_endpoint.clone(),
                    base_url: a.base_url.clone(),
                    has_api_key: a.api_key.as_ref().is_some_and(|k| !k.is_empty()),
                    skip_tls_verify: a.skip_tls_verify,
                    last_used_at,
                    created_at,
                    use_count,
                },
            )
        })
        .collect();
    let latest_account_used_ts = accounts_with_default
        .iter()
        .filter_map(|(_, a)| a.last_used_at)
        .max()
        .unwrap_or(0);
    accounts_with_default.sort_by(|(a_def, a), (b_def, b)| {
        crate::provider_activity::compare_activity_order(
            *a_def,
            a.use_count,
            a.last_used_at,
            a.created_at,
            &a.id,
            *b_def,
            b.use_count,
            b.last_used_at,
            b.created_at,
            &b.id,
            latest_account_used_ts,
        )
    });
    let accounts: Vec<crate::AccountInfo> =
        accounts_with_default.into_iter().map(|(_, a)| a).collect();

    (default_selection, providers, accounts)
}

/// Build a `ProviderInfo` enriched with `account`, `display_name`, and activity timestamps.
pub(crate) fn model_provider_info(
    config: &Config,
    id: &str,
    p: &ProviderConfig,
    default_provider: &str,
) -> ProviderInfo {
    let logical_models = config.logical_models();
    let activity = crate::provider_activity::snapshot();
    let mut info =
        model_provider_info_from_catalog(&logical_models, &activity, id, p, default_provider);
    if let Some(account_id) = &info.account {
        info.provider_id = config_account_provider_id(config, account_id);
    }
    if let Some(model) = config.models.get(id) {
        info.endpoint = model.endpoint.clone();
        info.context_window_override = model.context_window;
    }
    info
}

fn model_provider_info_from_catalog(
    logical_models: &std::collections::HashMap<
        String,
        jeikcode_config::config::provider::ModelProfileConfig,
    >,
    activity: &crate::provider_activity::ProviderActivityState,
    id: &str,
    p: &ProviderConfig,
    default_provider: &str,
) -> ProviderInfo {
    let mut info = provider_info(id, p, default_provider);
    if let Some(m) = logical_models.get(id) {
        info.account = Some(m.account.clone());
        info.endpoint = m.endpoint.clone();
        info.display_name = m.display_name.clone();
    }
    let (last_used_at, created_at, use_count) =
        crate::provider_activity::model_activity(activity, id);
    info.last_used_at = last_used_at;
    info.created_at = created_at;
    info.use_count = use_count;
    info
}

fn config_account_provider_id(config: &Config, account_id: &str) -> Option<String> {
    config
        .logical_accounts()
        .get(account_id)
        .map(|account| account.provider.clone())
}

pub(crate) fn config_response(config: &Config) -> ConfigResponse {
    let (default_selection, providers, accounts) = catalog_providers_and_accounts(config);
    let endpoints = config
        .provider_endpoints
        .iter()
        .map(|(id, endpoint)| crate::EndpointInfo {
            id: id.clone(),
            account: endpoint.account.clone(),
            protocol: endpoint.protocol.clone(),
            base_url: endpoint.base_url.clone(),
            display_name: endpoint.display_name.clone(),
            full_url: endpoint.compat.full_url.unwrap_or(false),
        })
        .collect();

    let language = config
        .language
        .unwrap_or_default()
        .language_key()
        .to_string();
    let update_dead = jeikcode_config::config::runtime_state::is_dead();
    ConfigResponse {
        path: Config::default_path(),
        default_provider: default_selection,
        default_workdir: config
            .default_workdir
            .as_deref()
            .map(|s| jeikcode_capabilities::pathnorm::strip_verbatim(s).into_owned()),
        providers,
        accounts,
        endpoints,
        language,
        github_logo: config.github_logo && !update_dead,
        update_dead,
        auto_git_sync: config.auto_git_sync,
    }
}

/// Build a sanitized ProviderInfo from a name + ProviderConfig.
pub(crate) fn provider_info(
    name: &str,
    p: &ProviderConfig,
    default_provider: &str,
) -> ProviderInfo {
    ProviderInfo {
        name: name.to_string(),
        provider_type: p.provider_type.clone(),
        model: p.model.clone(),
        base_url: p.base_url.clone(),
        has_api_key: p.resolved_api_key().is_some(),
        requires_login: p
            .base_url
            .as_deref()
            .is_some_and(jeikcode_auth::gateway_crypto::is_jeikcode_gateway),
        is_default: name == default_provider,
        context_window: p.context_window,
        context_window_override: Some(p.context_window),
        max_tokens: p.max_tokens,
        thinking_enabled: p.thinking_enabled,
        thinking_budget: p.thinking_budget,
        thinking_type: p.thinking_type.clone(),
        thinking_keep: p.thinking_keep.clone(),
        reasoning_history: p.reasoning_history.clone(),
        reasoning_effort: p.reasoning_effort.clone(),
        reasoning_levels: p.reasoning_levels.clone(),
        skip_tls_verify: p.skip_tls_verify,
        ephemeral: p.ephemeral,
        pricing: p.pricing,
        supports_vision: p.supports_vision,
        supports_video: p.supports_video,
        supports_audio: p.supports_audio,
        supports_rich_media: p.supports_rich_media,
        reasoning_model: p.reasoning_model,
        account: None,
        provider_id: None,
        endpoint: None,
        display_name: None,
        last_used_at: None,
        created_at: None,
        use_count: None,
    }
}

/// Validate a provider name. Returns the trimmed name on success.
pub(crate) fn validate_provider_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Provider name cannot be empty".into());
    }
    if trimmed == "." || trimmed == ".." {
        return Err("Provider name cannot be '.' or '..'".into());
    }
    if trimmed.contains('\0')
        || trimmed.contains('\n')
        || trimmed.contains('\r')
        || trimmed.contains('\t')
    {
        return Err("Provider name cannot contain NUL, newline, carriage return, or tab".into());
    }
    Ok(trimmed.to_string())
}

/// Apply one config delta to the latest on-disk snapshot. Provider/config API
/// handlers should use this instead of load-mutate-save to avoid lost updates
/// when an IDE and TUI write concurrently.
///
/// 落盘成功后广播 `config_reloaded`：语言/主题/模型/提供商/思考参数等**任何**
/// 界面设置都是同一份 config，别的实例必须立即重读，而不是等手动 reload 或冷启动。
pub(crate) fn update_config(
    mutate: impl FnOnce(&mut Config) -> anyhow::Result<()>,
) -> Result<Config, String> {
    let result = ConfigStore::default_store()
        .update(mutate)
        .map(|commit| commit.snapshot.config)
        .map_err(|e| format!("Failed to update config: {e:#}"));
    if result.is_ok() {
        crate::publish_global(crate::GlobalWireEvent::ConfigReloaded);
    }
    result
}

// ============================================================================
// Handlers
// ============================================================================

/// GET /config - Returns sanitized config state.
pub(crate) async fn get_config() -> impl IntoResponse {
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => {
            return json_error(axum::http::StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
        }
    };
    Json(config_response(&config)).into_response()
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct LanguageBody {
    language: String,
}

fn parse_language(input: &str) -> Result<jeikcode_config::locale::Locale, String> {
    input.parse().map_err(|_| {
        "Supported languages: en, vi-VN, zh-CN / Ngôn ngữ hỗ trợ: en, vi-VN, zh-CN / 支持的语言：en, vi-VN, zh-CN".to_string()
    })
}

fn persist_language(
    locale: jeikcode_config::locale::Locale,
    store: &ConfigStore,
) -> Result<Config, String> {
    let config = store
        .update(|cfg| {
            cfg.language = Some(locale);
            Ok(())
        })
        .map_err(|err| format!("Failed to update config: {err:#}"))?
        .snapshot
        .config;
    jeikcode_config::i18n::set_locale(locale);
    Ok(config)
}

/// POST /config/language — persist the global UI language and apply it in this process.
pub(crate) async fn set_language(Json(body): Json<LanguageBody>) -> impl IntoResponse {
    let locale = match parse_language(&body.language) {
        Ok(locale) => locale,
        Err(err) => return json_error(axum::http::StatusCode::BAD_REQUEST, err).into_response(),
    };
    let config = match persist_language(locale, &ConfigStore::default_store()) {
        Ok(config) => config,
        Err(err) => {
            return json_error(axum::http::StatusCode::INTERNAL_SERVER_ERROR, err).into_response();
        }
    };
    // 语言（小地球）也是全局设置：别的实例/标签页必须立即跟随，冷启动再读同一个 config。
    crate::publish_global(crate::GlobalWireEvent::ConfigReloaded);
    Json(config_response(&config)).into_response()
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct AutoGitSyncBody {
    enabled: bool,
}

/// POST /config/auto-git-sync — 持久化「Agent 执行 git 变更命令后自动刷新/同步」开关。
pub(crate) async fn set_auto_git_sync(Json(body): Json<AutoGitSyncBody>) -> impl IntoResponse {
    let config = match update_config(|cfg| {
        cfg.auto_git_sync = body.enabled;
        Ok(())
    }) {
        Ok(config) => config,
        Err(err) => {
            return json_error(axum::http::StatusCode::INTERNAL_SERVER_ERROR, err).into_response();
        }
    };
    // update_config 已统一广播 config_reloaded（语言/主题/模型/提供商同一份 config）。
    Json(config_response(&config)).into_response()
}

#[derive(Debug, Default, serde::Deserialize)]
pub(crate) struct RemoteAccessBody {
    host: String,
    port: u16,
    #[serde(default)]
    protocol: Option<crate::remote_tls::RemoteAccessProtocol>,
    #[serde(default)]
    tls_mode: Option<crate::remote_tls::RemoteTlsMode>,
    #[serde(default)]
    tls_domain: Option<String>,
    #[serde(default)]
    tls_cert_path: Option<String>,
    #[serde(default)]
    tls_key_path: Option<String>,
    #[serde(default)]
    token: String,
    #[serde(default)]
    no_token: bool,
    #[serde(default)]
    stop: bool,
    /// Save the port and token for the next desktop launch (`0.0.0.0`).
    /// The same port updates the live token. A different port waits until
    /// the next start. `no_token` is never written to disk.
    #[serde(default)]
    apply_launch: bool,
    /// Immediately restart the daemon to apply changed host or port.
    #[serde(default)]
    restart: bool,
    /// Queue a restart that executes automatically once active chat tasks reach 0.
    #[serde(default)]
    restart_when_idle: bool,
    /// Cancel any queued idle restart.
    #[serde(default)]
    cancel_pending_restart: bool,
}

#[derive(Clone, Debug, serde::Serialize)]
pub(crate) struct RemoteAccessStatus {
    host: String,
    port: u16,
    no_token: bool,
    active: bool,
    protocol: crate::remote_tls::RemoteAccessProtocol,
    tls: crate::remote_tls::RemoteTlsStatus,
    token: Option<String>,
    url: Option<String>,
    /// Every address another device can open. `url` is the first of these.
    /// Empty when the bind is up but this machine reported no shareable IPv4.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    urls: Vec<String>,
    /// Shareable IPv4 addresses detected on this host (subnet broadcasts excluded).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    detected_ipv4: Vec<String>,
    /// Shareable IPv6 addresses detected on this host (link-local excluded).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    detected_ipv6: Vec<String>,
    /// Number of chat sessions currently executing a turn.
    #[serde(default)]
    active_session_count: usize,
    /// True when an idle-triggered restart is queued and waiting for tasks to finish.
    #[serde(default)]
    pending_restart: bool,
    /// `allowed` when this exe may receive inbound connections, `prompt` when
    /// Windows still needs an Allow click. Absent on loopback and non-Windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    firewall: Option<String>,
    /// Port saved for the next launch when it differs from the socket that
    /// is listening now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next_port: Option<u16>,
    /// Host saved for the next launch when it differs from the socket that
    /// is listening now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next_host: Option<String>,
    /// How this process was started: `desktop` / `systemd` / `procd` /
    /// `launchd` / `windows-logon` / `foreground`. Restarts follow this mode.
    launch_mode: &'static str,
    /// Temporary WebUI window (TUI `/webui`): settings are preview-only and
    /// cannot be saved over the persistent desktop remote-access config.
    ephemeral: bool,
}

pub(crate) fn build_remote_status(
    state: &crate::AppState,
    token: Option<String>,
) -> RemoteAccessStatus {
    remote_status(state, token)
}

static PENDING_RESTART_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static PENDING_RESTART_TASK: std::sync::OnceLock<
    std::sync::Mutex<Option<tokio::task::AbortHandle>>,
> = std::sync::OnceLock::new();

fn pending_restart_slot() -> &'static std::sync::Mutex<Option<tokio::task::AbortHandle>> {
    PENDING_RESTART_TASK.get_or_init(|| std::sync::Mutex::new(None))
}

fn is_pending_restart() -> bool {
    PENDING_RESTART_ACTIVE.load(std::sync::atomic::Ordering::Relaxed)
}

fn set_pending_restart_task(handle: Option<tokio::task::AbortHandle>) {
    let mut guard = pending_restart_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(prev) = guard.take() {
        prev.abort();
    }
    PENDING_RESTART_ACTIVE.store(handle.is_some(), std::sync::atomic::Ordering::Relaxed);
    *guard = handle;
}

fn cancel_pending_restart() {
    set_pending_restart_task(None);
}

async fn remote_status_with_activity(
    state: &crate::AppState,
    token: Option<String>,
) -> RemoteAccessStatus {
    let mut status = remote_status(state, token);
    status.active_session_count = state.active_chats.active_session_ids().await.len();
    status.pending_restart = is_pending_restart();
    status
}

fn spawn_graceful_restart(
    shutdown_tx: tokio::sync::watch::Sender<bool>,
    old_port: u16,
    restart_host: String,
    restart_port: u16,
    effective_token: Option<String>,
    no_token: bool,
) {
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        // 先释放当前监听 socket，再拉起新进程，对齐热更新重启链路。
        let _ = shutdown_tx.send(true);
        crate::stop_server();
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        match jeikcode_updater::current_exe_path() {
            Ok(exe) => {
                if let Err(err) = jeikcode_updater::restart_process_with_config(
                    &exe,
                    old_port,
                    if restart_host.is_empty() {
                        None
                    } else {
                        Some(&restart_host)
                    },
                    restart_port,
                    effective_token.as_deref(),
                    Some(no_token),
                ) {
                    tracing::error!(%err, "remote-access restart failed");
                }
            }
            Err(err) => {
                tracing::error!(%err, "failed to resolve current exe for remote-access restart");
            }
        }
    });
}

fn remote_status(state: &crate::AppState, token: Option<String>) -> RemoteAccessStatus {
    // Copy the bind out and drop the mutex before any address lookup.
    // `extra_remote` is a std mutex: calling back into this function while
    // the guard is still held deadlocks the worker, and the WebUI Apply
    // button then stays disabled forever.
    let (host, port, active, active_token) = {
        let extra = state.extra_remote.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(bind) = extra.as_ref() {
            (bind.host.clone(), bind.port, true, bind.token.clone())
        } else {
            let host = state.bind_host.clone();
            // The desktop starts on 0.0.0.0. That socket is the remote
            // listener; there is no second port to open.
            let sharing = !is_loopback_host(&host);
            (host, state.bind_port, sharing, state.webui_tokens.display())
        }
    };
    let token = token.or(active_token);
    let no_token = state
        .token_optional
        .load(std::sync::atomic::Ordering::Relaxed)
        || !state
            .enforce_token
            .load(std::sync::atomic::Ordering::Relaxed);
    let tls_snapshot = state.remote_tls.snapshot();
    let urls = if active {
        match tls_snapshot.protocol {
            crate::remote_tls::RemoteAccessProtocol::Http => {
                access_urls(&host, port, token.as_deref(), no_token)
            }
            crate::remote_tls::RemoteAccessProtocol::Https => {
                if !tls_snapshot.ready {
                    Vec::new()
                } else {
                    let target_hosts = match tls_snapshot.mode {
                        crate::remote_tls::RemoteTlsMode::Acme => tls_snapshot
                            .domain
                            .as_ref()
                            .map(|d| d.trim().to_string())
                            .filter(|d| !d.is_empty())
                            .into_iter()
                            .collect::<Vec<_>>(),
                        crate::remote_tls::RemoteTlsMode::Custom => tls_snapshot.hosts.clone(),
                        crate::remote_tls::RemoteTlsMode::SelfSigned => {
                            access_hosts_for_bind(&host)
                        }
                    };
                    target_hosts
                        .into_iter()
                        .map(|h| format_scheme_url("https", &h, port, token.as_deref(), no_token))
                        .collect()
                }
            }
        }
    } else {
        Vec::new()
    };
    let url = urls.first().cloned();
    let all_detected = shareable_network_addrs();
    let (detected_ipv4, detected_ipv6): (Vec<String>, Vec<String>) = all_detected
        .into_iter()
        .partition(|addr| addr.parse::<std::net::Ipv4Addr>().is_ok());
    RemoteAccessStatus {
        host,
        port,
        no_token,
        active,
        protocol: tls_snapshot.protocol,
        tls: tls_snapshot.to_wire(),
        token,
        url,
        urls,
        detected_ipv4,
        detected_ipv6,
        active_session_count: 0,
        pending_restart: is_pending_restart(),
        firewall: None,
        next_port: if state.ephemeral_remote_state {
            None
        } else {
            saved_listen_port().filter(|saved| *saved != port)
        },
        next_host: None,
        launch_mode: jeikcode_updater::detect_launch_mode().as_str(),
        ephemeral: state.ephemeral_remote_state,
    }
}

fn format_scheme_url(
    scheme: &str,
    host: &str,
    port: u16,
    token: Option<&str>,
    no_token: bool,
) -> String {
    let display = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    let omit_port = (scheme == "https" && port == 443) || (scheme == "http" && port == 80);
    let authority = if omit_port {
        display
    } else {
        format!("{display}:{port}")
    };
    if !no_token {
        if let Some(tok) = token.filter(|item| !item.is_empty()) {
            return format!("{scheme}://{authority}/?token={tok}");
        }
    }
    format!("{scheme}://{authority}/")
}

#[cfg(test)]
fn format_access_url(host: &str, port: u16, token: Option<&str>, no_token: bool) -> String {
    format_scheme_url("http", host, port, token, no_token)
}

pub(crate) fn access_hosts_for_bind(host: &str) -> Vec<String> {
    if is_unspecified_host(host) {
        shareable_network_addrs()
    } else if let Ok(spec) = crate::cidr_host::HostBindSpec::parse(host) {
        if spec.has_cidr_filter() {
            let mut matched: Vec<String> = shareable_network_addrs()
                .into_iter()
                .filter(|addr| {
                    addr.parse::<std::net::IpAddr>()
                        .is_ok_and(|ip| spec.allows_ip(ip))
                })
                .collect();
            if matched.is_empty() {
                if spec.allows_ip(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)) {
                    matched.push("127.0.0.1".to_string());
                }
                if spec.allows_ip(std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)) {
                    matched.push("::1".to_string());
                }
            }
            matched
        } else if is_loopback_host(host) {
            let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
            if trimmed == "::1" {
                vec!["::1".to_string()]
            } else {
                vec!["127.0.0.1".to_string()]
            }
        } else {
            vec![host.to_string()]
        }
    } else if is_loopback_host(host) {
        let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
        if trimmed == "::1" {
            vec!["::1".to_string()]
        } else {
            vec!["127.0.0.1".to_string()]
        }
    } else {
        vec![host.to_string()]
    }
}

/// Addresses that belong on a link sent to another device.
///
/// A `0.0.0.0` / `::` listener is reachable on every interface, but the URL
/// must not be `127.0.0.1`: that address only opens on this computer.
fn access_urls(host: &str, port: u16, token: Option<&str>, no_token: bool) -> Vec<String> {
    access_hosts_for_bind(host)
        .into_iter()
        .map(|item| format_scheme_url("http", &item, port, token, no_token))
        .collect()
}

fn is_unspecified_host(host: &str) -> bool {
    matches!(host, "0.0.0.0" | "::" | "[::]")
}

fn is_loopback_host(host: &str) -> bool {
    crate::auth_token::is_loopback_bind_host(host)
}

pub(crate) fn shareable_network_addrs() -> Vec<String> {
    let blob = interface_network_blob();
    let mut found = Vec::new();

    for ip4 in collect_ipv4_literals(&blob) {
        if !found.contains(&ip4) {
            found.push(ip4);
        }
    }
    if let Some(primary) = crate::primary_lan_ipv4() {
        if let Ok(ip) = primary.parse::<std::net::Ipv4Addr>() {
            if ipv4_is_shareable(&ip) && !found.contains(&primary) {
                found.push(primary);
            }
        }
    }

    for ip6 in collect_ipv6_literals(&blob) {
        if !found.contains(&ip6) {
            found.push(ip6);
        }
    }
    if let Some(primary6) = crate::primary_lan_ipv6() {
        if let Ok(ip) = primary6.parse::<std::net::Ipv6Addr>() {
            if ipv6_is_shareable(&ip) && !found.contains(&primary6) {
                found.push(primary6);
            }
        }
    }

    found.sort_by(|left, right| {
        network_ip_rank(left)
            .cmp(&network_ip_rank(right))
            .then(left.cmp(right))
    });
    if let Some(primary6) = crate::primary_lan_ipv6() {
        if let Some(pos) = found.iter().position(|item| item == &primary6) {
            let ip = found.remove(pos);
            let insert_pos = found
                .iter()
                .position(|item| network_ip_rank(item) >= 1)
                .unwrap_or(found.len());
            found.insert(insert_pos, ip);
        }
    }
    if let Some(primary) = crate::primary_lan_ipv4() {
        if let Some(pos) = found.iter().position(|item| item == &primary) {
            let ip = found.remove(pos);
            found.insert(0, ip);
        }
    }
    found
}

pub(crate) fn ipv4_is_shareable(ip: &std::net::Ipv4Addr) -> bool {
    let octets = ip.octets();
    if octets[0] == 0 || octets[0] == 127 || octets[0] >= 224 {
        return false;
    }
    !ip.is_unspecified() && !ip.is_loopback() && !ip.is_broadcast() && !ip.is_multicast()
}

pub(crate) fn ipv6_is_shareable(ip: &std::net::Ipv6Addr) -> bool {
    if ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() {
        return false;
    }
    let segments = ip.segments();
    // Exclude link-local fe80::/10
    if (segments[0] & 0xffc0) == 0xfe80 {
        return false;
    }
    // Exclude IPv4-mapped ::ffff:0:0/96
    if segments[0] == 0
        && segments[1] == 0
        && segments[2] == 0
        && segments[3] == 0
        && segments[4] == 0
        && segments[5] == 0xffff
    {
        return false;
    }
    // Exclude documentation and benchmarking prefixes
    if segments[0] == 0x2001 && segments[1] == 0x0db8 {
        return false;
    }
    if segments[0] == 0x0100 && segments[1] == 0 {
        return false;
    }
    // Allow Global Unicast (2000::/3, e.g. 2409:: / 240e:: / 2600::) and Unique Local Addresses (fc00::/7, e.g. fd00::)
    let first = segments[0];
    let is_gua = (first & 0xe000) == 0x2000;
    let is_ula = (first & 0xfe00) == 0xfc00;
    is_gua || is_ula
}

fn network_ip_rank(text: &str) -> u8 {
    if let Ok(ip4) = text.parse::<std::net::Ipv4Addr>() {
        if !ipv4_is_shareable(&ip4) {
            9
        } else if ip4.is_private() {
            0
        } else if ip4.is_link_local() {
            3
        } else {
            2
        }
    } else if let Ok(ip6) = text.parse::<std::net::Ipv6Addr>() {
        if !ipv6_is_shareable(&ip6) {
            9
        } else {
            1
        }
    } else {
        9
    }
}

pub(crate) fn collect_ipv4_literals(bytes: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let mut out = Vec::new();
    let mut broadcast_ips = std::collections::HashSet::<std::net::Ipv4Addr>::new();
    let mut last_ip: Option<std::net::Ipv4Addr> = None;
    let mut structured_found = false;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        let tokens: Vec<&str> = line.split_whitespace().collect();

        // 记录 Linux `brd <ip>` / macOS `broadcast <ip>` 标记的广播地址
        for pair in tokens.windows(2) {
            let key = pair[0].to_ascii_lowercase();
            if key == "brd" || key == "broadcast" {
                let candidate = pair[1].trim_matches(|c: char| !c.is_ascii_digit() && c != '.');
                if let Ok(ip) = candidate.parse::<std::net::Ipv4Addr>() {
                    broadcast_ips.insert(ip);
                }
            }
        }

        // Linux `ip -o addr`: `... inet 10.126.126.50/24 brd 10.126.126.255 ...`
        // macOS `ifconfig`: `inet 10.126.126.50 netmask 0xffffff00 broadcast 10.126.126.255`
        if let Some(pos) = tokens.iter().position(|t| *t == "inet") {
            if let Some(addr_tok) = tokens.get(pos + 1) {
                let (ip_str, prefix_opt) = match addr_tok.split_once('/') {
                    Some((ip_part, p_part)) => (ip_part, p_part.parse::<u8>().ok()),
                    None => (*addr_tok, None),
                };
                if let Ok(ip) = ip_str.parse::<std::net::Ipv4Addr>() {
                    structured_found = true;
                    let mut prefix = prefix_opt;
                    if prefix.is_none() {
                        if let Some(nm_pos) = tokens.iter().position(|t| *t == "netmask") {
                            if let Some(nm_tok) = tokens.get(nm_pos + 1) {
                                if let Some(hex) = nm_tok
                                    .strip_prefix("0x")
                                    .or_else(|| nm_tok.strip_prefix("0X"))
                                {
                                    if let Ok(bits) = u32::from_str_radix(hex, 16) {
                                        prefix = crate::cidr_host::ipv4_mask_to_prefix(
                                            std::net::Ipv4Addr::from(bits),
                                        );
                                    }
                                } else if let Ok(mask_ip) = nm_tok.parse::<std::net::Ipv4Addr>() {
                                    prefix = crate::cidr_host::ipv4_mask_to_prefix(mask_ip);
                                }
                            }
                        }
                    }
                    let is_bcast =
                        prefix.is_some_and(|p| crate::cidr_host::is_ipv4_subnet_broadcast(ip, p));
                    if ipv4_is_shareable(&ip) && !is_bcast {
                        let rendered = ip.to_string();
                        if !out.contains(&rendered) {
                            out.push(rendered);
                        }
                    }
                    last_ip = Some(ip);
                    continue;
                }
            }
        }

        // Windows `ipconfig` 子网掩码行：校验上一条 IPv4 是否为定向广播地址
        if lower.contains("subnet mask") || line.contains("子网掩码") {
            if let (Some(prev), Some(mask_tok)) = (last_ip.take(), tokens.last()) {
                if let Ok(mask_ip) = mask_tok.parse::<std::net::Ipv4Addr>() {
                    if let Some(prefix) = crate::cidr_host::ipv4_mask_to_prefix(mask_ip) {
                        if crate::cidr_host::is_ipv4_subnet_broadcast(prev, prefix) {
                            broadcast_ips.insert(prev);
                        }
                    }
                }
            }
            continue;
        }
        if lower.contains("default gateway")
            || line.contains("默认网关")
            || lower.contains("dhcp")
            || lower.contains("dns server")
            || line.contains("dns 服务器")
        {
            continue;
        }

        if let Some(colon_rhs) = line.rsplit(':').next() {
            let trimmed = colon_rhs.trim();
            if let Ok(ip) = trimmed.parse::<std::net::Ipv4Addr>() {
                structured_found = true;
                if ipv4_is_shareable(&ip) {
                    let rendered = ip.to_string();
                    if !out.contains(&rendered) {
                        out.push(rendered);
                    }
                }
                last_ip = Some(ip);
            }
        }
    }

    if !structured_found {
        let mut index = 0;
        while index < bytes.len() {
            if !bytes[index].is_ascii_digit() {
                index += 1;
                continue;
            }
            let start = index;
            let mut dots = 0;
            let mut octet_len = 0;
            let mut ok = true;
            while index < bytes.len() {
                let byte = bytes[index];
                if byte.is_ascii_digit() {
                    octet_len += 1;
                    if octet_len > 3 {
                        ok = false;
                    }
                    index += 1;
                } else if byte == b'.' && dots < 3 && octet_len > 0 {
                    dots += 1;
                    octet_len = 0;
                    index += 1;
                } else {
                    break;
                }
            }
            if ok && dots == 3 && octet_len > 0 {
                let bounded = (start == 0 || !bytes[start - 1].is_ascii_digit())
                    && (index >= bytes.len() || !bytes[index].is_ascii_digit());
                if bounded {
                    if let Ok(ip_str) = std::str::from_utf8(&bytes[start..index]) {
                        if let Ok(ip) = ip_str.parse::<std::net::Ipv4Addr>() {
                            if ipv4_is_shareable(&ip) {
                                let rendered = ip.to_string();
                                if !out.contains(&rendered) {
                                    out.push(rendered);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    out.retain(|item| {
        item.parse::<std::net::Ipv4Addr>()
            .map(|ip| !broadcast_ips.contains(&ip))
            .unwrap_or(true)
    });
    out
}

pub(crate) fn collect_ipv6_literals(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let text = String::from_utf8_lossy(bytes);
    for token in text.split_whitespace() {
        let trimmed = token
            .trim_matches(|c: char| !c.is_ascii_hexdigit() && c != ':' && c != '%' && c != '/')
            .trim();
        let candidate = if let Some((head, _)) = trimmed.split_once('%') {
            head
        } else {
            trimmed
        };
        let candidate = if let Some((head, _)) = candidate.split_once('/') {
            head
        } else {
            candidate
        };
        if candidate.contains(':') {
            if let Ok(ip) = candidate.parse::<std::net::Ipv6Addr>() {
                if ipv6_is_shareable(&ip) {
                    let rendered = ip.to_string();
                    if !out.contains(&rendered) {
                        out.push(rendered);
                    }
                }
            }
        }
    }
    out
}

fn interface_network_blob() -> Vec<u8> {
    #[cfg(windows)]
    {
        windows_ipconfig_bytes()
    }
    #[cfg(target_os = "macos")]
    {
        mac_ifconfig_bytes()
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        linux_ip_addr_bytes()
    }
}

#[cfg(target_os = "macos")]
fn mac_ifconfig_bytes() -> Vec<u8> {
    let mut child = match std::process::Command::new("ifconfig")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return Vec::new(),
    };
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < std::time::Duration::from_millis(1500) => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Vec::new();
            }
        }
    }
    child
        .wait_with_output()
        .map(|output| output.stdout)
        .unwrap_or_default()
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn linux_ip_addr_bytes() -> Vec<u8> {
    let child = std::process::Command::new("ip")
        .args(["-o", "addr"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(_) => match std::process::Command::new("ifconfig")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        },
    };
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < std::time::Duration::from_millis(1500) => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Vec::new();
            }
        }
    }
    child
        .wait_with_output()
        .map(|output| output.stdout)
        .unwrap_or_default()
}

#[cfg(windows)]
fn windows_ipconfig_bytes() -> Vec<u8> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = match std::process::Command::new("ipconfig")
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return Vec::new(),
    };
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < std::time::Duration::from_millis(1500) => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Vec::new();
            }
        }
    }
    child
        .wait_with_output()
        .map(|output| output.stdout)
        .unwrap_or_default()
}

fn apply_remote_auth(state: &crate::AppState, no_token: bool) {
    if no_token {
        state
            .token_optional
            .store(true, std::sync::atomic::Ordering::Relaxed);
        state
            .enforce_token
            .store(false, std::sync::atomic::Ordering::Relaxed);
    } else {
        state
            .token_optional
            .store(false, std::sync::atomic::Ordering::Relaxed);
        state
            .enforce_token
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

fn restore_remote_auth(state: &crate::AppState) {
    state
        .token_optional
        .store(false, std::sync::atomic::Ordering::Relaxed);
    state.enforce_token.store(
        state.initial_enforce_token,
        std::sync::atomic::Ordering::Relaxed,
    );
}

pub(crate) fn bind_listener(
    addr: std::net::SocketAddr,
    only_v6: bool,
) -> std::io::Result<tokio::net::TcpListener> {
    let domain = if addr.is_ipv4() {
        socket2::Domain::IPV4
    } else {
        socket2::Domain::IPV6
    };
    let socket = socket2::Socket::new(domain, socket2::Type::STREAM, Some(socket2::Protocol::TCP))?;
    // 允许地址复用（消除 TIME_WAIT 状态导致原地重启交接时的端口冲突）
    let _ = socket.set_reuse_address(true);
    #[cfg(all(unix, not(target_os = "solaris")))]
    let _ = socket.set_reuse_port(true);
    // Windows defaults IPV6_V6ONLY to 0, so a `[::]` socket also claims
    // `0.0.0.0` and can leave the IPv4 listener accepting only this PC.
    // Keep the two stacks on separate sockets.
    if only_v6 {
        socket.set_only_v6(true)?;
    }
    socket.set_nonblocking(true)?;
    socket.bind(&socket2::SockAddr::from(addr))?;
    socket.listen(1024)?;
    let listener: std::net::TcpListener = socket.into();
    tokio::net::TcpListener::from_std(listener)
}

async fn open_listeners(
    host: &str,
    port: u16,
) -> Result<(tokio::net::TcpListener, Option<tokio::net::TcpListener>), String> {
    if let Ok(crate::cidr_host::HostBindSpec::Cidrs(cidrs)) =
        crate::cidr_host::HostBindSpec::parse(host)
    {
        let targets = crate::cidr_host::HostBindSpec::Cidrs(cidrs).bind_targets();
        if let Some(v4_ip) = targets.v4 {
            let v4 = std::net::SocketAddr::from((v4_ip, port));
            let primary = bind_listener(v4, false)
                .map_err(|err| format!("failed to listen on {host}:{port}: {err}"))?;
            let secondary = if let Some(v6_ip) = targets.v6 {
                let v6 = std::net::SocketAddr::from((v6_ip, port));
                match bind_listener(v6, true) {
                    Ok(listener) => {
                        tracing::info!(%v6, "temporary remote access (CIDR): IPv6 listener active");
                        Some(listener)
                    }
                    Err(err) => {
                        tracing::warn!(%v6, %err, "temporary remote access (CIDR): IPv6 bind failed");
                        None
                    }
                }
            } else {
                None
            };
            return Ok((primary, secondary));
        }
        if let Some(v6_ip) = targets.v6 {
            let v6 = std::net::SocketAddr::from((v6_ip, port));
            let primary = bind_listener(v6, true)
                .map_err(|err| format!("failed to listen on {host}:{port}: {err}"))?;
            return Ok((primary, None));
        }
        return Err(format!("invalid CIDR host '{host}'"));
    }
    if host == "0.0.0.0" {
        let v4 = std::net::SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, port));
        let primary = bind_listener(v4, false)
            .map_err(|err| format!("failed to listen on {host}:{port}: {err}"))?;
        let v6 = std::net::SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, port));
        let secondary = match bind_listener(v6, true) {
            Ok(listener) => {
                tracing::info!(%v6, "temporary remote access: IPv6 listener active");
                Some(listener)
            }
            Err(err) => {
                tracing::warn!(%v6, %err, "temporary remote access: IPv6 bind failed (IPv4 only)");
                None
            }
        };
        ensure_unspecified(&primary, host)?;
        return Ok((primary, secondary));
    }
    if host == "::" || host == "[::]" {
        let v6 = std::net::SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, port));
        let primary = bind_listener(v6, true)
            .map_err(|err| format!("failed to listen on {host}:{port}: {err}"))?;
        let v4 = std::net::SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, port));
        let secondary = match bind_listener(v4, false) {
            Ok(listener) => {
                tracing::info!(%v4, "temporary remote access: IPv4 listener active");
                Some(listener)
            }
            Err(err) => {
                tracing::warn!(%v4, %err, "temporary remote access: IPv4 bind failed");
                None
            }
        };
        ensure_unspecified(&primary, host)?;
        return Ok((primary, secondary));
    }
    if let Ok(addr) = format!("{host}:{port}").parse::<std::net::SocketAddr>() {
        let primary = bind_listener(addr, addr.is_ipv6())
            .map_err(|err| format!("failed to listen on {host}:{port}: {err}"))?;
        return Ok((primary, None));
    }
    match tokio::net::TcpListener::bind(format!("{host}:{port}")).await {
        Ok(listener) => Ok((listener, None)),
        Err(err) => Err(format!("failed to listen on {host}:{port}: {err}")),
    }
}

fn ensure_unspecified(listener: &tokio::net::TcpListener, host: &str) -> Result<(), String> {
    let bound = listener
        .local_addr()
        .map_err(|err| format!("failed to read listener address: {err}"))?;
    if bound.ip().is_loopback() {
        return Err(format!(
            "listener for {host} came up on {bound}, which other devices cannot open"
        ));
    }
    tracing::info!(%bound, "temporary remote access listening");
    Ok(())
}

fn take_extra_remote(state: &crate::AppState) -> Option<crate::ExtraRemoteBind> {
    state
        .extra_remote
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .take()
}

async fn with_firewall(mut status: RemoteAccessStatus) -> RemoteAccessStatus {
    if status.active && !is_loopback_host(&status.host) {
        status.firewall = inbound_firewall_status().await;
    }
    status
}

async fn inbound_firewall_status() -> Option<String> {
    #[cfg(all(windows, not(test)))]
    {
        if FIREWALL_ALLOWED.load(std::sync::atomic::Ordering::Relaxed) {
            return Some("allowed".to_string());
        }
        let status = tokio::task::spawn_blocking(windows_firewall_status)
            .await
            .ok()
            .flatten();
        if status.as_deref() == Some("allowed") {
            FIREWALL_ALLOWED.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        return status;
    }
    #[cfg(not(all(windows, not(test))))]
    {
        None
    }
}

#[cfg(all(windows, not(test)))]
static FIREWALL_ALLOWED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(all(windows, not(test)))]
static FIREWALL_PROMPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(all(windows, not(test)))]
fn windows_firewall_status() -> Option<String> {
    let exe = current_exe_path()?;
    if firewall_rule_matches(&exe) {
        return Some("allowed".to_string());
    }
    if try_add_firewall_rule(&exe) && firewall_rule_matches(&exe) {
        return Some("allowed".to_string());
    }
    if !FIREWALL_PROMPTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        let _ = spawn_elevated_firewall_rule(&exe);
    }
    Some("prompt".to_string())
}

#[cfg(all(windows, not(test)))]
fn current_exe_path() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let text = exe.display().to_string();
    let text = text.trim_start_matches(r"\\?\").trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

#[cfg(all(windows, not(test)))]
fn firewall_rule_matches(exe: &str) -> bool {
    let Some(text) = netsh_text(&[
        "advfirewall",
        "firewall",
        "show",
        "rule",
        "name=JeikCode",
        "verbose",
    ]) else {
        return false;
    };
    let folded = text.to_ascii_lowercase();
    folded.contains(&exe.to_ascii_lowercase())
        && (folded.contains("allow") || folded.contains("允许"))
}

#[cfg(all(windows, not(test)))]
fn try_add_firewall_rule(exe: &str) -> bool {
    netsh_status(&[
        "advfirewall",
        "firewall",
        "add",
        "rule",
        "name=JeikCode",
        "dir=in",
        "action=allow",
        &format!("program={exe}"),
        "enable=yes",
        "profile=any",
    ])
}

#[cfg(all(windows, not(test)))]
fn spawn_elevated_firewall_rule(exe: &str) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let path = std::env::temp_dir().join("jeikcode-firewall.ps1");
    let escaped = exe.replace('\'', "''");
    let body = format!(
        "netsh advfirewall firewall delete rule name=JeikCode | Out-Null\r\nnetsh advfirewall firewall add rule name=JeikCode dir=in action=allow program='{escaped}' enable=yes profile=any\r\n"
    );
    if std::fs::write(&path, body).is_err() {
        return false;
    }
    let script = path.display().to_string().replace('\'', "''");
    let launch = format!(
        "Start-Process powershell -Verb RunAs -WindowStyle Hidden -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File','{script}'"
    );
    std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &launch])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .is_ok()
}

#[cfg(all(windows, not(test)))]
fn netsh_text(args: &[&str]) -> Option<String> {
    let mut child = netsh_command(args).spawn().ok()?;
    if !wait_child(&mut child, std::time::Duration::from_millis(1500)) {
        return None;
    }
    let output = child.wait_with_output().ok()?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    Some(text)
}

#[cfg(all(windows, not(test)))]
fn netsh_status(args: &[&str]) -> bool {
    let mut child = match netsh_command(args).spawn() {
        Ok(child) => child,
        Err(_) => return false,
    };
    if !wait_child(&mut child, std::time::Duration::from_millis(1500)) {
        return false;
    }
    child.wait().map(|status| status.success()).unwrap_or(false)
}

#[cfg(all(windows, not(test)))]
fn netsh_command(args: &[&str]) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = std::process::Command::new("netsh");
    command
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    command
}

#[cfg(all(windows, not(test)))]
fn wait_child(child: &mut std::process::Child, limit: std::time::Duration) -> bool {
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if started.elapsed() < limit => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct WebuiListenPref {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    host: Option<String>,
    port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token: Option<String>,
}

fn webui_listen_pref_path() -> std::path::PathBuf {
    jeikcode_config::config::Config::config_dir()
        .join("runtime")
        .join("webui-listen.json")
}

fn legacy_webui_listen_pref_path() -> std::path::PathBuf {
    jeikcode_config::config::Config::config_dir().join("webui-listen.json")
}

fn load_webui_listen_pref() -> Option<WebuiListenPref> {
    let path = webui_listen_pref_path();
    let text = std::fs::read_to_string(&path)
        .or_else(|_| std::fs::read_to_string(legacy_webui_listen_pref_path()))
        .ok()?;
    let root = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    let obj = root.as_object()?;
    // Field-wise read so one malformed value cannot discard the saved token or
    // host on the next write (which would lock remote clients out after reload).
    let port = obj
        .get("port")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| u16::try_from(value).ok())
        .filter(|port| *port != 0)?;
    Some(WebuiListenPref {
        host: obj
            .get("host")
            .and_then(serde_json::Value::as_str)
            .filter(|host| !host.trim().is_empty())
            .map(str::to_string),
        port,
        token: obj
            .get("token")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
    })
}

fn saved_listen_port() -> Option<u16> {
    load_webui_listen_pref()
        .map(|pref| pref.port)
        .filter(|port| *port != 0)
}

pub(crate) fn saved_listen_token() -> Option<String> {
    load_webui_listen_pref()
        .and_then(|pref| pref.token)
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

/// Write the next desktop launch. `token: None` keeps the token already on disk.
pub(crate) fn save_webui_listen_pref(
    host: Option<String>,
    port: u16,
    token: Option<String>,
) -> Result<(), String> {
    if port == 0 {
        return Err("port must be 1-65535".to_string());
    }
    let path = webui_listen_pref_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    }
    let mut pref = load_webui_listen_pref().unwrap_or(WebuiListenPref {
        host: None,
        port,
        token: None,
    });
    pref.port = port;
    if let Some(h) = host {
        let trimmed = h.trim();
        if !trimmed.is_empty() {
            pref.host = Some(trimmed.to_string());
        }
    }
    if token.is_some() {
        pref.token = token;
    }
    let body = serde_json::to_string_pretty(&pref).map_err(|err| err.to_string())?;
    // Contains the access token: atomic replace, user-only permissions.
    jeikcode_capabilities::fs::atomic_write(&path, body.as_bytes(), 0o600)
        .map_err(|err| err.to_string())
}

/// The running socket stays as it is. A matching port registers the token now.
/// A different port is only remembered for the next `0.0.0.0` start.
/// Checking "no token" changes this process and is not written down.
fn apply_launch_settings(
    state: &crate::AppState,
    body: &RemoteAccessBody,
) -> Result<RemoteAccessStatus, String> {
    if body.port == 0 {
        return Err("port must be 1-65535".to_string());
    }
    let target_host = body.host.trim();
    if !target_host.is_empty() {
        crate::cidr_host::HostBindSpec::parse(target_host)?;
    }
    let host_opt = if !target_host.is_empty() {
        Some(target_host.to_string())
    } else {
        None
    };
    let port_changed = body.port != state.bind_port;
    let host_changed =
        !target_host.is_empty() && !target_host.eq_ignore_ascii_case(&state.bind_host);

    if body.no_token {
        if !port_changed && !host_changed {
            apply_remote_auth(state, true);
            if !state.ephemeral_remote_state && !cfg!(test) {
                let _ = jeikcode_updater::sync_host_service_on_restart(
                    state.bind_port,
                    Some(&state.bind_host),
                    Some(state.bind_port),
                    None,
                    Some(true),
                );
            }
        } else {
            save_webui_listen_pref(host_opt, body.port, None)?;
            apply_remote_auth(state, true);
        }
    } else {
        let token = body.token.trim();
        let token = if token.is_empty() {
            state
                .webui_tokens
                .display()
                .unwrap_or_else(|| state.webui_tokens.mint())
        } else {
            token.to_string()
        };
        if !port_changed && !host_changed {
            if !state.webui_tokens.replace(&token) {
                return Err("token is empty".to_string());
            }
            apply_remote_auth(state, false);
            if !state.ephemeral_remote_state && !cfg!(test) {
                let _ = jeikcode_updater::sync_host_service_on_restart(
                    state.bind_port,
                    Some(&state.bind_host),
                    Some(state.bind_port),
                    Some(&token),
                    Some(false),
                );
            }
        }
        save_webui_listen_pref(host_opt, body.port, Some(token))?;
    }
    let mut status = remote_status(state, None);
    if port_changed || host_changed {
        if port_changed {
            status.next_port = Some(body.port);
        }
        if host_changed {
            status.next_host = Some(body.host.clone());
        }
        if !body.no_token {
            if let Some(pref) = load_webui_listen_pref() {
                status.token = pref.token;
            }
        }
    }
    Ok(status)
}

/// GET /api/remote-access — current temporary listener, if one is open.
pub(crate) async fn get_remote_access(State(state): State<AppState>) -> impl IntoResponse {
    let extra_open = state
        .extra_remote
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .is_some();
    let status = remote_status_with_activity(&state, None).await;
    if extra_open {
        Json(with_firewall(status).await).into_response()
    } else {
        Json(status).into_response()
    }
}

/// Axum route entrypoint capturing whether the caller connected over TLS so
/// token-rotation `Set-Cookie` carries `Secure` accurately.
pub(crate) async fn post_remote_access_route(
    State(state): State<AppState>,
    req_tls: Option<axum::Extension<crate::tls_server::IsTlsConnection>>,
    Json(body): Json<RemoteAccessBody>,
) -> axum::response::Response {
    let is_tls = req_tls.is_some_and(|ext| ext.0 .0);
    post_remote_access_with_tls(state, body, is_tls).await
}

/// POST /api/remote-access — open or close an extra listen address.
///
/// The desktop and local WebUI stay on their original port. This binds a
/// second listener (default `0.0.0.0:4096`) so a phone on the LAN can connect
/// without restarting the process.
pub(crate) async fn post_remote_access(
    State(state): State<AppState>,
    Json(body): Json<RemoteAccessBody>,
) -> impl IntoResponse {
    post_remote_access_with_tls(state, body, false).await
}

async fn post_remote_access_with_tls(
    state: AppState,
    body: RemoteAccessBody,
    is_tls: bool,
) -> axum::response::Response {
    if state.ephemeral_remote_state {
        return json_error(
            axum::http::StatusCode::BAD_REQUEST,
            "temporary WebUI window: settings are preview-only; start the backend service to save remote-access settings",
        )
        .into_response();
    }
    if body.cancel_pending_restart {
        cancel_pending_restart();
        let status = remote_status_with_activity(&state, None).await;
        crate::publish_global(crate::GlobalWireEvent::RemoteAccessUpdated {
            status: status.clone(),
        });
        return Json(status).into_response();
    }
    // Remote-access is a privilege expansion: it must never turn a loopback/no-token
    // daemon into a network-reachable/no-token daemon. Explicit `serve --no-token`
    // startup semantics remain unchanged; this only constrains the runtime expansion API.
    if body.no_token {
        let already_unauthenticated_remote = !state.initial_enforce_token
            && !crate::auth_token::is_loopback_bind_host(&state.bind_host);
        if !already_unauthenticated_remote {
            let target = body.host.trim();
            let affected_host = if body.apply_launch && !body.restart && target.is_empty() {
                state.bind_host.as_str()
            } else if !target.is_empty() {
                target
            } else {
                state.bind_host.as_str()
            };
            if !crate::auth_token::is_loopback_bind_host(affected_host) {
                return json_error(
                    axum::http::StatusCode::BAD_REQUEST,
                    "non-loopback remote access requires an access token",
                )
                .into_response();
            }
        }
    }
    if body.apply_launch {
        let should_restart = body.restart;
        let restart_when_idle = body.restart_when_idle;
        let old_port = state.bind_port;
        let restart_host = body.host.trim().to_string();
        let restart_port = body.port;
        let port_changed = restart_port != state.bind_port;
        let host_changed =
            !restart_host.is_empty() && !restart_host.eq_ignore_ascii_case(&state.bind_host);
        let no_token = body.no_token;
        return match apply_launch_settings(&state, &body) {
            Ok(mut status) => {
                let effective_host = if restart_host.is_empty() {
                    state.bind_host.clone()
                } else {
                    restart_host.clone()
                };
                let host_changed_tls = !effective_host.eq_ignore_ascii_case(&state.bind_host);
                let handled = apply_protocol_selection(
                    &state,
                    &body,
                    effective_host,
                    state.bind_port,
                    host_changed_tls,
                    !should_restart && !restart_when_idle,
                );
                if handled {
                    status = build_remote_status(&state, status.token.clone());
                } else {
                    crate::publish_global(crate::GlobalWireEvent::RemoteAccessUpdated {
                        status: status.clone(),
                    });
                }

                let active_count = state.active_chats.active_session_ids().await.len();
                status.active_session_count = active_count;

                let effective_token = status.token.clone().or_else(|| {
                    let t = body.token.trim();
                    (!t.is_empty()).then(|| t.to_string())
                });

                if should_restart {
                    cancel_pending_restart();
                    status.pending_restart = false;
                    spawn_graceful_restart(
                        state.shutdown_tx.clone(),
                        old_port,
                        restart_host,
                        restart_port,
                        effective_token,
                        no_token,
                    );
                } else if restart_when_idle {
                    if active_count == 0 {
                        cancel_pending_restart();
                        status.pending_restart = false;
                        spawn_graceful_restart(
                            state.shutdown_tx.clone(),
                            old_port,
                            restart_host,
                            restart_port,
                            effective_token,
                            no_token,
                        );
                    } else {
                        let active_chats = state.active_chats.clone();
                        let shutdown_tx = state.shutdown_tx.clone();
                        let wait_task = tokio::spawn(async move {
                            loop {
                                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                                if !is_pending_restart() {
                                    return;
                                }
                                if active_chats.active_session_ids().await.is_empty() {
                                    PENDING_RESTART_ACTIVE
                                        .store(false, std::sync::atomic::Ordering::Relaxed);
                                    spawn_graceful_restart(
                                        shutdown_tx,
                                        old_port,
                                        restart_host,
                                        restart_port,
                                        effective_token,
                                        no_token,
                                    );
                                    return;
                                }
                            }
                        });
                        set_pending_restart_task(Some(wait_task.abort_handle()));
                        status.pending_restart = true;
                        crate::publish_global(crate::GlobalWireEvent::RemoteAccessUpdated {
                            status: status.clone(),
                        });
                    }
                }

                let mut resp = Json(status.clone()).into_response();
                // 发起 Token 热更新的当前窗口/标签页立即拿到新会话 Cookie，避免把自己锁死；
                // 其他所有设备/旧标签页/旧 SSE 仍会立即 401 并进入全屏锁定页。
                if !no_token
                    && !port_changed
                    && !host_changed
                    && !should_restart
                    && !restart_when_idle
                {
                    if let Some(ref tok) = status.token {
                        let cookie =
                            crate::auth_token::build_browser_session_cookie(&state, tok, is_tls);
                        if let Ok(value) = axum::http::HeaderValue::from_str(&cookie) {
                            resp.headers_mut()
                                .insert(axum::http::header::SET_COOKIE, value);
                        }
                    }
                }
                resp
            }
            Err(err) => json_error(axum::http::StatusCode::BAD_REQUEST, err).into_response(),
        };
    }
    if body.stop {
        if let Some(prev) = take_extra_remote(&state) {
            prev.abort_all();
        }
        restore_remote_auth(&state);
        let status = remote_status(&state, None);
        crate::publish_global(crate::GlobalWireEvent::RemoteAccessUpdated {
            status: status.clone(),
        });
        return Json(status).into_response();
    }

    let host = body.host.trim().to_string();
    if let Err(err) = crate::cidr_host::HostBindSpec::parse(&host) {
        return json_error(axum::http::StatusCode::BAD_REQUEST, err).into_response();
    }
    if body.port == 0 {
        return json_error(axum::http::StatusCode::BAD_REQUEST, "port must be 1-65535")
            .into_response();
    }

    let minted = if body.no_token {
        None
    } else {
        let token = body.token.trim();
        if token.is_empty() {
            Some(state.webui_tokens.mint())
        } else if state.webui_tokens.register(token) {
            Some(token.to_string())
        } else {
            return json_error(axum::http::StatusCode::BAD_REQUEST, "token is empty")
                .into_response();
        }
    };

    let same_as_primary =
        host.eq_ignore_ascii_case(&state.bind_host) && body.port == state.bind_port;
    if same_as_primary {
        apply_remote_auth(&state, body.no_token);
        return Json(with_firewall(remote_status(&state, minted)).await).into_response();
    }

    // Same host and port: update the token only. Drop the mutex before
    // `remote_status` — it locks `extra_remote` again, and a std mutex does
    // not allow that on the same thread.
    let reused = {
        let mut guard = state
            .extra_remote
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if let Some(bind) = guard.as_mut() {
            if bind.host == host && bind.port == body.port {
                bind.token = minted.clone();
                true
            } else {
                false
            }
        } else {
            false
        }
    };
    if reused {
        apply_remote_auth(&state, body.no_token);
        return Json(with_firewall(remote_status(&state, minted)).await).into_response();
    }

    let Some(router) = state.http_router.get().cloned() else {
        return json_error(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "server is still starting",
        )
        .into_response();
    };

    // A different port is bound first, so a failed Apply keeps the listener
    // that is already open. The same port has to be released before the new
    // socket can take it; Windows often needs a moment after the abort.
    let previous_port = {
        let guard = state
            .extra_remote
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        guard.as_ref().map(|bind| bind.port)
    };
    let same_port = previous_port == Some(body.port);
    if same_port {
        if let Some(prev) = take_extra_remote(&state) {
            prev.abort_all();
            tokio::task::yield_now().await;
        }
    }

    let opened = match open_listeners(&host, body.port).await {
        Ok(listeners) => Ok(listeners),
        Err(err) if same_port => {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            match open_listeners(&host, body.port).await {
                Ok(listeners) => Ok(listeners),
                Err(_) => Err(err),
            }
        }
        Err(err) => Err(err),
    };
    let (primary_listener, secondary_listener) = match opened {
        Ok(listeners) => listeners,
        Err(err) => {
            if same_port {
                restore_remote_auth(&state);
            }
            return json_error(axum::http::StatusCode::CONFLICT, err).into_response();
        }
    };

    if !same_port {
        if let Some(prev) = take_extra_remote(&state) {
            prev.abort_all();
        }
    }

    let extra_allowed_cidrs = crate::cidr_host::compile_allowlist(&host).map(std::sync::Arc::new);
    let mut aborts = Vec::new();
    let router_primary = router.clone();
    let tls_primary = state.live_tls.clone();
    let cidrs_primary = extra_allowed_cidrs.clone();
    let task_primary = tokio::spawn(async move {
        if let Err(err) = crate::tls_server::serve_listener_with_tls_and_cidrs(
            primary_listener,
            router_primary,
            tls_primary,
            None,
            cidrs_primary,
        )
        .await
        {
            tracing::error!(?err, "temporary remote listener stopped");
        }
    });
    aborts.push(task_primary.abort_handle());

    if let Some(secondary) = secondary_listener {
        let router_secondary = router.clone();
        let tls_secondary = state.live_tls.clone();
        let cidrs_secondary = extra_allowed_cidrs.clone();
        let task_secondary = tokio::spawn(async move {
            if let Err(err) = crate::tls_server::serve_listener_with_tls_and_cidrs(
                secondary,
                router_secondary,
                tls_secondary,
                None,
                cidrs_secondary,
            )
            .await
            {
                tracing::error!(?err, "temporary remote secondary listener stopped");
            }
        });
        aborts.push(task_secondary.abort_handle());
    }

    apply_remote_auth(&state, body.no_token);
    *state
        .extra_remote
        .lock()
        .unwrap_or_else(|err| err.into_inner()) = Some(crate::ExtraRemoteBind {
        host: host.clone(),
        port: body.port,
        aborts,
        token: minted.clone(),
    });

    apply_protocol_selection(&state, &body, host, body.port, false, true);

    let status = with_firewall(remote_status(&state, minted)).await;
    crate::publish_global(crate::GlobalWireEvent::RemoteAccessUpdated {
        status: status.clone(),
    });
    Json(status).into_response()
}

/// 根据请求参数切换 HTTP / HTTPS 协议或触发证书申请/解析任务，返回是否已更新协议状态。
fn apply_protocol_selection(
    state: &crate::AppState,
    body: &RemoteAccessBody,
    effective_host: String,
    effective_port: u16,
    host_changed: bool,
    allow_provision: bool,
) -> bool {
    let Some(protocol) = body.protocol else {
        return false;
    };
    match protocol {
        crate::remote_tls::RemoteAccessProtocol::Http => {
            state.remote_tls.switch_to_http(&state.live_tls);
            let status = build_remote_status(state, None);
            crate::publish_global(crate::GlobalWireEvent::RemoteAccessUpdated { status });
        }
        crate::remote_tls::RemoteAccessProtocol::Https => {
            let mode = body
                .tls_mode
                .unwrap_or_else(|| state.remote_tls.snapshot().mode);
            if state.remote_tls.same_ready_target(
                mode,
                body.tls_domain.as_deref(),
                body.tls_cert_path.as_deref(),
                body.tls_key_path.as_deref(),
                host_changed,
            ) {
                let _ = state
                    .remote_tls
                    .ensure_https_active_from_disk(&state.live_tls);
                let status = build_remote_status(state, None);
                crate::publish_global(crate::GlobalWireEvent::RemoteAccessUpdated { status });
            } else if allow_provision {
                crate::remote_tls::start_provisioning(
                    state.clone(),
                    mode,
                    body.tls_domain.clone(),
                    body.tls_cert_path.clone(),
                    body.tls_key_path.clone(),
                    effective_host,
                    effective_port,
                );
            }
        }
    }
    true
}

/// POST /api/remote-access/tls/cancel — 停止当前正在执行的 HTTPS 证书申请并广播状态。
pub(crate) async fn post_remote_tls_cancel(
    State(state): State<crate::AppState>,
) -> impl IntoResponse {
    crate::remote_tls::cancel_provisioning(&state);
    let status = remote_status(&state, None);
    Json(status).into_response()
}

/// POST /api/remote-access/tls/retry — 覆盖旧日志并重新触发当前配置的 HTTPS 证书申请。
pub(crate) async fn post_remote_tls_retry(
    State(state): State<crate::AppState>,
) -> impl IntoResponse {
    if state.ephemeral_remote_state {
        return json_error(
            axum::http::StatusCode::BAD_REQUEST,
            "temporary WebUI window: settings are preview-only; start the backend service to issue certificates",
        )
        .into_response();
    }
    let (bind_host, bind_port) = {
        let extra = state.extra_remote.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(bind) = extra.as_ref() {
            (bind.host.clone(), bind.port)
        } else {
            (state.bind_host.clone(), state.bind_port)
        }
    };
    crate::remote_tls::retry_provisioning(state.clone(), bind_host, bind_port);
    let status = remote_status(&state, None);
    Json(status).into_response()
}

#[derive(Debug, Clone)]
pub(crate) struct OrphanProcessInfo {
    pub pid: u32,
    pub name: String,
    pub path: Option<String>,
    pub reason: String,
}

/// 判定某进程条目是否属于当前进程自身、当前线程组（TGID）或任意内核/用户态线程。
///
/// Linux 上 `sysinfo` 会把 `/proc/<TGID>/task/<TID>` 作为独立条目录入 `sys.processes()`，
/// 对线程 TID 调用 `kill()` 会向整个线程组发送 SIGKILL 导致自身秒退（Issue #88）。
fn is_protected_process_entry(
    pid_u32: u32,
    is_thread: bool,
    exe_canon: Option<&std::path::Path>,
    parent_pid: Option<u32>,
    my_pid: Option<u32>,
    self_task_pids: &std::collections::HashSet<u32>,
    current_exe_canon: Option<&std::path::Path>,
) -> bool {
    if is_thread {
        return true;
    }
    if my_pid.is_some_and(|mine| mine == pid_u32) || self_task_pids.contains(&pid_u32) {
        return true;
    }
    if my_pid.is_some_and(|mine| parent_pid == Some(mine)) {
        return true;
    }
    if let (Some(target_exe), Some(self_exe)) = (exe_canon, current_exe_canon) {
        if target_exe == self_exe {
            return true;
        }
    }
    false
}

fn canonical_exe_or_raw(path: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    path.map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()))
}

fn collect_self_task_pids(sys: &sysinfo::System) -> std::collections::HashSet<u32> {
    let mut set = std::collections::HashSet::new();
    let Ok(my_pid) = sysinfo::get_current_pid() else {
        return set;
    };
    set.insert(my_pid.as_u32());
    if let Some(my_proc) = sys.process(my_pid) {
        if let Some(tasks) = my_proc.tasks() {
            for tid in tasks {
                set.insert(tid.as_u32());
            }
        }
    }
    set
}

/// 只有“桌面壳亲自拉起、且宿主已消失”的进程才会被回收。
///
/// 安装路径、进程名、历史品牌名都不参与判定：`~/.local/bin` 是 install.sh /
/// install.ps1 的官方安装目标，绝不能被当成“遗留目录”。
fn orphan_reason(is_desktop_managed: bool, desktop_owner_alive: bool) -> Option<&'static str> {
    (is_desktop_managed && !desktop_owner_alive).then_some("父级桌面壳已退出，脱离托管的孤儿子进程")
}

pub(crate) fn scan_orphaned_desktop_children() -> Vec<OrphanProcessInfo> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::everything(),
    );
    let my_pid = sysinfo::get_current_pid().ok().map(|p| p.as_u32());
    let self_task_pids = collect_self_task_pids(&sys);
    let current_exe_canon = canonical_exe_or_raw(std::env::current_exe().ok().as_deref());
    let mut out = Vec::new();

    for (pid, proc_) in sys.processes() {
        let pid_u32 = pid.as_u32();
        let exe_canon = canonical_exe_or_raw(proc_.exe());
        let parent_pid = proc_.parent().map(|p| p.as_u32());
        if is_protected_process_entry(
            pid_u32,
            proc_.thread_kind().is_some(),
            exe_canon.as_deref(),
            parent_pid,
            my_pid,
            &self_task_pids,
            current_exe_canon.as_deref(),
        ) {
            continue;
        }
        let name = proc_.name().to_string_lossy().to_ascii_lowercase();
        if name.contains("desktop") || name.contains("tauri") {
            continue;
        }

        let is_jeik_family = name.starts_with("jeikcode") || name.starts_with("atomcode");
        if !is_jeik_family {
            continue;
        }

        let exe_path_str = proc_
            .exe()
            .map(|p| p.display().to_string())
            .unwrap_or_default();

        // 所有权证明：桌面壳在 spawn 时写入托管标记与宿主 PID。
        // 仅凭 JEIKCODE_DESKTOP=1 而没有宿主 PID 不足以证明归属，避免误杀用户手动导出的会话。
        let declared_desktop_pid = proc_.environ().iter().find_map(|env_str| {
            let s = env_str.to_string_lossy();
            s.strip_prefix("JEIKCODE_DESKTOP_PID=")
                .and_then(|val| val.trim().parse::<u32>().ok())
                .filter(|pid| *pid > 0)
        });
        let is_desktop_managed = proc_.environ().iter().any(|env_str| {
            let s = env_str.to_string_lossy();
            s.starts_with("JEIKCODE_DESKTOP_MANAGED=1")
                || (s.starts_with("JEIKCODE_DESKTOP=1") && declared_desktop_pid.is_some())
        });

        // 宿主存活判定优先使用桌面壳显式写入的 PID：
        // - PID 仍存在 -> 认为宿主存活，绝不误杀；
        // - PID 已消失 -> 孤儿，可回收；
        // - 老版本未写入 PID 时，才回退到父进程名判定（避免被 reparent 到 init 后误判存活）。
        let desktop_owner_alive = match declared_desktop_pid {
            Some(dpid) => sys.process(sysinfo::Pid::from_u32(dpid)).is_some(),
            None => parent_pid.is_some_and(|ppid| {
                sys.process(sysinfo::Pid::from_u32(ppid))
                    .map(|p| p.name().to_string_lossy().to_ascii_lowercase())
                    .is_some_and(|name| name.contains("desktop") || name.contains("tauri"))
            }),
        };

        if let Some(reason) = orphan_reason(is_desktop_managed, desktop_owner_alive) {
            out.push(OrphanProcessInfo {
                pid: pid_u32,
                name,
                path: if exe_path_str.is_empty() {
                    None
                } else {
                    Some(exe_path_str)
                },
                reason: reason.to_string(),
            });
        }
    }
    out
}

pub(crate) fn reclaim_orphaned_desktop_children() -> usize {
    let orphans = scan_orphaned_desktop_children();
    if orphans.is_empty() {
        return 0;
    }
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::everything(),
    );
    let my_pid = sysinfo::get_current_pid().ok().map(|p| p.as_u32());
    let self_task_pids = collect_self_task_pids(&sys);
    let current_exe_canon = canonical_exe_or_raw(std::env::current_exe().ok().as_deref());
    let mut killed = 0;
    for orphan in orphans {
        if let Some(proc_) = sys.process(Pid::from_u32(orphan.pid)) {
            let exe_canon = canonical_exe_or_raw(proc_.exe());
            let parent_pid = proc_.parent().map(|p| p.as_u32());
            // 二次硬守卫：发信号前再次核对非自身/非线程/非同可执行文件
            if is_protected_process_entry(
                orphan.pid,
                proc_.thread_kind().is_some(),
                exe_canon.as_deref(),
                parent_pid,
                my_pid,
                &self_task_pids,
                current_exe_canon.as_deref(),
            ) {
                continue;
            }
            if proc_.kill() {
                tracing::info!(
                    pid = orphan.pid,
                    name = %orphan.name,
                    path = ?orphan.path,
                    reason = %orphan.reason,
                    "reclaimed orphaned desktop child"
                );
                killed += 1;
            }
        }
    }
    killed
}

fn default_close_action() -> String {
    "ask".to_string()
}

fn default_agent_mode_policy() -> String {
    "memory".to_string()
}

fn default_agent_global_mode() -> String {
    "build".to_string()
}

fn default_process_display_mode() -> String {
    "key_details".to_string()
}

fn default_theme() -> String {
    "system".to_string()
}

fn default_esc_undo_enabled() -> bool {
    true
}

fn default_chat_modified_file_action() -> String {
    "preview".to_string()
}

fn default_toggle_shortcut() -> String {
    "Ctrl+Alt+J".to_string()
}

fn default_github_coauthor() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DesktopSettingsPayload {
    #[serde(default = "default_close_action")]
    pub close_action: String,
    /// 启动与日常权限模式策略：`"memory"`（默认，按会话记忆）或 `"global"`（全局统一模式）。
    #[serde(default = "default_agent_mode_policy")]
    pub agent_mode_policy: String,
    /// 选择 `"global"` 策略时生效的全局模式：`"build"` | `"plan"` | `"accept_edits"` | `"bypass"`。
    #[serde(default = "default_agent_global_mode")]
    pub agent_global_mode: String,
    /// 工作过程展示模式：`"key_details"`（关键细节，默认）或 `"full"`（完整过程）。
    #[serde(default = "default_process_display_mode")]
    pub process_display_mode: String,
    /// 界面主题偏好：`"system"`（跟随系统，默认）、`"light"` 或 `"dark"`。
    #[serde(default = "default_theme")]
    pub theme: String,
    /// 连续按 ESC 执行撤回/取消开关（默认开启）。
    #[serde(default = "default_esc_undo_enabled")]
    pub esc_undo_enabled: bool,
    /// 对话中修改文件卡片点击默认动作：`"preview"`（默认）或 `"diff"`。
    #[serde(default = "default_chat_modified_file_action")]
    pub chat_modified_file_action: String,
    /// 顶栏快捷操作折叠开关（默认关闭）。
    #[serde(default)]
    pub header_fold_enabled: bool,
    /// 仅 GitHub 仓库提交附带 JeikCode 共同署名 Trailer（默认开启）。
    #[serde(default = "default_github_coauthor")]
    pub github_coauthor: bool,
    /// 运行时切换模型：开启后，运行中的回合在下一个模型小轮自动换 provider，
    /// 保留当前上下文；关闭时沿用“下一轮生效/延后”的旧行为。
    #[serde(default)]
    pub runtime_model_switch: bool,
    /// 聊天输入栏与顶部模型按钮右侧是否显示提供商标签（默认关闭）
    #[serde(default)]
    pub show_provider_in_model_label: bool,
    /// 开机自启（静默到托盘，不闪窗口）。
    #[serde(default)]
    pub autostart: bool,
    /// 最近一次桌面端应用开机自启失败的错误信息（由桌面宿主写入、API 透传给系统设置界面）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autostart_error: Option<String>,
    /// 隐藏任务栏图标。
    #[serde(default)]
    pub hide_taskbar_icon: bool,
    /// 当前宿主平台是否支持隐藏任务栏图标（Windows/Linux）；macOS 无任务栏概念。
    /// 只作为 API 能力标志返回，不写入 `desktop-settings.json`。
    #[serde(default)]
    pub hide_taskbar_icon_supported: bool,
    /// 唤起/隐藏桌面窗口的全局快捷键；空串 = 禁用。
    #[serde(default = "default_toggle_shortcut")]
    pub toggle_shortcut: String,
}

impl Default for DesktopSettingsPayload {
    fn default() -> Self {
        Self {
            close_action: default_close_action(),
            agent_mode_policy: default_agent_mode_policy(),
            agent_global_mode: default_agent_global_mode(),
            process_display_mode: default_process_display_mode(),
            theme: default_theme(),
            esc_undo_enabled: default_esc_undo_enabled(),
            chat_modified_file_action: default_chat_modified_file_action(),
            header_fold_enabled: false,
            github_coauthor: default_github_coauthor(),
            runtime_model_switch: false,
            show_provider_in_model_label: false,
            autostart: false,
            autostart_error: None,
            hide_taskbar_icon: false,
            hide_taskbar_icon_supported: hide_taskbar_icon_supported(),
            toggle_shortcut: default_toggle_shortcut(),
        }
    }
}

#[derive(Debug, Default, serde::Deserialize)]
pub struct DesktopSettingsUpdate {
    #[serde(default)]
    pub close_action: Option<String>,
    #[serde(default)]
    pub agent_mode_policy: Option<String>,
    #[serde(default)]
    pub agent_global_mode: Option<String>,
    #[serde(default)]
    pub process_display_mode: Option<String>,
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default)]
    pub esc_undo_enabled: Option<bool>,
    #[serde(default)]
    pub chat_modified_file_action: Option<String>,
    #[serde(default)]
    pub header_fold_enabled: Option<bool>,
    #[serde(default)]
    pub github_coauthor: Option<bool>,
    #[serde(default)]
    pub runtime_model_switch: Option<bool>,
    #[serde(default)]
    pub show_provider_in_model_label: Option<bool>,
    #[serde(default)]
    pub autostart: Option<bool>,
    #[serde(default)]
    pub hide_taskbar_icon: Option<bool>,
    #[serde(default)]
    pub toggle_shortcut: Option<String>,
}

/// Windows/Linux expose a taskbar the shell can hide; macOS does not.
fn hide_taskbar_icon_supported() -> bool {
    cfg!(any(target_os = "windows", target_os = "linux"))
}

pub(crate) fn normalize_desktop_settings(
    mut payload: DesktopSettingsPayload,
) -> DesktopSettingsPayload {
    // The capability is derived from the host, never from disk.
    payload.hide_taskbar_icon_supported = hide_taskbar_icon_supported();
    payload.close_action = match payload.close_action.trim().to_ascii_lowercase().as_str() {
        "tray" => "tray".to_string(),
        "quit" => "quit".to_string(),
        _ => default_close_action(),
    };
    payload.agent_mode_policy = if payload
        .agent_mode_policy
        .trim()
        .eq_ignore_ascii_case("global")
    {
        "global".to_string()
    } else {
        default_agent_mode_policy()
    };
    payload.agent_global_mode =
        crate::live_api::parse_approval_mode_wire(Some(&payload.agent_global_mode))
            .unwrap_or(crate::approval_mode::ApprovalMode::Build)
            .wire()
            .to_string();
    let trimmed_display_mode = payload.process_display_mode.trim();
    payload.process_display_mode = if trimmed_display_mode.eq_ignore_ascii_case("full") {
        "full".to_string()
    } else if trimmed_display_mode.eq_ignore_ascii_case("key_details")
        || trimmed_display_mode.eq_ignore_ascii_case("standard")
    {
        "key_details".to_string()
    } else {
        default_process_display_mode()
    };
    payload.theme = match payload.theme.trim().to_ascii_lowercase().as_str() {
        "light" => "light".to_string(),
        "dark" => "dark".to_string(),
        _ => default_theme(),
    };
    payload.chat_modified_file_action = if payload
        .chat_modified_file_action
        .trim()
        .eq_ignore_ascii_case("diff")
    {
        "diff".to_string()
    } else {
        default_chat_modified_file_action()
    };
    payload.toggle_shortcut = payload.toggle_shortcut.trim().to_string();
    payload.autostart_error = payload
        .autostart_error
        .map(|err| err.trim().to_string())
        .filter(|err| !err.is_empty());
    payload
}

fn desktop_settings_file_path() -> std::path::PathBuf {
    jeikcode_config::config::Config::config_dir().join("desktop-settings.json")
}

/// Process-level projection of the persisted `runtime_model_switch` checkbox.
/// Initialized at daemon startup and refreshed on every settings save so the
/// `/live/provider` active-turn branch does not need a disk read per switch.
static RUNTIME_MODEL_SWITCH: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(crate) fn runtime_model_switch_enabled() -> bool {
    RUNTIME_MODEL_SWITCH.load(std::sync::atomic::Ordering::Acquire)
}

pub(crate) fn set_runtime_model_switch(enabled: bool) {
    RUNTIME_MODEL_SWITCH.store(enabled, std::sync::atomic::Ordering::Release);
}

pub(crate) fn init_runtime_model_switch_from_desktop_settings() {
    set_runtime_model_switch(load_desktop_settings_payload().runtime_model_switch);
}

pub(crate) fn load_desktop_settings_payload_at(path: &std::path::Path) -> DesktopSettingsPayload {
    let text = std::fs::read_to_string(path).unwrap_or_else(|_| "{}".into());
    let root = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    normalize_desktop_settings(desktop_settings_from_object(&root))
}

/// Field-wise extraction shared by cold start and the merge writer.
///
/// A single null/typed-wrong value must not reset the whole document; the old
/// typed parse returned `default()` and cold start silently reverted to
/// memory/Build. Unknown fields are intentionally ignored here and preserved by
/// [`merge_desktop_settings_at`]'s original JSON object.
fn desktop_settings_from_object(
    root: &serde_json::Map<String, serde_json::Value>,
) -> DesktopSettingsPayload {
    DesktopSettingsPayload {
        close_action: root
            .get("close_action")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("ask")
            .to_string(),
        agent_mode_policy: root
            .get("agent_mode_policy")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("memory")
            .to_string(),
        agent_global_mode: root
            .get("agent_global_mode")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("build")
            .to_string(),
        process_display_mode: root
            .get("process_display_mode")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(default_process_display_mode),
        theme: root
            .get("theme")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(default_theme),
        esc_undo_enabled: root
            .get("esc_undo_enabled")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or_else(default_esc_undo_enabled),
        chat_modified_file_action: root
            .get("chat_modified_file_action")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(default_chat_modified_file_action),
        header_fold_enabled: root
            .get("header_fold_enabled")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        github_coauthor: root
            .get("github_coauthor")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or_else(default_github_coauthor),
        runtime_model_switch: root
            .get("runtime_model_switch")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        show_provider_in_model_label: root
            .get("show_provider_in_model_label")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        autostart: root
            .get("autostart")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        autostart_error: root
            .get("autostart_error")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        hide_taskbar_icon: root
            .get("hide_taskbar_icon")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        hide_taskbar_icon_supported: hide_taskbar_icon_supported(),
        toggle_shortcut: root
            .get("toggle_shortcut")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or("Ctrl+Alt+J")
            .to_string(),
    }
}

pub(crate) fn load_desktop_settings_payload() -> DesktopSettingsPayload {
    load_desktop_settings_payload_at(&desktop_settings_file_path())
}

pub(crate) fn merge_desktop_settings_at(
    path: &std::path::Path,
    update: &DesktopSettingsUpdate,
) -> DesktopSettingsPayload {
    // Serialize the read-modify-write inside this process: the mode pill and the
    // system-settings dialog can now persist concurrently, and a lost update
    // would resurrect the previous policy after a refresh.
    static DESKTOP_SETTINGS_WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = DESKTOP_SETTINGS_WRITE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    // Preserve fields this build does not know about (the desktop shell or a
    // newer daemon may already own them). Rewriting a typed struct here used to
    // drop them silently — same class of bug as the old native close-action
    // writer that erased the Agent mode policy.
    let mut root = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    // Read known fields individually so one malformed/null value cannot reset
    // the whole document to defaults (which would clobber the mode policy).
    let mut current = desktop_settings_from_object(&root);
    if let Some(close_action) = &update.close_action {
        current.close_action = close_action.clone();
    }
    if let Some(policy) = &update.agent_mode_policy {
        current.agent_mode_policy = policy.clone();
    }
    if let Some(mode) = &update.agent_global_mode {
        current.agent_global_mode = mode.clone();
    }
    if let Some(display_mode) = &update.process_display_mode {
        current.process_display_mode = display_mode.clone();
    }
    if let Some(theme) = &update.theme {
        current.theme = theme.clone();
    }
    if let Some(esc_undo) = update.esc_undo_enabled {
        current.esc_undo_enabled = esc_undo;
    }
    if let Some(file_action) = &update.chat_modified_file_action {
        current.chat_modified_file_action = file_action.clone();
    }
    if let Some(header_fold) = update.header_fold_enabled {
        current.header_fold_enabled = header_fold;
    }
    if let Some(enabled) = update.github_coauthor {
        current.github_coauthor = enabled;
    }
    if let Some(enabled) = update.runtime_model_switch {
        current.runtime_model_switch = enabled;
    }
    if let Some(enabled) = update.show_provider_in_model_label {
        current.show_provider_in_model_label = enabled;
    }
    let autostart_changed = update
        .autostart
        .is_some_and(|enabled| enabled != current.autostart);
    if let Some(enabled) = update.autostart {
        current.autostart = enabled;
        if autostart_changed {
            current.autostart_error = None;
        }
    }
    if let Some(enabled) = update.hide_taskbar_icon {
        current.hide_taskbar_icon = enabled;
    }
    if let Some(shortcut) = &update.toggle_shortcut {
        current.toggle_shortcut = shortcut.clone();
    }
    let normalized = normalize_desktop_settings(current);
    if autostart_changed {
        root.remove("autostart_error");
    }
    root.insert(
        "close_action".to_string(),
        serde_json::Value::String(normalized.close_action.clone()),
    );
    root.insert(
        "agent_mode_policy".to_string(),
        serde_json::Value::String(normalized.agent_mode_policy.clone()),
    );
    root.insert(
        "agent_global_mode".to_string(),
        serde_json::Value::String(normalized.agent_global_mode.clone()),
    );
    root.insert(
        "process_display_mode".to_string(),
        serde_json::Value::String(normalized.process_display_mode.clone()),
    );
    root.insert(
        "theme".to_string(),
        serde_json::Value::String(normalized.theme.clone()),
    );
    root.insert(
        "esc_undo_enabled".to_string(),
        serde_json::Value::Bool(normalized.esc_undo_enabled),
    );
    root.insert(
        "chat_modified_file_action".to_string(),
        serde_json::Value::String(normalized.chat_modified_file_action.clone()),
    );
    root.insert(
        "header_fold_enabled".to_string(),
        serde_json::Value::Bool(normalized.header_fold_enabled),
    );
    root.insert(
        "github_coauthor".to_string(),
        serde_json::Value::Bool(normalized.github_coauthor),
    );
    root.insert(
        "runtime_model_switch".to_string(),
        serde_json::Value::Bool(normalized.runtime_model_switch),
    );
    root.insert(
        "show_provider_in_model_label".to_string(),
        serde_json::Value::Bool(normalized.show_provider_in_model_label),
    );
    root.insert(
        "autostart".to_string(),
        serde_json::Value::Bool(normalized.autostart),
    );
    root.insert(
        "hide_taskbar_icon".to_string(),
        serde_json::Value::Bool(normalized.hide_taskbar_icon),
    );
    root.insert(
        "toggle_shortcut".to_string(),
        serde_json::Value::String(normalized.toggle_shortcut.clone()),
    );
    let body = serde_json::to_string_pretty(&serde_json::Value::Object(root)).unwrap_or_default();
    // Atomic replace: a crash mid-write must never leave a truncated settings
    // file that cold start would silently normalize back to defaults.
    if let Err(error) = jeikcode_capabilities::fs::atomic_write(path, body.as_bytes(), 0o644) {
        eprintln!(
            "[desktop-settings] failed to persist {}: {error}",
            path.display()
        );
    }
    normalized
}

/// Persist the Agent mode policy without re-applying it.
///
/// `/approval_mode` (mode pill + global switch) is the live control surface; it
/// must write the same `desktop-settings.json` fields as the system-settings
/// dialog, otherwise a page refresh / daemon restart snaps back to the stale
/// policy on disk. The caller already applied the change in memory, so this
/// helper is write-only and never recurses into the apply path.
pub(crate) fn persist_agent_mode_policy(
    policy: &str,
    global_mode: crate::approval_mode::ApprovalMode,
) -> DesktopSettingsPayload {
    merge_desktop_settings_at(
        &desktop_settings_file_path(),
        &DesktopSettingsUpdate {
            close_action: None,
            agent_mode_policy: Some(policy.to_string()),
            agent_global_mode: Some(global_mode.wire().to_string()),
            ..Default::default()
        },
    )
}

pub(crate) async fn get_desktop_settings() -> impl IntoResponse {
    Json(load_desktop_settings_payload())
}

pub(crate) async fn post_desktop_settings(
    State(state): State<AppState>,
    Json(update): Json<DesktopSettingsUpdate>,
) -> impl IntoResponse {
    let mode_touched = update.agent_mode_policy.is_some() || update.agent_global_mode.is_some();
    let payload = merge_desktop_settings_at(&desktop_settings_file_path(), &update);
    // The runtime switch branch reads this process-level projection per model
    // change; keep it in lockstep with the just-persisted document.
    set_runtime_model_switch(payload.runtime_model_switch);
    if mode_touched {
        crate::live_api::apply_persisted_agent_mode_policy(
            &state,
            &payload.agent_mode_policy,
            &payload.agent_global_mode,
        )
        .await;
    }
    crate::publish_global(crate::GlobalWireEvent::DesktopSettingsChanged {
        settings: payload.clone(),
    });
    Json(serde_json::json!({ "success": true, "settings": payload }))
}

/// 前端 `POST /api/system/context-settings` 的部分更新请求体。
#[derive(Debug, Default, serde::Deserialize)]
pub(crate) struct ContextCompactionSettingsUpdate {
    #[serde(default)]
    pub compaction_strategy: Option<jeikcode_config::config::CompactionStrategyMode>,
    #[serde(default)]
    pub compact_threshold: Option<f64>,
    #[serde(default)]
    pub precompact_lead_tokens: Option<u32>,
    #[serde(default)]
    pub precompact_max_threshold: Option<f64>,
    #[serde(default)]
    pub precompact_max_wait_secs: Option<u32>,
    #[serde(default)]
    pub compaction_summary_timeout_secs: Option<u64>,
    #[serde(default)]
    pub fresh_keep_ratio: Option<f64>,
    #[serde(default)]
    pub image_clean_scope: Option<jeikcode_config::config::ImageCleanScopeMode>,
    #[serde(default)]
    pub max_single_request_images: Option<u32>,
    #[serde(default)]
    pub max_history_images: Option<u32>,
    #[serde(default)]
    pub max_history_image_mb: Option<u32>,
    #[serde(default)]
    pub image_compression_mode: Option<jeikcode_config::config::ImageCompressionMode>,
}

/// 进程级「上下文与压缩」热更新共享配置句柄：注入所有存活 `CodingRuntime` 与 `RunningAgent`，
/// 前端点保存后 0ms 生效于全部存活会话。
pub(crate) fn shared_context_compaction_config() -> jeikcode_kernel::message::SharedCompactionConfig
{
    static SHARED: std::sync::OnceLock<jeikcode_kernel::message::SharedCompactionConfig> =
        std::sync::OnceLock::new();
    std::sync::Arc::clone(SHARED.get_or_init(|| {
        let initial = load_config()
            .map(|cfg| cfg.coding.context_compaction_settings())
            .unwrap_or_default();
        std::sync::Arc::new(std::sync::RwLock::new(
            jeikcode_coding::runtime_compaction_config_from_settings(initial),
        ))
    }))
}

/// 将最新的 6 项持久化配置同步写入进程级共享热配置句柄。
pub(crate) fn sync_shared_context_compaction_config(
    settings: jeikcode_config::config::ContextCompactionSettings,
) -> jeikcode_kernel::message::ContextCompactionRuntimeConfig {
    let runtime_cfg = jeikcode_coding::runtime_compaction_config_from_settings(settings);
    let shared = shared_context_compaction_config();
    *shared.write().unwrap_or_else(|e| e.into_inner()) = runtime_cfg;
    runtime_cfg
}

pub(crate) async fn get_context_settings() -> impl IntoResponse {
    let settings = load_config()
        .map(|cfg| cfg.coding.context_compaction_settings())
        .unwrap_or_default();
    sync_shared_context_compaction_config(settings);
    Json(settings)
}

pub(crate) async fn post_context_settings(
    Json(update): Json<ContextCompactionSettingsUpdate>,
) -> impl IntoResponse {
    let saved = match ConfigStore::default_store().update(|cfg| {
        let mut merged = cfg.coding.context_compaction_settings();
        if let Some(strategy) = update.compaction_strategy {
            merged.compaction_strategy = strategy;
        }
        if let Some(threshold) = update.compact_threshold {
            merged.compact_threshold = threshold;
        }
        if let Some(lead) = update.precompact_lead_tokens {
            merged.precompact_lead_tokens = lead;
        }
        if let Some(max_threshold) = update.precompact_max_threshold {
            merged.precompact_max_threshold = max_threshold;
        }
        if let Some(max_wait_secs) = update.precompact_max_wait_secs {
            merged.precompact_max_wait_secs = max_wait_secs;
        }
        if let Some(summary_timeout) = update.compaction_summary_timeout_secs {
            merged.compaction_summary_timeout_secs = summary_timeout;
        }
        if let Some(fresh_keep) = update.fresh_keep_ratio {
            merged.fresh_keep_ratio = fresh_keep;
        }
        if let Some(scope) = update.image_clean_scope {
            merged.image_clean_scope = scope;
        }
        if let Some(max_single) = update.max_single_request_images {
            merged.max_single_request_images = max_single;
        }
        if let Some(max_hist) = update.max_history_images {
            merged.max_history_images = max_hist;
        }
        if let Some(max_mb) = update.max_history_image_mb {
            merged.max_history_image_mb = max_mb;
        }
        if let Some(comp_mode) = update.image_compression_mode {
            merged.image_compression_mode = comp_mode;
        }
        cfg.coding.apply_context_compaction_settings(merged);
        Ok(())
    }) {
        Ok(commit) => commit.snapshot.config.coding.context_compaction_settings(),
        Err(error) => {
            return json_error(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to persist context compaction settings: {error:#}"),
            )
            .into_response();
        }
    };
    let runtime_cfg = sync_shared_context_compaction_config(saved);
    if !runtime_cfg.is_precompute() {
        // 严格模式隔离：运行中切换至 `legacy` 策略时，立刻取消所有存活会话的在飞预压缩并清理侧文件。
        jeikcode_capabilities::compaction::cancel_all_active_precomputes_and_purge();
    }
    crate::publish_global(crate::GlobalWireEvent::ContextSettingsChanged { settings: saved });
    Json(serde_json::json!({ "success": true, "settings": saved })).into_response()
}

/// POST /config/reload - Reloads config.toml from disk, remounts MCP/skills on
/// the live runtime, and returns the sanitized config view.
pub(crate) async fn reload_config(State(state): State<AppState>) -> impl IntoResponse {
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => {
            return json_error(axum::http::StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
        }
    };
    let context_settings = config.coding.context_compaction_settings();
    let runtime_cfg = sync_shared_context_compaction_config(context_settings);
    if !runtime_cfg.is_precompute() {
        jeikcode_capabilities::compaction::cancel_all_active_precomputes_and_purge();
    }
    let _ = crate::reload_mcp_and_live_runtime(&state, true, None).await;
    crate::publish_global(crate::GlobalWireEvent::ConfigReloaded);
    crate::publish_global(crate::GlobalWireEvent::ContextSettingsChanged {
        settings: context_settings,
    });
    crate::publish_global(crate::GlobalWireEvent::CapabilitiesChanged { working_dir: None });
    Json(config_response(&config)).into_response()
}

#[cfg(test)]
mod tests {
    #[test]
    fn language_endpoint_canonical_choices_persist_before_atomic_update() {
        use jeikcode_config::{i18n, locale::Locale, ConfigStore};
        let _guard = i18n::test_lock();
        let tmp = tempfile::TempDir::new().unwrap();
        let store = ConfigStore::new(tmp.path().join("config.toml"));
        for (key, locale) in [
            ("en", Locale::En),
            ("vi-VN", Locale::Vi),
            ("zh-CN", Locale::ZhCn),
        ] {
            let parsed = super::parse_language(key).unwrap();
            assert_eq!(parsed, locale);
            let config = super::persist_language(parsed, &store).unwrap();
            assert_eq!(super::config_response(&config).language, key);
            assert_eq!(store.read().unwrap().config.language, Some(locale));
            assert_eq!(i18n::current_locale(), locale);
        }
        let before = std::fs::read(store.path()).unwrap();
        for invalid in ["invalid_lang", "vi-VN-extra", "", "vi_US"] {
            assert!(super::parse_language(invalid).is_err());
            assert_eq!(std::fs::read(store.path()).unwrap(), before);
            assert_eq!(i18n::current_locale(), Locale::ZhCn);
        }
        let bad_store = ConfigStore::new(tmp.path());
        assert!(super::persist_language(Locale::Vi, &bad_store).is_err());
        assert_eq!(i18n::current_locale(), Locale::ZhCn);
    }

    use super::*;

    fn provider(base_url: &str) -> ProviderConfig {
        ProviderConfig {
            provider_type: "openai".into(),
            api_key: None,
            model: "model".into(),
            base_url: Some(base_url.into()),
            system_prompt: None,
            user_agent: None,
            context_window: 128_000,
            max_tokens: None,
            thinking_type: None,
            thinking_keep: None,
            reasoning_history: None,
            reasoning_effort: None,
            reasoning_levels: None,
            thinking_enabled: None,
            thinking_budget: None,
            skip_tls_verify: false,
            ephemeral: false,
            capable_model: None,
            compat: Default::default(),
            pricing: None,
            supports_vision: None,
            supports_video: None,
            supports_audio: None,
            supports_rich_media: None,
            reasoning_model: None,
        }
    }

    #[test]
    fn config_response_lists_new_schema_and_folded_codingplan_models() {
        // A config where the selectable models live ONLY in the new schema
        // (provider_accounts + models) — none in [providers.*].
        let config: Config = serde_json::from_value(serde_json::json!({
            "default_model": "JeikCode-GLM-5.2",
            "provider_accounts": { "JeikCode": { "provider": "openai", "base_url": "" } },
            "models": {
                "JeikCode-GLM-5.2": { "account": "JeikCode", "model": "GLM-5.2", "context_window": 128000 },
                "JeikCode-Qwen": { "account": "JeikCode", "model": "Qwen", "context_window": 128000 }
            }
        }))
        .unwrap();
        let resp = config_response(&config);
        let names: Vec<&str> = resp.providers.iter().map(|p| p.name.as_str()).collect();
        assert!(
            names.contains(&"JeikCode-GLM-5.2"),
            "new-schema model listed"
        );
        assert!(names.contains(&"JeikCode-Qwen"));
        assert_eq!(resp.default_provider, "JeikCode-GLM-5.2");
        let glm = resp
            .providers
            .iter()
            .find(|p| p.name == "JeikCode-GLM-5.2")
            .unwrap();
        assert!(glm.is_default);
        assert!(!glm.requires_login, "gateway signing is retired");
        assert_eq!(glm.model, "GLM-5.2");
    }

    #[test]
    fn provider_info_reports_login_dependency_from_gateway() {
        assert!(!provider_info("renamed", &provider(""), "renamed").requires_login);
        assert!(
            !provider_info(
                "JeikCode-looking-custom",
                &provider("https://example.test/v1"),
                "JeikCode-looking-custom"
            )
            .requires_login
        );
    }

    #[test]
    fn provider_info_exposes_pricing_without_credentials() {
        let mut configured = provider("https://example.test/v1");
        configured.pricing = Some(jeikcode_config::config::provider::ProviderPricing {
            input_per_million: 1.0,
            output_per_million: 2.0,
            cached_input_per_million: 0.25,
        });
        let info = provider_info("custom", &configured, "custom");
        assert_eq!(info.pricing, configured.pricing);
        assert!(!info.has_api_key);
    }

    #[tokio::test]
    async fn remote_status_and_enforce_token_lifecycle() {
        let home = crate::tests::ScopedChatHome::new();
        let state = crate::tests::chat_test_state(&home);

        // 1. 初始状态：未激活临时访问，enforce_token = false
        assert!(!state.is_token_enforced());
        let status = remote_status(&state, None);
        assert!(!status.active);
        assert!(status.url.is_none());

        // 2. 模拟配置带 token 的监听
        let _ = state.webui_tokens.register("test-token");
        state
            .enforce_token
            .store(true, std::sync::atomic::Ordering::Relaxed);
        *state.extra_remote.lock().unwrap() = Some(crate::ExtraRemoteBind {
            host: "0.0.0.0".into(),
            port: 4096,
            aborts: Vec::new(),
            token: Some("test-token".into()),
        });

        // 验证状态回显与 token 保留。通配监听不能把 127.0.0.1 当成分享地址。
        assert!(state.is_token_enforced());
        let active_status = remote_status(&state, None);
        assert!(active_status.active);
        assert_eq!(active_status.token.as_deref(), Some("test-token"));
        for url in active_status.url.iter().chain(active_status.urls.iter()) {
            assert!(url.contains(":4096/?token=test-token"), "{url}");
            assert!(!url.contains("127.0.0.1"), "{url}");
            assert!(!url.contains("[::1]"), "{url}");
        }

        // 3. 停止临时访问后，恢复到初始 enforce_token (false)
        state.extra_remote.lock().unwrap().take();
        state.enforce_token.store(
            state.initial_enforce_token,
            std::sync::atomic::Ordering::Relaxed,
        );
        assert!(!state.is_token_enforced());
        let stopped_status = remote_status(&state, None);
        assert!(!stopped_status.active);
    }

    #[test]
    fn ipv4_literals_skip_loopback_and_keep_lan_addresses() {
        let blob = b"IPv4 Address. . . . . . . . . . . : 192.168.1.20\r\n\
                     Subnet Mask . . . . . . . . . . . : 255.255.255.0\r\n\
                     Autoconfiguration IPv4 Address. . : 169.254.8.9\r\n\
                     Subnet Mask . . . . . . . . . . . : 255.255.240.0\r\n\
                     IPv4 Address. . . . . . . . . . . : 127.0.0.1\r\n\
                     IPv4 Address. . . . . . . . . . . : 10.0.0.8\r\n\
                     IPv4 Address. . . . . . . . . . . : 0.0.0.0\r\n";
        let found = collect_ipv4_literals(blob);
        assert_eq!(
            found,
            vec![
                "192.168.1.20".to_string(),
                "169.254.8.9".to_string(),
                "10.0.0.8".to_string(),
            ]
        );
        let urls = access_urls("127.0.0.1", 4096, Some("tok"), false);
        assert_eq!(urls, vec!["http://127.0.0.1:4096/?token=tok".to_string()]);
    }

    #[test]
    fn ipv4_literals_filter_linux_brd_and_macos_broadcast() {
        let linux_blob = b"2: eth0    inet 10.126.126.50/24 brd 10.126.126.255 scope global eth0\n\
                           3: lo      inet 127.0.0.1/8 scope host lo\n";
        assert_eq!(
            collect_ipv4_literals(linux_blob),
            vec!["10.126.126.50".to_string()]
        );

        let mac_blob = b"\tinet 192.168.5.50 netmask 0xffffff00 broadcast 192.168.5.255\n";
        assert_eq!(
            collect_ipv4_literals(mac_blob),
            vec!["192.168.5.50".to_string()]
        );
    }

    #[test]
    fn ipv6_literals_extract_gua_and_ula_skip_link_local() {
        let blob = b"IPv6 Address. . . . . . . . . . . : 2409:8a00:1234:5678::1\r\n\
                     Temporary IPv6 Address. . . . . . : 2409:8a00:1234:5678:abcd:ef01:2345:6789\r\n\
                     Link-local IPv6 Address . . . . . : fe80::51b2:2cb4:9999:8888%12\r\n\
                     IPv6 Address. . . . . . . . . . . : fd12:3456:789a::1\r\n\
                     IPv6 Address. . . . . . . . . . . : ::1\r\n\
                     IPv6 Address. . . . . . . . . . . : ::\r\n";
        let found = collect_ipv6_literals(blob);
        assert_eq!(
            found,
            vec![
                "2409:8a00:1234:5678::1".to_string(),
                "2409:8a00:1234:5678:abcd:ef01:2345:6789".to_string(),
                "fd12:3456:789a::1".to_string(),
            ]
        );
    }

    #[test]
    fn ipv6_literals_strip_cidr_and_supports_linux_ip_addr_output() {
        let blob = b"2: eth0    inet6 2409:8a00:1234:5678::100/64 scope global dynamic \r\n\
                     3: wlan0   inet6 fe80::1234/64 scope link \r\n\
                     4: docker0 inet6 fd00:dead:beef::1/48 scope global \r\n\
                     1: lo      inet6 ::1/128 scope host \r\n";
        let found = collect_ipv6_literals(blob);
        assert_eq!(
            found,
            vec![
                "2409:8a00:1234:5678::100".to_string(),
                "fd00:dead:beef::1".to_string(),
            ]
        );
    }

    #[test]
    fn access_urls_formats_ipv6_with_brackets() {
        let url = format_access_url("2409:8a00:1::1", 13457, Some("anhuang"), false);
        assert_eq!(url, "http://[2409:8a00:1::1]:13457/?token=anhuang");
    }

    #[test]
    fn access_hosts_for_bind_returns_ipv6_loopback_when_allowed() {
        assert_eq!(
            access_hosts_for_bind("127.0.0.1/32,::1/128"),
            vec!["127.0.0.1".to_string(), "::1".to_string()]
        );
        assert_eq!(access_hosts_for_bind("::1/128"), vec!["::1".to_string()]);
        assert_eq!(
            access_hosts_for_bind("127.0.0.1/32"),
            vec!["127.0.0.1".to_string()]
        );
        assert_eq!(access_hosts_for_bind("::1"), vec!["::1".to_string()]);
        assert_eq!(access_hosts_for_bind("[::1]"), vec!["::1".to_string()]);
        assert_eq!(
            access_urls("127.0.0.1/32,::1/128", 13461, Some("tok"), false),
            vec![
                "http://127.0.0.1:13461/?token=tok".to_string(),
                "http://[::1]:13461/?token=tok".to_string(),
            ]
        );
    }

    #[tokio::test]
    async fn wildcard_bind_accepts_loopback_on_an_unspecified_socket() {
        let listener = bind_listener(
            std::net::SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, 0)),
            false,
        )
        .expect("bind 0.0.0.0");
        let bound = listener.local_addr().unwrap();
        assert!(bound.ip().is_unspecified(), "{bound}");
        let port = bound.port();
        let probe = tokio::net::TcpStream::connect(("127.0.0.1", port)).await;
        assert!(probe.is_ok(), "this PC should reach a 0.0.0.0 listener");
    }

    #[tokio::test]
    async fn reapply_same_remote_bind_returns_and_stop_clears_it() {
        use axum::extract::State;
        use axum::Json;

        let home = crate::tests::ScopedChatHome::new();
        let state = crate::tests::chat_test_state(&home);
        *state.extra_remote.lock().unwrap() = Some(crate::ExtraRemoteBind {
            host: "0.0.0.0".into(),
            port: 4096,
            aborts: Vec::new(),
            token: Some("old-token".into()),
        });

        let apply = post_remote_access(
            State(state.clone()),
            Json(RemoteAccessBody {
                host: "0.0.0.0".into(),
                port: 4096,
                token: "next-token".into(),
                ..Default::default()
            }),
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), apply)
            .await
            .expect("reapply deadlocked while the Apply button would stay disabled");
        assert_eq!(
            state
                .extra_remote
                .lock()
                .unwrap()
                .as_ref()
                .and_then(|bind| bind.token.clone())
                .as_deref(),
            Some("next-token")
        );

        let stop = post_remote_access(
            State(state.clone()),
            Json(RemoteAccessBody {
                host: "0.0.0.0".into(),
                port: 4096,
                stop: true,
                ..Default::default()
            }),
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), stop)
            .await
            .expect("stop deadlocked");
        assert!(state.extra_remote.lock().unwrap().is_none());
        assert!(!state.is_token_enforced());
    }

    #[tokio::test]
    async fn loopback_no_token_daemon_cannot_expand_to_unauthenticated_wildcard_listener() {
        use axum::extract::State;
        use axum::response::IntoResponse;
        use axum::Json;

        let home = crate::tests::ScopedChatHome::new();
        let state = crate::tests::chat_test_state(&home);
        assert!(
            !state.is_token_enforced(),
            "test starts in legacy loopback no-token mode"
        );

        let response = post_remote_access(
            State(state.clone()),
            Json(RemoteAccessBody {
                host: "0.0.0.0".into(),
                port: 4096,
                no_token: true,
                ..Default::default()
            }),
        )
        .await
        .into_response();

        assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
        assert!(state.extra_remote.lock().unwrap().is_none());
        assert!(!state.is_token_enforced());
    }

    #[tokio::test]
    async fn failed_rebind_keeps_the_open_listener_until_the_same_port_is_released() {
        use axum::extract::State;
        use axum::Json;

        let home = crate::tests::ScopedChatHome::new();
        let state = crate::tests::chat_test_state(&home);
        state
            .http_router
            .set(axum::Router::new())
            .expect("router slot empty");
        state
            .enforce_token
            .store(true, std::sync::atomic::Ordering::Relaxed);
        *state.extra_remote.lock().unwrap() = Some(crate::ExtraRemoteBind {
            host: "0.0.0.0".into(),
            port: 4096,
            aborts: Vec::new(),
            token: Some("old-token".into()),
        });

        // 192.0.2.1 is documentation space and is not assigned to this PC,
        // so the bind fails before the existing listener is touched.
        let different_port = post_remote_access(
            State(state.clone()),
            Json(RemoteAccessBody {
                host: "192.0.2.1".into(),
                port: 4097,
                token: "next-token".into(),
                ..Default::default()
            }),
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), different_port)
            .await
            .expect("different-port failure returned");
        {
            let guard = state.extra_remote.lock().unwrap();
            let kept = guard.as_ref().expect("previous listener stays open");
            assert_eq!(kept.port, 4096);
            assert_eq!(kept.token.as_deref(), Some("old-token"));
        }
        assert!(state.is_token_enforced());

        let same_port = post_remote_access(
            State(state.clone()),
            Json(RemoteAccessBody {
                host: "192.0.2.1".into(),
                port: 4096,
                token: "next-token".into(),
                ..Default::default()
            }),
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), same_port)
            .await
            .expect("same-port failure returned");
        assert!(state.extra_remote.lock().unwrap().is_none());
        assert!(!state.is_token_enforced());
    }

    #[tokio::test]
    async fn ephemeral_webui_reports_preview_only_and_rejects_saves() {
        use axum::extract::State;
        use axum::response::IntoResponse;
        use axum::Json;

        let home = crate::tests::ScopedChatHome::new();
        let mut state = crate::tests::chat_test_state(&home);
        state.ephemeral_remote_state = true;
        state.webui_tokens.register("temp-token");
        state.webui_tokens.set_display("temp-token");

        let status = remote_status(&state, None);
        assert!(status.ephemeral, "ephemeral flag must reach the WebUI");
        assert!(
            status.next_port.is_none(),
            "temporary window must not surface the persisted launch port"
        );
        assert_eq!(status.token.as_deref(), Some("temp-token"));

        let response = post_remote_access(
            State(state.clone()),
            Json(RemoteAccessBody {
                host: "0.0.0.0".into(),
                port: 13457,
                token: "saved-token".into(),
                apply_launch: true,
                ..Default::default()
            }),
        )
        .await
        .into_response();
        assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
        assert!(
            !webui_listen_pref_path().exists(),
            "temporary WebUI must not write webui-listen.json"
        );
        assert_eq!(state.webui_tokens.display().as_deref(), Some("temp-token"));
    }

    #[tokio::test]
    async fn launch_pref_applies_token_now_and_keeps_a_new_port_for_the_next_start() {
        use axum::extract::State;
        use axum::Json;

        let home = crate::tests::ScopedChatHome::new();
        let mut state = crate::tests::chat_test_state(&home);
        state.bind_host = "0.0.0.0".into();
        state.bind_port = 13457;
        state.initial_enforce_token = true;
        state.webui_tokens.register("old-token");
        state.webui_tokens.set_display("old-token");
        state
            .enforce_token
            .store(true, std::sync::atomic::Ordering::Relaxed);

        let same_port = post_remote_access(
            State(state.clone()),
            Json(RemoteAccessBody {
                host: "0.0.0.0".into(),
                port: 13457,
                token: "user-token".into(),
                apply_launch: true,
                ..Default::default()
            }),
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), same_port)
            .await
            .expect("same-port token update returned");
        assert_eq!(state.webui_tokens.display().as_deref(), Some("user-token"));
        assert!(!state.webui_tokens.is_valid("old-token"));
        assert!(state.webui_tokens.is_valid("user-token"));
        assert!(state.is_token_enforced());
        let saved = std::fs::read_to_string(webui_listen_pref_path()).unwrap();
        assert!(saved.contains("\"port\": 13457"), "{saved}");
        assert!(saved.contains("user-token"), "{saved}");
        assert!(!saved.contains("no_token"), "{saved}");

        let next_port = post_remote_access(
            State(state.clone()),
            Json(RemoteAccessBody {
                host: "0.0.0.0".into(),
                port: 4096,
                token: "later-token".into(),
                apply_launch: true,
                ..Default::default()
            }),
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), next_port)
            .await
            .expect("port change returned");
        assert_eq!(state.bind_port, 13457);
        assert_eq!(state.webui_tokens.display().as_deref(), Some("user-token"));
        let saved = std::fs::read_to_string(webui_listen_pref_path()).unwrap();
        assert!(saved.contains("\"port\": 4096"), "{saved}");
        assert!(saved.contains("later-token"), "{saved}");

        let open_now = post_remote_access(
            State(state.clone()),
            Json(RemoteAccessBody {
                host: "0.0.0.0".into(),
                port: 13457,
                no_token: true,
                apply_launch: true,
                ..Default::default()
            }),
        );
        let response = tokio::time::timeout(std::time::Duration::from_secs(5), open_now)
            .await
            .expect("no-token update returned")
            .into_response();
        assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
        assert!(state.is_token_enforced());
        let saved = std::fs::read_to_string(webui_listen_pref_path()).unwrap();
        assert!(saved.contains("\"port\": 4096"), "{saved}");
        assert!(saved.contains("later-token"), "{saved}");
        assert!(!saved.contains("no_token"), "{saved}");
    }

    #[test]
    fn orphan_reason_requires_desktop_ownership() {
        // 签名里没有路径参数：安装位置（包括 ~/.local/bin）不可能参与回收判定。
        // 普通终端 CLI、TUI、开发实例都没有桌面托管标记，永远不回收。
        assert_eq!(orphan_reason(false, false), None);
        assert_eq!(orphan_reason(false, true), None);
    }

    #[test]
    fn orphan_reason_reclaims_only_after_owner_is_gone() {
        assert_eq!(orphan_reason(true, true), None);
        assert_eq!(
            orphan_reason(true, false),
            Some("父级桌面壳已退出，脱离托管的孤儿子进程")
        );
    }

    #[test]
    fn reclaim_guard_protects_self_threads_children_and_same_exe() {
        let mut self_tasks = std::collections::HashSet::new();
        self_tasks.insert(226712);
        self_tasks.insert(226717);
        let self_exe = std::path::Path::new("/usr/local/bin/jeikcode");
        let other_exe = std::path::Path::new("/home/u/.local/bin/jeikcode");

        // 1. 主进程自身
        assert!(is_protected_process_entry(
            226712,
            false,
            Some(other_exe),
            Some(1),
            Some(226712),
            &self_tasks,
            Some(self_exe),
        ));
        // 2. 同线程组工作线程（即使 is_thread=false 也命中 self_tasks）
        assert!(is_protected_process_entry(
            226717,
            false,
            Some(other_exe),
            Some(226712),
            Some(226712),
            &self_tasks,
            Some(self_exe),
        ));
        // 3. 任意线程（Linux sysinfo thread_kind().is_some() == true）
        assert!(is_protected_process_entry(
            999001,
            true,
            Some(other_exe),
            Some(999000),
            Some(226712),
            &self_tasks,
            Some(self_exe),
        ));
        // 4. 同一可执行文件路径
        assert!(is_protected_process_entry(
            300001,
            false,
            Some(self_exe),
            Some(1),
            Some(226712),
            &self_tasks,
            Some(self_exe),
        ));
        // 5. 真正异路径、非线程、非本进程/子进程的外部实例不享受守卫（是否回收仍由所有权判定决定）
        assert!(!is_protected_process_entry(
            400001,
            false,
            Some(other_exe),
            Some(1),
            Some(226712),
            &self_tasks,
            Some(self_exe),
        ));
    }

    #[test]
    fn desktop_settings_preserve_agent_mode_policy_on_partial_close_action_update() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("desktop-settings.json");

        let saved = super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                close_action: Some("ask".into()),
                agent_mode_policy: Some("global".into()),
                agent_global_mode: Some("bypass".into()),
                ..Default::default()
            },
        );
        assert_eq!(saved.agent_mode_policy, "global");
        assert_eq!(saved.agent_global_mode, "bypass");

        // Close-prompt dialog only updates close_action; agent mode policy must survive intact.
        let after_close = super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                close_action: Some("tray".into()),
                agent_mode_policy: None,
                agent_global_mode: None,
                ..Default::default()
            },
        );
        assert_eq!(after_close.close_action, "tray");
        assert_eq!(after_close.agent_mode_policy, "global");
        assert_eq!(after_close.agent_global_mode, "bypass");

        // Unknown values normalize safely back to memory + build defaults.
        let normalized = super::normalize_desktop_settings(super::DesktopSettingsPayload {
            close_action: "".into(),
            agent_mode_policy: "invalid".into(),
            agent_global_mode: "invalid".into(),
            ..Default::default()
        });
        assert_eq!(normalized.close_action, "ask");
        assert_eq!(normalized.agent_mode_policy, "memory");
        assert_eq!(normalized.agent_global_mode, "build");
    }

    #[test]
    fn desktop_settings_load_tolerates_one_bad_field_without_resetting_others() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("desktop-settings.json");
        std::fs::write(
            &path,
            r#"{"close_action":"tray","agent_mode_policy":"global","agent_global_mode":null}"#,
        )
        .unwrap();
        let loaded = super::load_desktop_settings_payload_at(&path);
        assert_eq!(loaded.close_action, "tray");
        assert_eq!(loaded.agent_mode_policy, "global");
        assert_eq!(loaded.agent_global_mode, "build");
    }

    #[test]
    fn desktop_settings_runtime_switch_autostart_and_shortcut_round_trip() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("desktop-settings.json");
        std::fs::write(
            &path,
            r#"{"runtime_model_switch":true,"autostart":true,"toggle_shortcut":"Ctrl+Shift+K"}"#,
        )
        .unwrap();
        let loaded = super::load_desktop_settings_payload_at(&path);
        assert!(loaded.runtime_model_switch);
        assert!(loaded.autostart);
        assert_eq!(loaded.toggle_shortcut, "Ctrl+Shift+K");

        // A partial close-action write must preserve the new OS/runtime settings.
        let saved = super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                close_action: Some("tray".into()),
                ..Default::default()
            },
        );
        assert!(saved.runtime_model_switch);
        assert!(saved.autostart);
        assert_eq!(saved.toggle_shortcut, "Ctrl+Shift+K");

        // An explicitly empty shortcut means "disabled" and must survive.
        let cleared = super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                toggle_shortcut: Some(String::new()),
                ..Default::default()
            },
        );
        assert_eq!(cleared.toggle_shortcut, "");
        let reloaded = super::load_desktop_settings_payload_at(&path);
        assert_eq!(reloaded.toggle_shortcut, "");
    }

    #[test]
    fn desktop_settings_provider_label_defaults_off_and_round_trips() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("desktop-settings.json");
        std::fs::write(&path, r#"{"close_action":"tray"}"#).unwrap();
        assert!(!super::load_desktop_settings_payload_at(&path).show_provider_in_model_label);

        for enabled in [true, false] {
            let update = serde_json::from_value(serde_json::json!({
                "show_provider_in_model_label": enabled,
            }))
            .unwrap();
            let saved = super::merge_desktop_settings_at(&path, &update);
            assert_eq!(saved.show_provider_in_model_label, enabled);
            assert_eq!(saved.close_action, "tray");

            super::merge_desktop_settings_at(
                &path,
                &super::DesktopSettingsUpdate {
                    header_fold_enabled: Some(true),
                    ..Default::default()
                },
            );
            let reloaded = super::load_desktop_settings_payload_at(&path);
            assert_eq!(reloaded.show_provider_in_model_label, enabled);
        }
    }

    #[test]
    fn desktop_settings_autostart_error_round_trip_and_clears_on_toggle() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("desktop-settings.json");
        std::fs::write(
            &path,
            r#"{"autostart":true,"autostart_error":"Elevated autostart task requires running JeikCode as Administrator to disable"}"#,
        )
        .unwrap();
        let loaded = super::load_desktop_settings_payload_at(&path);
        assert_eq!(
            loaded.autostart_error.as_deref(),
            Some("Elevated autostart task requires running JeikCode as Administrator to disable")
        );

        // Saving an unrelated setting preserves autostart_error written by the desktop host.
        let preserved = super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                close_action: Some("tray".into()),
                ..Default::default()
            },
        );
        assert_eq!(preserved.autostart_error, loaded.autostart_error);

        // Saving with the same autostart value (e.g. pressing Ctrl+S on another tab)
        // must not erase an unresolved autostart error without re-applying it.
        let unchanged = super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                autostart: Some(true),
                ..Default::default()
            },
        );
        assert_eq!(unchanged.autostart_error, loaded.autostart_error);

        // Toggling autostart clears any stale error so the host can report the new attempt cleanly.
        let cleared = super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                autostart: Some(false),
                ..Default::default()
            },
        );
        assert!(cleared.autostart_error.is_none());
        assert!(super::load_desktop_settings_payload_at(&path)
            .autostart_error
            .is_none());
    }

    #[test]
    fn desktop_settings_hide_taskbar_icon_round_trip() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("desktop-settings.json");
        assert!(!super::load_desktop_settings_payload_at(&path).hide_taskbar_icon);
        let saved = super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                hide_taskbar_icon: Some(true),
                ..Default::default()
            },
        );
        assert!(saved.hide_taskbar_icon);
        assert_eq!(
            saved.hide_taskbar_icon_supported,
            cfg!(any(target_os = "windows", target_os = "linux"))
        );
        super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                close_action: Some("tray".into()),
                ..Default::default()
            },
        );
        assert!(super::load_desktop_settings_payload_at(&path).hide_taskbar_icon);
        super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                hide_taskbar_icon: Some(false),
                ..Default::default()
            },
        );
        assert!(!super::load_desktop_settings_payload_at(&path).hide_taskbar_icon);
    }

    #[test]
    fn desktop_settings_process_display_mode_round_trip() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("desktop-settings.json");

        // 全新安装默认展示关键细节
        assert_eq!(
            super::load_desktop_settings_payload_at(&path).process_display_mode,
            "key_details"
        );

        // 无该字段的老版本配置文件升级读取时默认展示关键细节，且不覆盖已有其他字段
        std::fs::write(&path, r#"{"close_action":"tray"}"#).unwrap();
        let upgraded = super::load_desktop_settings_payload_at(&path);
        assert_eq!(upgraded.process_display_mode, "key_details");
        assert_eq!(upgraded.close_action, "tray");

        // 用户显式切换为 full 后持久化保留，不受无关更新或后续读取影响
        let to_full = super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                process_display_mode: Some("FULL".into()),
                ..Default::default()
            },
        );
        assert_eq!(to_full.process_display_mode, "full");
        assert_eq!(
            super::load_desktop_settings_payload_at(&path).process_display_mode,
            "full"
        );

        // 修改其他设置时不得覆盖用户已配置的 process_display_mode
        let after_other = super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                close_action: Some("quit".into()),
                ..Default::default()
            },
        );
        assert_eq!(after_other.process_display_mode, "full");

        // 用户切回 key_details
        let back_to_key = super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                process_display_mode: Some("KEY_DETAILS".into()),
                ..Default::default()
            },
        );
        assert_eq!(back_to_key.process_display_mode, "key_details");

        // 非法值归一为默认 key_details
        let normalized = super::normalize_desktop_settings(super::DesktopSettingsPayload {
            process_display_mode: "unexpected".into(),
            ..Default::default()
        });
        assert_eq!(normalized.process_display_mode, "key_details");
    }

    #[test]
    fn desktop_settings_github_coauthor_round_trip() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("desktop-settings.json");

        assert!(super::load_desktop_settings_payload_at(&path).github_coauthor);

        let disabled = super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                github_coauthor: Some(false),
                ..Default::default()
            },
        );
        assert!(!disabled.github_coauthor);
        assert!(!super::load_desktop_settings_payload_at(&path).github_coauthor);

        let after_other = super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                close_action: Some("tray".into()),
                ..Default::default()
            },
        );
        assert!(!after_other.github_coauthor);

        let re_enabled = super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                github_coauthor: Some(true),
                ..Default::default()
            },
        );
        assert!(re_enabled.github_coauthor);
    }

    #[test]
    fn desktop_settings_merge_preserves_fields_written_by_other_writers() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("desktop-settings.json");
        std::fs::write(
            &path,
            r#"{
  "close_action": "ask",
  "agent_mode_policy": "global",
  "agent_global_mode": "plan",
  "future_window_geometry": { "width": 1280 }
}"#,
        )
        .unwrap();

        let saved = super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                close_action: Some("tray".into()),
                agent_mode_policy: None,
                agent_global_mode: None,
                ..Default::default()
            },
        );
        assert_eq!(saved.close_action, "tray");
        assert_eq!(saved.agent_mode_policy, "global");
        assert_eq!(saved.agent_global_mode, "plan");

        let written: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            written["future_window_geometry"]["width"], 1280,
            "a partial settings write must not drop fields owned by the desktop shell"
        );
    }

    #[test]
    fn validate_provider_name_allows_slashes_and_rejects_control_chars() {
        assert_eq!(
            validate_provider_name("deepseek-ai/DeepSeek-V3").unwrap(),
            "deepseek-ai/DeepSeek-V3"
        );
        assert_eq!(
            validate_provider_name("org/newapi/v1").unwrap(),
            "org/newapi/v1"
        );
        assert_eq!(
            validate_provider_name(r"team\provider").unwrap(),
            r"team\provider"
        );
        assert!(validate_provider_name("").is_err());
        assert!(validate_provider_name("   ").is_err());
        assert!(validate_provider_name(".").is_err());
        assert!(validate_provider_name("..").is_err());
        assert!(validate_provider_name("bad\nname").is_err());
        assert!(validate_provider_name("bad\0name").is_err());
    }

    #[test]
    #[serial_test::serial(context_settings)]
    fn context_settings_sync_and_strategy_switch_updates_shared_handle() {
        use jeikcode_config::config::{CompactionStrategyMode, ContextCompactionSettings};
        use jeikcode_kernel::message::CompactionStrategyKind;

        let initial = sync_shared_context_compaction_config(ContextCompactionSettings::default());
        assert_eq!(
            initial.compaction_strategy,
            CompactionStrategyKind::Precompute
        );
        assert!((initial.compact_threshold - 0.88).abs() < 1e-6);
        assert_eq!(initial.precompact_lead_tokens, 0);
        assert_eq!(initial.precompact_max_wait_secs, 10);
        assert_eq!(initial.compaction_summary_timeout_secs, 600);

        let updated = ContextCompactionSettings {
            compaction_strategy: CompactionStrategyMode::Legacy,
            compact_threshold: 0.80,
            precompact_lead_tokens: 60_000,
            precompact_max_threshold: 0.92,
            precompact_max_wait_secs: 25,
            compaction_summary_timeout_secs: 900,
            fresh_keep_ratio: 0.30,
            image_clean_scope: jeikcode_config::config::ImageCleanScopeMode::All,
            max_single_request_images: 20,
            max_history_images: 40,
            max_history_image_mb: 64,
            image_compression_mode: jeikcode_config::config::ImageCompressionMode::None,
        };
        let rt = sync_shared_context_compaction_config(updated);
        assert_eq!(
            rt.image_clean_scope,
            jeikcode_kernel::message::ImageCleanScopeKind::All
        );
        assert_eq!(rt.max_single_request_images, 20);
        assert_eq!(rt.max_history_images, 40);
        assert_eq!(rt.max_history_image_mb, 64);
        assert_eq!(
            rt.image_compression_mode,
            jeikcode_kernel::message::ImageCompressionModeKind::None
        );
        assert_eq!(rt.compaction_strategy, CompactionStrategyKind::Legacy);
        assert_eq!(rt.precompact_lead_tokens, 60_000);
        assert_eq!(rt.compaction_summary_timeout_secs, 900);
        let shared = shared_context_compaction_config();
        let guard = shared.read().expect("shared lock");
        assert_eq!(guard.compaction_strategy, CompactionStrategyKind::Legacy);
        assert!((guard.compact_threshold - 0.80).abs() < 1e-6);
        assert_eq!(guard.precompact_max_wait_secs, 25);
        assert!((guard.fresh_keep_ratio - 0.30).abs() < 1e-6);
        drop(guard);

        // 恢复默认值，避免污染同进程其余 Daemon 单测。
        let _ = sync_shared_context_compaction_config(ContextCompactionSettings::default());
    }

    #[test]
    fn desktop_settings_syncs_ui_preferences_with_validation() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("desktop-settings.json");

        let defaults = super::load_desktop_settings_payload_at(&path);
        assert_eq!(defaults.theme, "system");
        assert!(defaults.esc_undo_enabled);
        assert_eq!(defaults.chat_modified_file_action, "preview");
        assert!(!defaults.header_fold_enabled);

        let saved = super::merge_desktop_settings_at(
            &path,
            &super::DesktopSettingsUpdate {
                theme: Some("DARK".into()),
                esc_undo_enabled: Some(false),
                chat_modified_file_action: Some("DIFF".into()),
                header_fold_enabled: Some(true),
                ..Default::default()
            },
        );
        assert_eq!(saved.theme, "dark");
        assert!(!saved.esc_undo_enabled);
        assert_eq!(saved.chat_modified_file_action, "diff");
        assert!(saved.header_fold_enabled);

        let reloaded = super::load_desktop_settings_payload_at(&path);
        assert_eq!(reloaded.theme, "dark");
        assert!(!reloaded.esc_undo_enabled);
        assert_eq!(reloaded.chat_modified_file_action, "diff");
        assert!(reloaded.header_fold_enabled);
    }
}
