//! Authenticated HTTP APIs for modular system configuration:
//! - `GET/POST /api/config/runtime` (`[tools.*]`, `[mcp.session]`, `[coding]` timeouts, `[subagent]`, `[web_search]`)
//! - `GET/POST /api/config/network` (`[network.proxy]`)
//! - `GET/POST /api/config/general` (`[ui].ai_session_naming`, `github_logo`, `auto_update*`, auxiliary model roles)

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use jeikcode_config::config::{Config, ToolTimeoutsConfig};
use jeikcode_config::proxy::{apply_process_proxy_config, ProxyConfig, ProxyMode};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use crate::api_config::{load_config, update_config};
use crate::{json_error, AppState};

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    serde::Deserialize::deserialize(deserializer).map(Some)
}

fn clean_opt_text(raw: Option<String>) -> Result<Option<String>, String> {
    let Some(val) = raw else {
        return Ok(None);
    };
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.contains('\0')
        || trimmed.contains('\n')
        || trimmed.contains('\r')
        || trimmed.contains('\t')
    {
        return Err("Configuration value cannot contain control characters".to_string());
    }
    Ok(Some(trimmed.to_string()))
}

fn normalize_web_search_provider(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower == "duckduckgo" || lower == "ddg" {
        "duckduckgo".to_string()
    } else {
        "exa".to_string()
    }
}

fn normalize_no_fold_tools(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for raw in items {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let s = trimmed.to_string();
        if seen.insert(s.clone()) {
            out.push(s);
        }
    }
    out
}

// ============================================================================
// Runtime Settings (/api/config/runtime)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct BashRuntimePayload {
    pub max_timeout_secs: u64,
    pub wakeup_ladder_secs: [u64; 3],
    pub pty_pulse_interval_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct ToolTimeoutsPayload {
    pub search_secs: u64,
    pub web_request_secs: u64,
    pub mcp_secs: u64,
    pub skill_cmd_secs: u64,
    pub hook_secs: u64,
    pub fs_gate_secs: u64,
}

fn normalize_tool_timeouts(cfg: &ToolTimeoutsConfig) -> ToolTimeoutsConfig {
    ToolTimeoutsConfig {
        search_secs: cfg.search_secs.max(1),
        web_request_secs: cfg.web_request_secs.max(1),
        mcp_secs: cfg.mcp_secs.max(1),
        skill_cmd_secs: cfg.skill_cmd_secs.max(1),
        hook_secs: cfg.hook_secs.max(1),
        fs_gate_secs: cfg.fs_gate_secs.max(1),
    }
}

impl From<&ToolTimeoutsConfig> for ToolTimeoutsPayload {
    fn from(cfg: &ToolTimeoutsConfig) -> Self {
        let norm = normalize_tool_timeouts(cfg);
        Self {
            search_secs: norm.search_secs,
            web_request_secs: norm.web_request_secs,
            mcp_secs: norm.mcp_secs,
            skill_cmd_secs: norm.skill_cmd_secs,
            hook_secs: norm.hook_secs,
            fs_gate_secs: norm.fs_gate_secs,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct CodingTimeoutsPayload {
    pub connect_timeout_secs: u64,
    pub open_timeout_secs: u64,
    pub ttft_secs: u64,
    pub transition_secs: u64,
    pub streaming_sliding_secs: u64,
    pub first_token_timeout_retries: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct SubagentRuntimePayload {
    pub max_rounds: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct WebSearchRuntimePayload {
    pub provider: String,
    pub has_api_key: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct RuntimeSettingsPayload {
    pub bash: BashRuntimePayload,
    pub tool_timeouts: ToolTimeoutsPayload,
    pub mcp_session_idle_ttl_secs: u64,
    pub mcp_initial_connect_wait_secs: u64,
    pub coding: CodingTimeoutsPayload,
    pub subagent: SubagentRuntimePayload,
    pub tool_output_no_fold_tools: Vec<String>,
    pub web_search: WebSearchRuntimePayload,
}

impl From<&Config> for RuntimeSettingsPayload {
    fn from(cfg: &Config) -> Self {
        Self {
            bash: BashRuntimePayload {
                max_timeout_secs: cfg.tools.bash.max_timeout_secs.max(10),
                wakeup_ladder_secs: cfg.tools.bash.normalized_wakeup_ladder(),
                pty_pulse_interval_secs: cfg.tools.bash.normalized_pty_pulse_interval_secs(),
            },
            tool_timeouts: ToolTimeoutsPayload::from(&cfg.tools.timeouts),
            mcp_session_idle_ttl_secs: cfg.mcp.session.idle_ttl_secs,
            mcp_initial_connect_wait_secs: cfg.mcp.session.sanitized().initial_connect_wait_secs,
            coding: CodingTimeoutsPayload {
                connect_timeout_secs: cfg.coding.connect_timeout_secs.max(1),
                open_timeout_secs: cfg.coding.open_timeout_secs.max(1),
                ttft_secs: cfg.coding.ttft_secs.max(1),
                transition_secs: cfg.coding.transition_secs.max(1),
                streaming_sliding_secs: cfg.coding.streaming_sliding_secs.max(1),
                first_token_timeout_retries: cfg.coding.first_token_timeout_retries,
            },
            subagent: SubagentRuntimePayload {
                max_rounds: cfg.subagent.max_rounds,
            },
            tool_output_no_fold_tools: cfg.tools.tool_output.no_fold_tools.clone(),
            web_search: WebSearchRuntimePayload {
                provider: normalize_web_search_provider(&cfg.web_search.provider),
                has_api_key: cfg
                    .web_search
                    .api_key
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty()),
            },
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct BashRuntimePatch {
    #[serde(default)]
    pub max_timeout_secs: Option<u64>,
    #[serde(default)]
    pub wakeup_ladder_secs: Option<[u64; 3]>,
    #[serde(default)]
    pub pty_pulse_interval_secs: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct ToolTimeoutsPatch {
    #[serde(default)]
    pub search_secs: Option<u64>,
    #[serde(default)]
    pub web_request_secs: Option<u64>,
    #[serde(default)]
    pub mcp_secs: Option<u64>,
    #[serde(default)]
    pub skill_cmd_secs: Option<u64>,
    #[serde(default)]
    pub hook_secs: Option<u64>,
    #[serde(default)]
    pub fs_gate_secs: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct CodingTimeoutsPatch {
    #[serde(default)]
    pub connect_timeout_secs: Option<u64>,
    #[serde(default)]
    pub open_timeout_secs: Option<u64>,
    #[serde(default)]
    pub ttft_secs: Option<u64>,
    #[serde(default)]
    pub transition_secs: Option<u64>,
    #[serde(default)]
    pub streaming_sliding_secs: Option<u64>,
    #[serde(default)]
    pub first_token_timeout_retries: Option<u32>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct SubagentRuntimePatch {
    #[serde(default)]
    pub max_rounds: Option<u32>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct WebSearchRuntimePatch {
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub api_key: Option<Option<String>>,
    #[serde(default)]
    pub clear_api_key: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct RuntimeSettingsPatch {
    #[serde(default)]
    pub bash: Option<BashRuntimePatch>,
    #[serde(default)]
    pub tool_timeouts: Option<ToolTimeoutsPatch>,
    #[serde(default)]
    pub mcp_session_idle_ttl_secs: Option<u64>,
    #[serde(default)]
    pub mcp_initial_connect_wait_secs: Option<u64>,
    #[serde(default)]
    pub coding: Option<CodingTimeoutsPatch>,
    #[serde(default)]
    pub subagent: Option<SubagentRuntimePatch>,
    #[serde(default)]
    pub tool_output_no_fold_tools: Option<Vec<String>>,
    #[serde(default)]
    pub web_search: Option<WebSearchRuntimePatch>,
}

fn apply_runtime_patch_to_config(
    cfg: &mut Config,
    patch: RuntimeSettingsPatch,
) -> Result<(), anyhow::Error> {
    if let Some(bash) = patch.bash {
        if let Some(secs) = bash.max_timeout_secs {
            cfg.tools.bash.max_timeout_secs = secs.max(10);
        }
        if let Some(ladder) = bash.wakeup_ladder_secs {
            cfg.tools.bash.wakeup_ladder_secs =
                jeikcode_config::config::normalize_bash_wakeup_ladder_secs(ladder);
        }
        if let Some(secs) = bash.pty_pulse_interval_secs {
            cfg.tools.bash.pty_pulse_interval_secs =
                jeikcode_config::config::normalize_bash_pty_pulse_interval_secs(secs);
        }
    }
    if let Some(timeouts) = patch.tool_timeouts {
        if let Some(v) = timeouts.search_secs {
            cfg.tools.timeouts.search_secs = v;
        }
        if let Some(v) = timeouts.web_request_secs {
            cfg.tools.timeouts.web_request_secs = v;
        }
        if let Some(v) = timeouts.mcp_secs {
            cfg.tools.timeouts.mcp_secs = v;
        }
        if let Some(v) = timeouts.skill_cmd_secs {
            cfg.tools.timeouts.skill_cmd_secs = v;
        }
        if let Some(v) = timeouts.hook_secs {
            cfg.tools.timeouts.hook_secs = v;
        }
        if let Some(v) = timeouts.fs_gate_secs {
            cfg.tools.timeouts.fs_gate_secs = v;
        }
        cfg.tools.timeouts = normalize_tool_timeouts(&cfg.tools.timeouts);
    }
    if let Some(ttl) = patch.mcp_session_idle_ttl_secs {
        cfg.mcp.session.idle_ttl_secs = ttl;
    }
    if let Some(wait_secs) = patch.mcp_initial_connect_wait_secs {
        cfg.mcp.session.initial_connect_wait_secs = wait_secs.clamp(
            jeikcode_config::config::MIN_MCP_INITIAL_CONNECT_WAIT_SECS,
            jeikcode_config::config::MAX_MCP_INITIAL_CONNECT_WAIT_SECS,
        );
    }
    if let Some(coding) = patch.coding {
        if let Some(v) = coding.connect_timeout_secs {
            cfg.coding.connect_timeout_secs = v.max(1);
        }
        if let Some(v) = coding.open_timeout_secs {
            cfg.coding.open_timeout_secs = v.max(1);
        }
        if let Some(v) = coding.ttft_secs {
            cfg.coding.ttft_secs = v.max(1);
        }
        if let Some(v) = coding.transition_secs {
            cfg.coding.transition_secs = v.max(1);
        }
        if let Some(v) = coding.streaming_sliding_secs {
            cfg.coding.streaming_sliding_secs = v.max(1);
        }
        if let Some(v) = coding.first_token_timeout_retries {
            cfg.coding.first_token_timeout_retries = v.min(20);
        }
    }
    if let Some(subagent) = patch.subagent {
        if let Some(rounds) = subagent.max_rounds {
            cfg.subagent.max_rounds = rounds;
        }
    }
    if let Some(tools) = patch.tool_output_no_fold_tools {
        cfg.tools.tool_output.no_fold_tools = normalize_no_fold_tools(tools);
    }
    if let Some(ws) = patch.web_search {
        if let Some(provider) = ws.provider {
            cfg.web_search.provider = normalize_web_search_provider(&provider);
        }
        if ws.clear_api_key == Some(true) {
            cfg.web_search.api_key = None;
        } else if let Some(key_opt) = ws.api_key {
            match key_opt {
                None => cfg.web_search.api_key = None,
                Some(raw) => {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        cfg.web_search.api_key = None;
                    } else {
                        cfg.web_search.api_key = Some(trimmed.to_string());
                    }
                }
            }
        }
    }
    Ok(())
}

/// `GET /api/config/runtime` — read tools, timeouts, subagent, and web_search runtime settings.
pub(crate) async fn get_runtime_settings() -> impl IntoResponse {
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };
    Json(RuntimeSettingsPayload::from(&config)).into_response()
}

/// `POST /api/config/runtime` — persist runtime settings and refresh active/idle sessions.
pub(crate) async fn post_runtime_settings(
    State(state): State<AppState>,
    Json(patch): Json<RuntimeSettingsPatch>,
) -> impl IntoResponse {
    let config = match update_config(|cfg| apply_runtime_patch_to_config(cfg, patch)) {
        Ok(c) => c,
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };
    let _ = crate::reload_capabilities_and_live_runtime_status(&state, false, false, None).await;
    Json(RuntimeSettingsPayload::from(&config)).into_response()
}

// ============================================================================
// Network Proxy Settings (/api/config/network)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct ProxySettingsPayload {
    pub mode: ProxyMode,
    pub http: String,
    pub https: String,
    pub all: String,
    pub no_proxy: String,
}

impl From<&ProxyConfig> for ProxySettingsPayload {
    fn from(cfg: &ProxyConfig) -> Self {
        Self {
            mode: cfg.mode,
            http: cfg.http.clone().unwrap_or_default(),
            https: cfg.https.clone().unwrap_or_default(),
            all: cfg.all.clone().unwrap_or_default(),
            no_proxy: cfg.no_proxy.clone().unwrap_or_default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct NetworkSettingsPayload {
    pub proxy: ProxySettingsPayload,
}

impl From<&Config> for NetworkSettingsPayload {
    fn from(cfg: &Config) -> Self {
        Self {
            proxy: ProxySettingsPayload::from(&cfg.network.proxy),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct ProxySettingsPatch {
    #[serde(default)]
    pub mode: Option<ProxyMode>,
    #[serde(default)]
    pub http: Option<String>,
    #[serde(default)]
    pub https: Option<String>,
    #[serde(default)]
    pub all: Option<String>,
    #[serde(default)]
    pub no_proxy: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct NetworkSettingsPatch {
    #[serde(default)]
    pub proxy: Option<ProxySettingsPatch>,
}

fn apply_network_patch_to_config(
    cfg: &mut Config,
    patch: NetworkSettingsPatch,
) -> Result<(), String> {
    if let Some(proxy) = patch.proxy {
        if let Some(mode) = proxy.mode {
            cfg.network.proxy.mode = mode;
        }
        if let Some(http) = proxy.http {
            cfg.network.proxy.http = clean_opt_text(Some(http))?;
        }
        if let Some(https) = proxy.https {
            cfg.network.proxy.https = clean_opt_text(Some(https))?;
        }
        if let Some(all) = proxy.all {
            cfg.network.proxy.all = clean_opt_text(Some(all))?;
        }
        if let Some(no_proxy) = proxy.no_proxy {
            cfg.network.proxy.no_proxy = clean_opt_text(Some(no_proxy))?;
        }
    }
    Ok(())
}

/// `GET /api/config/network` — read outbound `[network.proxy]` configuration.
pub(crate) async fn get_network_settings() -> impl IntoResponse {
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };
    Json(NetworkSettingsPayload::from(&config)).into_response()
}

/// `POST /api/config/network` — update `[network.proxy]` and apply process env immediately.
pub(crate) async fn post_network_settings(
    Json(patch): Json<NetworkSettingsPatch>,
) -> impl IntoResponse {
    let mut validation_error: Option<String> = None;
    let res = update_config(|cfg| match apply_network_patch_to_config(cfg, patch) {
        Ok(()) => Ok(()),
        Err(msg) => {
            validation_error = Some(msg.clone());
            Err(anyhow::anyhow!(msg))
        }
    });
    if let Some(msg) = validation_error {
        return json_error(StatusCode::BAD_REQUEST, msg).into_response();
    }
    let config = match res {
        Ok(c) => c,
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };
    apply_process_proxy_config(&config.network.proxy);
    Json(NetworkSettingsPayload::from(&config)).into_response()
}

// ============================================================================
// General Settings (/api/config/general)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct GeneralSettingsPayload {
    pub ai_session_naming: bool,
    pub github_logo: bool,
    pub auto_update: bool,
    pub auto_update_interval_mins: u64,
    pub vision_preprocessor_provider: Option<String>,
    pub evaluator_provider: Option<String>,
}

impl From<&Config> for GeneralSettingsPayload {
    fn from(cfg: &Config) -> Self {
        Self {
            ai_session_naming: cfg.ui.ai_session_naming,
            github_logo: cfg.github_logo,
            auto_update: cfg.auto_update,
            auto_update_interval_mins: cfg.auto_update_interval_mins.clamp(5, 1440),
            vision_preprocessor_provider: cfg.vision_preprocessor_provider.clone(),
            evaluator_provider: cfg.evaluator_provider.clone(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct GeneralSettingsPatch {
    #[serde(default)]
    pub ai_session_naming: Option<bool>,
    #[serde(default)]
    pub github_logo: Option<bool>,
    #[serde(default)]
    pub auto_update: Option<bool>,
    #[serde(default)]
    pub auto_update_interval_mins: Option<u64>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub vision_preprocessor_provider: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub evaluator_provider: Option<Option<String>>,
}

fn apply_general_patch_to_config(
    cfg: &mut Config,
    patch: GeneralSettingsPatch,
) -> Result<(), String> {
    if let Some(enabled) = patch.ai_session_naming {
        cfg.ui.ai_session_naming = enabled;
    }
    if let Some(enabled) = patch.github_logo {
        cfg.github_logo = enabled;
    }
    if let Some(enabled) = patch.auto_update {
        cfg.auto_update = enabled;
    }
    if let Some(mins) = patch.auto_update_interval_mins {
        cfg.auto_update_interval_mins = mins.clamp(5, 1440);
    }
    if let Some(vision) = patch.vision_preprocessor_provider {
        cfg.vision_preprocessor_provider = clean_opt_text(vision)?;
    }
    if let Some(evaluator) = patch.evaluator_provider {
        cfg.evaluator_provider = clean_opt_text(evaluator)?;
    }
    Ok(())
}

/// `GET /api/config/general` — read general system flags and auxiliary model role bindings.
pub(crate) async fn get_general_settings() -> impl IntoResponse {
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };
    Json(GeneralSettingsPayload::from(&config)).into_response()
}

/// `POST /api/config/general` — partially update general settings & auxiliary model roles.
pub(crate) async fn post_general_settings(
    State(state): State<AppState>,
    Json(patch): Json<GeneralSettingsPatch>,
) -> impl IntoResponse {
    let needs_runtime_reload = patch.vision_preprocessor_provider.is_some()
        || patch.evaluator_provider.is_some()
        || patch.ai_session_naming.is_some();
    let mut validation_error: Option<String> = None;
    let res = update_config(|cfg| match apply_general_patch_to_config(cfg, patch) {
        Ok(()) => Ok(()),
        Err(msg) => {
            validation_error = Some(msg.clone());
            Err(anyhow::anyhow!(msg))
        }
    });
    if let Some(msg) = validation_error {
        return json_error(StatusCode::BAD_REQUEST, msg).into_response();
    }
    let config = match res {
        Ok(c) => c,
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };
    if needs_runtime_reload {
        let _ =
            crate::reload_capabilities_and_live_runtime_status(&state, false, false, None).await;
    }
    Json(GeneralSettingsPayload::from(&config)).into_response()
}

// Unused helper check to ensure ConfigStore stays aligned when testing standalone helpers.
#[cfg(test)]
fn update_isolated_store<E: std::fmt::Display>(
    store: &jeikcode_config::ConfigStore,
    mutate: impl FnOnce(&mut Config) -> Result<(), E>,
) -> Config {
    store
        .update(|cfg| mutate(cfg).map_err(|e| anyhow::anyhow!("{e}")))
        .unwrap()
        .snapshot
        .config
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use axum::response::Response;
    use jeikcode_config::ConfigStore;

    async fn json_body(resp: Response) -> serde_json::Value {
        let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[test]
    fn runtime_patch_handles_empty_no_fold_tools_and_web_search_secret_lifecycle() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = ConfigStore::new(tmp.path().join("config.toml"));
        std::fs::write(store.path(), "").unwrap();

        let initial = RuntimeSettingsPayload::from(&store.read().unwrap().config);
        assert_eq!(initial.bash.max_timeout_secs, 3600);
        assert_eq!(initial.bash.wakeup_ladder_secs, [60, 120, 240]);
        assert_eq!(initial.bash.pty_pulse_interval_secs, 30);
        assert_eq!(initial.tool_timeouts.search_secs, 30);
        assert_eq!(initial.coding.connect_timeout_secs, 10);
        assert_eq!(initial.subagent.max_rounds, 300);
        assert_eq!(
            initial.tool_output_no_fold_tools,
            vec!["code_explore", "web_search"]
        );
        assert_eq!(initial.web_search.provider, "exa");
        assert!(!initial.web_search.has_api_key);

        // Save key, switch provider, clear whitelist completely (`[]`), adjust timeouts.
        let patch: RuntimeSettingsPatch = serde_json::from_value(serde_json::json!({
            "bash": { "max_timeout_secs": 3, "wakeup_ladder_secs": [300, 10, 20], "pty_pulse_interval_secs": 999 },
            "tool_timeouts": { "web_request_secs": 120, "mcp_secs": 0 },
            "mcp_session_idle_ttl_secs": 0,
            "mcp_initial_connect_wait_secs": 10,
            "coding": { "connect_timeout_secs": 25, "transition_secs": 420 },
            "subagent": { "max_rounds": 150 },
            "tool_output_no_fold_tools": [],
            "web_search": { "provider": "ddg", "api_key": "  secret-exa-key  " }
        }))
        .unwrap();
        let saved_cfg = update_isolated_store(&store, |c| apply_runtime_patch_to_config(c, patch));
        let reloaded_cfg = Config::load(store.path()).unwrap();
        let payload = RuntimeSettingsPayload::from(&reloaded_cfg);

        assert_eq!(payload.bash.max_timeout_secs, 10, "clamped min 10s");
        assert_eq!(
            payload.bash.wakeup_ladder_secs,
            [270, 270, 270],
            "ladder clamps to 270 and enforces non-decreasing order"
        );
        assert_eq!(
            payload.bash.pty_pulse_interval_secs, 240,
            "PTY pulse interval clamps to 240"
        );
        assert_eq!(payload.tool_timeouts.web_request_secs, 120);
        assert_eq!(payload.tool_timeouts.mcp_secs, 1, "normalized min 1s");
        assert_eq!(payload.mcp_session_idle_ttl_secs, 0);
        assert_eq!(
            payload.mcp_initial_connect_wait_secs, 20,
            "values below 20s are clamped up"
        );
        assert_eq!(payload.coding.connect_timeout_secs, 25);
        assert_eq!(payload.coding.transition_secs, 420);
        assert_eq!(payload.subagent.max_rounds, 150);
        assert!(
            payload.tool_output_no_fold_tools.is_empty(),
            "clearing no_fold_tools to [] must persist across reload"
        );
        assert_eq!(payload.web_search.provider, "duckduckgo");
        assert!(payload.web_search.has_api_key);
        let json_str = serde_json::to_string(&payload).unwrap();
        assert!(!json_str.contains("secret-exa-key"));
        assert_eq!(
            saved_cfg.web_search.api_key.as_deref(),
            Some("secret-exa-key")
        );

        // Omitting `api_key` on subsequent save must NOT wipe existing key.
        let keep_key_patch: RuntimeSettingsPatch = serde_json::from_value(serde_json::json!({
            "web_search": { "provider": "exa" }
        }))
        .unwrap();
        let after_keep =
            update_isolated_store(&store, |c| apply_runtime_patch_to_config(c, keep_key_patch));
        assert_eq!(
            after_keep.web_search.api_key.as_deref(),
            Some("secret-exa-key")
        );

        // Explicit `clear_api_key: true` clears the stored secret.
        let clear_patch: RuntimeSettingsPatch = serde_json::from_value(serde_json::json!({
            "web_search": { "provider": "exa", "clear_api_key": true }
        }))
        .unwrap();
        let after_clear =
            update_isolated_store(&store, |c| apply_runtime_patch_to_config(c, clear_patch));
        assert!(after_clear.web_search.api_key.is_none());
    }

    #[test]
    fn general_patch_preserves_omitted_role_fields_and_clamps_interval() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = ConfigStore::new(tmp.path().join("config.toml"));

        let roles_patch: GeneralSettingsPatch = serde_json::from_value(serde_json::json!({
            "vision_preprocessor_provider": "claude-3-7-sonnet",
            "evaluator_provider": "o3-mini"
        }))
        .unwrap();
        let after_roles =
            update_isolated_store(&store, |c| apply_general_patch_to_config(c, roles_patch));
        assert_eq!(
            after_roles.vision_preprocessor_provider.as_deref(),
            Some("claude-3-7-sonnet")
        );
        assert_eq!(after_roles.evaluator_provider.as_deref(), Some("o3-mini"));

        // Simulates SystemSettingsDialog saving desktop general flags without auxiliary roles.
        let flags_patch: GeneralSettingsPatch = serde_json::from_value(serde_json::json!({
            "ai_session_naming": false,
            "github_logo": false,
            "auto_update": true,
            "auto_update_interval_mins": 1
        }))
        .unwrap();
        let after_flags =
            update_isolated_store(&store, |c| apply_general_patch_to_config(c, flags_patch));
        let payload = GeneralSettingsPayload::from(&after_flags);
        assert!(!payload.ai_session_naming);
        assert!(!payload.github_logo);
        assert!(payload.auto_update);
        assert_eq!(payload.auto_update_interval_mins, 5, "clamped min 5 mins");
        assert_eq!(
            payload.vision_preprocessor_provider.as_deref(),
            Some("claude-3-7-sonnet"),
            "omitted auxiliary role must be preserved"
        );
        assert_eq!(payload.evaluator_provider.as_deref(), Some("o3-mini"));

        // Explicit null clears auxiliary roles.
        let clear_roles: GeneralSettingsPatch = serde_json::from_value(serde_json::json!({
            "vision_preprocessor_provider": null,
            "evaluator_provider": ""
        }))
        .unwrap();
        let cleared =
            update_isolated_store(&store, |c| apply_general_patch_to_config(c, clear_roles));
        assert!(cleared.vision_preprocessor_provider.is_none());
        assert!(cleared.evaluator_provider.is_none());
    }

    #[test]
    fn network_patch_normalizes_empty_strings_and_proxy_mode() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = ConfigStore::new(tmp.path().join("config.toml"));

        let set_patch: NetworkSettingsPatch = serde_json::from_value(serde_json::json!({
            "proxy": {
                "mode": "default_proxy",
                "http": " http://127.0.0.1:7890 ",
                "https": "",
                "all": "socks5://127.0.0.1:7891",
                "no_proxy": " localhost, 127.0.0.1 "
            }
        }))
        .unwrap();
        let updated =
            update_isolated_store(&store, |c| apply_network_patch_to_config(c, set_patch));
        assert_eq!(updated.network.proxy.mode, ProxyMode::DefaultProxy);
        assert_eq!(
            updated.network.proxy.http.as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert!(updated.network.proxy.https.is_none());
        assert_eq!(
            updated.network.proxy.all.as_deref(),
            Some("socks5://127.0.0.1:7891")
        );
        assert_eq!(
            updated.network.proxy.no_proxy.as_deref(),
            Some("localhost, 127.0.0.1")
        );
        let payload = NetworkSettingsPayload::from(&updated);
        assert_eq!(payload.proxy.https, "");
        assert_eq!(payload.proxy.http, "http://127.0.0.1:7890");
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn daemon_config_module_http_handlers_round_trip() {
        let home = crate::tests::ScopedChatHome::new();
        let state = crate::tests::chat_test_state(&home);

        let rt_res = post_runtime_settings(
            State(state.clone()),
            Json(
                serde_json::from_value(serde_json::json!({
                    "web_search": { "provider": "duckduckgo" },
                    "subagent": { "max_rounds": 240 }
                }))
                .unwrap(),
            ),
        )
        .await
        .into_response();
        assert_eq!(rt_res.status(), StatusCode::OK);
        let rt_json = json_body(rt_res).await;
        assert_eq!(rt_json["web_search"]["provider"], "duckduckgo");
        assert_eq!(rt_json["subagent"]["max_rounds"], 240);

        let rt_get = json_body(get_runtime_settings().await.into_response()).await;
        assert_eq!(rt_get["web_search"]["provider"], "duckduckgo");

        let net_res = post_network_settings(Json(
            serde_json::from_value(serde_json::json!({
                "proxy": { "mode": "no_proxy", "http": "" }
            }))
            .unwrap(),
        ))
        .await
        .into_response();
        assert_eq!(net_res.status(), StatusCode::OK);
        let net_get = json_body(get_network_settings().await.into_response()).await;
        assert_eq!(net_get["proxy"]["mode"], "no_proxy");

        let gen_res = post_general_settings(
            State(state),
            Json(
                serde_json::from_value(serde_json::json!({
                    "ai_session_naming": false,
                    "vision_preprocessor_provider": "vl-model"
                }))
                .unwrap(),
            ),
        )
        .await
        .into_response();
        assert_eq!(gen_res.status(), StatusCode::OK);
        let gen_get = json_body(get_general_settings().await.into_response()).await;
        assert_eq!(gen_get["ai_session_naming"], false);
        assert_eq!(gen_get["vision_preprocessor_provider"], "vl-model");

        // Restore process env proxy to FollowSystem cleanly.
        apply_process_proxy_config(&ProxyConfig::default());
    }
}
