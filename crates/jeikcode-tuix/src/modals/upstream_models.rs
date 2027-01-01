//! Upstream model catalog for the `/provider` / `/modeladd` form.
//!
//! Hits the official list endpoint for the four supported protocols
//! (OpenAI Chat Completions, OpenAI Responses, Anthropic Messages, and Gemini),
//! with multi-endpoint & cross-protocol fallback via `jeikcode_daemon::fetch_upstream_model_ids`.
//! A failed request yields an empty list so the user can still type a model id.

/// Connection facts needed to list models on an account.
#[derive(Clone, Debug)]
pub struct UpstreamListSpec {
    /// Wire protocol: `chat-completions` / `responses` / `anthropic` / `gemini` (plus legacy aliases).
    pub protocol: String,
    pub base_url: String,
    pub api_key: String,
    pub skip_tls_verify: bool,
    /// Provider identity from the account, independent from protocol.
    pub provider_id: String,
}

/// Build the catalog URL for `protocol` at `base_url`.
///
/// Preserves explicit API version segments (`/v1`, `/v2`, `/v3`, `/v1beta`, `/v1alpha`).
pub fn models_endpoint(protocol: &str, base_url: &str) -> String {
    jeikcode_config::config::provider_preset::models_endpoint(protocol, base_url)
}

/// Parse OpenAI / Anthropic `{data:[{id}]}` or Gemini `{models:[{name}]}`.
pub fn parse_model_ids(body: &str) -> Vec<String> {
    jeikcode_config::config::provider_preset::parse_upstream_model_ids(body)
}

/// GET the catalog using shared multi-endpoint discovery.
pub async fn fetch_upstream_models(
    spec: UpstreamListSpec,
) -> Result<Vec<jeikcode_config::config::provider_preset::UpstreamModel>, String> {
    if spec.base_url.trim().is_empty() {
        jeikcode_config::config::provider_preset::validate_supported_protocol(&spec.protocol)
            .map_err(str::to_string)?;
        return Err("no base_url".into());
    }
    let mut models = jeikcode_daemon::fetch_upstream_models(
        &spec.protocol,
        &spec.base_url,
        &spec.api_key,
        spec.skip_tls_verify,
    )
    .await?;
    for model in &mut models {
        model.recommended_endpoint = jeikcode_capabilities::provider::is_recommended_model_endpoint(
            &spec.provider_id,
            &spec.base_url,
            &spec.protocol,
            &model.id,
            Some(model),
        );
    }
    Ok(models)
}

/// GET the catalog using shared multi-endpoint discovery.
pub async fn fetch_upstream_model_ids(spec: UpstreamListSpec) -> Result<Vec<String>, String> {
    Ok(fetch_upstream_models(spec)
        .await?
        .into_iter()
        .map(|model| model.id)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_and_responses_use_v1_models() {
        assert_eq!(
            models_endpoint("openai", "https://api.openai.com/v1"),
            "https://api.openai.com/v1/models"
        );
        assert_eq!(
            models_endpoint("responses", "http://127.0.0.1:8000/v1"),
            "http://127.0.0.1:8000/v1/models"
        );
        assert_eq!(
            models_endpoint("openai-compatible", "https://gw.example/v1/"),
            "https://gw.example/v1/models"
        );
    }

    #[test]
    fn anthropic_adds_v1_when_host_has_none() {
        assert_eq!(
            models_endpoint("anthropic", "https://api.anthropic.com"),
            "https://api.anthropic.com/v1/models"
        );
        assert_eq!(
            models_endpoint("claude", "https://api.anthropic.com/v1"),
            "https://api.anthropic.com/v1/models"
        );
    }

    #[test]
    fn gemini_lists_v1beta_models() {
        assert_eq!(
            models_endpoint("gemini", "https://generativelanguage.googleapis.com/v1beta"),
            "https://generativelanguage.googleapis.com/v1beta/models"
        );
        assert_eq!(
            models_endpoint(
                "gemini-compatible",
                "https://generativelanguage.googleapis.com"
            ),
            "https://generativelanguage.googleapis.com/v1beta/models"
        );
        assert_eq!(
            models_endpoint("gemini", "http://127.0.0.1:3425/v3"),
            "http://127.0.0.1:3425/v3/models"
        );
        assert_eq!(
            models_endpoint(
                "gemini",
                "https://generativelanguage.googleapis.com/v1alpha"
            ),
            "https://generativelanguage.googleapis.com/v1alpha/models"
        );
    }

    #[test]
    fn parse_gemini_models_strips_prefix() {
        let body =
            r#"{"models":[{"name":"models/gemini-2.5-flash"},{"name":"models/gemini-3-pro"}]}"#;
        assert_eq!(
            parse_model_ids(body),
            vec!["gemini-2.5-flash".to_string(), "gemini-3-pro".to_string()]
        );
    }

    #[test]
    fn parse_openai_data_ids() {
        let body =
            r#"{"object":"list","data":[{"id":"grok-4.6"},{"id":"grok-4.5"},{"id":"grok-4.6"}]}"#;
        assert_eq!(
            parse_model_ids(body),
            vec!["grok-4.5".to_string(), "grok-4.6".to_string()]
        );
    }

    #[test]
    fn parse_anthropic_data_ids() {
        let body = r#"{"data":[{"id":"claude-sonnet-4-6","type":"model"}]}"#;
        assert_eq!(parse_model_ids(body), vec!["claude-sonnet-4-6".to_string()]);
    }

    #[test]
    fn parse_models_array_names() {
        let body = r#"{"models":[{"name":"llama3:8b","size":1},{"name":"qwen2:7b"}]}"#;
        assert_eq!(
            parse_model_ids(body),
            vec!["llama3:8b".to_string(), "qwen2:7b".to_string()]
        );
    }

    #[tokio::test]
    async fn removed_ollama_protocol_errors_explicitly() {
        let err = fetch_upstream_model_ids(UpstreamListSpec {
            protocol: "ollama".into(),
            base_url: "http://127.0.0.1:8000".into(),
            api_key: String::new(),
            skip_tls_verify: false,
            provider_id: "custom".into(),
        })
        .await
        .unwrap_err();
        assert!(err.contains("removed"));
    }

    #[test]
    fn parse_garbage_is_empty() {
        assert!(parse_model_ids("not-json").is_empty());
        assert!(parse_model_ids("{}").is_empty());
    }

    #[tokio::test]
    async fn tuix_fetch_shares_multi_endpoint_fallback() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock server");
        let addr = listener.local_addr().expect("mock addr");
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0_u8; 4096];
                    loop {
                        let Ok(n) = stream.read(&mut buf).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let req = String::from_utf8_lossy(&raw).to_string();
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let (status, reason, body) = if path == "/models" {
                        (
                            200,
                            "OK",
                            r#"{"object":"list","data":[{"id":"mimo-v2-pro"}]}"#,
                        )
                    } else {
                        (404, "Not Found", r#"{"error":"not found"}"#)
                    };
                    let reply = format!(
                        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(reply.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let ids = fetch_upstream_model_ids(UpstreamListSpec {
            protocol: "anthropic".into(),
            base_url: format!("http://{addr}/anthropic"),
            api_key: "sk-mimo".into(),
            skip_tls_verify: false,
            provider_id: "custom".into(),
        })
        .await
        .expect("should succeed via /models fallback");
        assert_eq!(ids, vec!["mimo-v2-pro".to_string()]);
    }
}
