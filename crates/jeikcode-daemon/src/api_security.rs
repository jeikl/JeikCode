//! Authenticated HTTP API for outbound network security policy (`[security.network]`).

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use jeikcode_config::security::{NetworkPolicyConfig, NetworkSecurityConfig, NetworkSecurityMode};
use serde::{Deserialize, Serialize};

use crate::api_config::{load_config, update_config};
use crate::json_error;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct NetworkSecurityPayload {
    pub web_fetch: NetworkPolicyConfig,
    pub upstream_models: NetworkPolicyConfig,
    pub webui_token_ttl_secs: u64,
}

impl From<NetworkSecurityConfig> for NetworkSecurityPayload {
    fn from(cfg: NetworkSecurityConfig) -> Self {
        let normalized = cfg.normalized();
        Self {
            web_fetch: normalized.web_fetch,
            upstream_models: normalized.upstream_models,
            webui_token_ttl_secs: normalized.webui_token_ttl_secs,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct NetworkSecurityPatch {
    #[serde(default)]
    pub web_fetch: Option<NetworkPolicyPatch>,
    #[serde(default)]
    pub upstream_models: Option<NetworkPolicyPatch>,
    #[serde(default)]
    pub webui_token_ttl_secs: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct NetworkPolicyPatch {
    #[serde(default)]
    pub mode: Option<NetworkSecurityMode>,
    #[serde(default)]
    pub allow_loopback: Option<bool>,
    #[serde(default)]
    pub allow_private: Option<bool>,
    #[serde(default)]
    pub allow_link_local: Option<bool>,
    #[serde(default)]
    pub allow_cgnat: Option<bool>,
    #[serde(default)]
    pub allow_whitelist: Option<bool>,
    #[serde(default)]
    pub whitelist: Option<Vec<String>>,
    #[serde(default)]
    pub require_intranet_https: Option<bool>,
    #[serde(default)]
    pub require_public_https: Option<bool>,
}

fn apply_policy_patch(
    current: &NetworkPolicyConfig,
    patch: &NetworkPolicyPatch,
) -> NetworkPolicyConfig {
    let mut next = current.clone();
    if let Some(mode) = patch.mode {
        next.mode = mode;
    }
    if let Some(v) = patch.allow_loopback {
        next.allow_loopback = v;
    }
    if let Some(v) = patch.allow_private {
        next.allow_private = v;
    }
    if let Some(v) = patch.allow_link_local {
        next.allow_link_local = v;
    }
    if let Some(v) = patch.allow_cgnat {
        next.allow_cgnat = v;
    }
    if let Some(v) = patch.allow_whitelist {
        next.allow_whitelist = v;
    }
    if let Some(ref entries) = patch.whitelist {
        next.whitelist = jeikcode_config::security::normalize_whitelist(entries);
    }
    if let Some(v) = patch.require_intranet_https {
        next.require_intranet_https = v;
    }
    if let Some(v) = patch.require_public_https {
        next.require_public_https = v;
    }
    next.normalized()
}

/// GET /api/config/security/network — read the current `[security.network]` policy.
pub(crate) async fn get_network_security() -> impl IntoResponse {
    let config = match load_config() {
        Ok(c) => c,
        Err(e) => {
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
        }
    };
    Json(NetworkSecurityPayload::from(config.security.network)).into_response()
}

/// POST /api/config/security/network — update `[security.network]` and reload config.
pub(crate) async fn post_network_security(
    Json(patch): Json<NetworkSecurityPatch>,
) -> impl IntoResponse {
    let config = match update_config(|cfg| {
        if let Some(ref wf) = patch.web_fetch {
            cfg.security.network.web_fetch =
                apply_policy_patch(&cfg.security.network.web_fetch, wf);
        }
        if let Some(ref um) = patch.upstream_models {
            cfg.security.network.upstream_models =
                apply_policy_patch(&cfg.security.network.upstream_models, um);
        }
        if let Some(ttl) = patch.webui_token_ttl_secs {
            cfg.security.network.webui_token_ttl_secs = ttl;
        }
        cfg.security.network = cfg.security.network.normalized();
        Ok(())
    }) {
        Ok(c) => c,
        Err(e) => {
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
        }
    };
    crate::auth_token::set_webui_token_ttl_secs(config.security.network.webui_token_ttl_secs);
    Json(NetworkSecurityPayload::from(config.security.network)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use axum::response::Response;

    async fn json_body(resp: Response) -> serde_json::Value {
        let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn network_security_get_and_post_round_trip() {
        let initial = get_network_security().await.into_response();
        assert_eq!(initial.status(), StatusCode::OK);
        let initial_json = json_body(initial).await;
        assert_eq!(initial_json["web_fetch"]["mode"], "strict");
        assert_eq!(initial_json["upstream_models"]["mode"], "local");

        let updated = post_network_security(Json(NetworkSecurityPatch {
            web_fetch: Some(NetworkPolicyPatch {
                mode: Some(NetworkSecurityMode::Custom),
                allow_loopback: Some(true),
                allow_private: Some(false),
                allow_link_local: Some(false),
                allow_cgnat: Some(true),
                allow_whitelist: Some(true),
                whitelist: Some(vec!["192.168.1.10".into(), "10.0.0.0/8".into()]),
                require_intranet_https: Some(true),
                require_public_https: Some(true),
            }),
            upstream_models: Some(NetworkPolicyPatch {
                mode: Some(NetworkSecurityMode::Strict),
                allow_loopback: Some(true), // normalized away under Strict
                ..Default::default()
            }),
            webui_token_ttl_secs: Some(3600),
        }))
        .await
        .into_response();
        assert_eq!(updated.status(), StatusCode::OK);
        let updated_json = json_body(updated).await;
        assert_eq!(updated_json["webui_token_ttl_secs"], 3600);
        assert_eq!(updated_json["web_fetch"]["mode"], "custom");
        assert_eq!(updated_json["web_fetch"]["allow_loopback"], true);
        assert_eq!(updated_json["web_fetch"]["allow_private"], false);
        assert_eq!(updated_json["web_fetch"]["allow_cgnat"], true);
        assert_eq!(updated_json["web_fetch"]["allow_whitelist"], true);
        assert_eq!(
            updated_json["web_fetch"]["whitelist"],
            serde_json::json!(["192.168.1.10/32", "10.0.0.0/8"])
        );
        assert_eq!(updated_json["web_fetch"]["require_intranet_https"], true);
        assert_eq!(updated_json["web_fetch"]["require_public_https"], true);
        assert_eq!(updated_json["upstream_models"]["mode"], "strict");
        assert_eq!(updated_json["upstream_models"]["allow_loopback"], false);
        assert_eq!(updated_json["upstream_models"]["allow_whitelist"], false);

        // Verify IntranetHttps round-trip via API.
        let intranet_https_res = post_network_security(Json(NetworkSecurityPatch {
            web_fetch: Some(NetworkPolicyPatch {
                mode: Some(NetworkSecurityMode::IntranetHttps),
                ..Default::default()
            }),
            upstream_models: Some(NetworkPolicyPatch {
                mode: Some(NetworkSecurityMode::IntranetHttps),
                ..Default::default()
            }),
            webui_token_ttl_secs: None,
        }))
        .await
        .into_response();
        assert_eq!(intranet_https_res.status(), StatusCode::OK);
        let intranet_https_json = json_body(intranet_https_res).await;
        assert_eq!(intranet_https_json["web_fetch"]["mode"], "intranet_https");
        assert_eq!(intranet_https_json["web_fetch"]["allow_loopback"], true);
        assert_eq!(intranet_https_json["web_fetch"]["allow_private"], true);
        assert_eq!(intranet_https_json["web_fetch"]["allow_cgnat"], true);
        assert_eq!(intranet_https_json["web_fetch"]["allow_link_local"], false);
        assert_eq!(
            intranet_https_json["upstream_models"]["mode"],
            "intranet_https"
        );

        // Restore defaults cleanly so isolated JEIKCODE_HOME stays pristine.
        let restored = post_network_security(Json(NetworkSecurityPatch {
            web_fetch: Some(NetworkPolicyPatch {
                mode: Some(NetworkSecurityMode::Strict),
                whitelist: Some(Vec::new()),
                ..Default::default()
            }),
            upstream_models: Some(NetworkPolicyPatch {
                mode: Some(NetworkSecurityMode::Local),
                whitelist: Some(Vec::new()),
                ..Default::default()
            }),
            webui_token_ttl_secs: Some(jeikcode_config::security::DEFAULT_WEBUI_TOKEN_TTL_SECS),
        }))
        .await
        .into_response();
        assert_eq!(restored.status(), StatusCode::OK);
    }
}
