//! 远程访问 HTTPS 证书管理、持久化、ACME v2 (Let's Encrypt) 自动签发与广播同步。
//!
//! 磁盘目录布局（位于 `$JEIKCODE_HOME/certs/`，默认 `~/.jeikcode/certs/`）：
//! - `state.json`：持久化协议选择、TLS 配置、证书状态、最近一轮申请日志（0600 权限）；
//! - `self-signed/`：本地根 CA 与多 LAN IP 叶子证书；
//! - `acme/`：Let's Encrypt ECDSA P-256 账户密钥及按域名隔离的证书目录。

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{Datelike, Utc};
use hyper::{
    body::Incoming,
    http::{header, StatusCode},
    service::service_fn,
    Request, Response,
};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto::Builder as AutoConnBuilder,
};
use jeikcode_config::i18n::{t, Msg};
use rcgen::{
    date_time_ymd, BasicConstraints, Certificate, CertificateParams, DnType,
    ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose, SanType,
};
use ring::{
    rand::SystemRandom,
    signature::{EcdsaKeyPair, KeyPair as _, ECDSA_P256_SHA256_FIXED_SIGNING},
};
use rustls::{
    pki_types::{
        CertificateDer, PrivateKeyDer, PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer,
    },
    ServerConfig,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use x509_parser::{
    certificate::X509Certificate,
    extensions::{GeneralName, ParsedExtension},
    prelude::FromDer,
};

const DEFAULT_ACME_DIRECTORY_URL: &str = "https://acme-v02.api.letsencrypt.org/directory";
const ACME_DIRECTORY_ENV: &str = "JEIKCODE_ACME_DIRECTORY_URL";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RemoteAccessProtocol {
    #[default]
    Http,
    Https,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RemoteTlsMode {
    #[default]
    SelfSigned,
    Acme,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RemoteTlsProvisioningStatus {
    #[default]
    Idle,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteTlsLogLevel {
    Info,
    Ok,
    Error,
    Stop,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteTlsTextEntry {
    pub key: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<RemoteTlsLogLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_entry: Option<Box<RemoteTlsTextEntry>>,
    pub text: String,
}

impl RemoteTlsTextEntry {
    fn make(
        key: &str,
        params: &[(&str, &str)],
        level: Option<RemoteTlsLogLevel>,
        detail_entry: Option<&RemoteTlsTextEntry>,
        msg: Msg<'_>,
    ) -> Self {
        let mut map = BTreeMap::new();
        for (k, v) in params {
            map.insert((*k).to_string(), (*v).to_string());
        }
        Self {
            key: key.to_string(),
            params: map,
            level,
            detail_entry: detail_entry.map(|d| Box::new(d.clone())),
            text: t(msg).into_owned(),
        }
    }

    fn log_self_signed_init() -> Self {
        Self::make(
            "remote.tlsLogSelfSignedInit",
            &[],
            Some(RemoteTlsLogLevel::Info),
            None,
            Msg::RemoteTlsLogSelfSignedInit,
        )
    }

    fn log_self_signed_ca(ips: &str) -> Self {
        Self::make(
            "remote.tlsLogSelfSignedCa",
            &[("ips", ips)],
            Some(RemoteTlsLogLevel::Info),
            None,
            Msg::RemoteTlsLogSelfSignedCa { ips },
        )
    }

    fn log_self_signed_saved() -> Self {
        Self::make(
            "remote.tlsLogSelfSignedSaved",
            &[],
            Some(RemoteTlsLogLevel::Info),
            None,
            Msg::RemoteTlsLogSelfSignedSaved,
        )
    }

    fn log_self_signed_apply() -> Self {
        Self::make(
            "remote.tlsLogSelfSignedApply",
            &[],
            Some(RemoteTlsLogLevel::Info),
            None,
            Msg::RemoteTlsLogSelfSignedApply,
        )
    }

    fn log_acme_init() -> Self {
        Self::make(
            "remote.tlsLogAcmeInit",
            &[],
            Some(RemoteTlsLogLevel::Info),
            None,
            Msg::RemoteTlsLogAcmeInit,
        )
    }

    fn log_acme_account(domain: &str) -> Self {
        Self::make(
            "remote.tlsLogAcmeAccount",
            &[("domain", domain)],
            Some(RemoteTlsLogLevel::Info),
            None,
            Msg::RemoteTlsLogAcmeAccount { domain },
        )
    }

    fn log_acme_port80() -> Self {
        Self::make(
            "remote.tlsLogAcmePort80",
            &[],
            Some(RemoteTlsLogLevel::Info),
            None,
            Msg::RemoteTlsLogAcmePort80,
        )
    }

    fn log_acme_port80_fallback(port: u16, err: &str) -> Self {
        let port_str = port.to_string();
        Self::make(
            "remote.tlsLogAcmePort80Fallback",
            &[("port", &port_str), ("err", err)],
            Some(RemoteTlsLogLevel::Info),
            None,
            Msg::RemoteTlsLogAcmePort80Fallback { port, err },
        )
    }

    fn log_acme_trigger() -> Self {
        Self::make(
            "remote.tlsLogAcmeTrigger",
            &[],
            Some(RemoteTlsLogLevel::Info),
            None,
            Msg::RemoteTlsLogAcmeTrigger,
        )
    }

    fn log_acme_csr(domain: &str) -> Self {
        Self::make(
            "remote.tlsLogAcmeCsr",
            &[("domain", domain)],
            Some(RemoteTlsLogLevel::Info),
            None,
            Msg::RemoteTlsLogAcmeCsr { domain },
        )
    }

    fn log_acme_apply() -> Self {
        Self::make(
            "remote.tlsLogAcmeApply",
            &[],
            Some(RemoteTlsLogLevel::Info),
            None,
            Msg::RemoteTlsLogAcmeApply,
        )
    }

    fn log_custom_init() -> Self {
        Self::make(
            "remote.tlsLogCustomInit",
            &[],
            Some(RemoteTlsLogLevel::Info),
            None,
            Msg::RemoteTlsLogCustomInit,
        )
    }

    fn log_custom_read(cert: &str, key: &str) -> Self {
        Self::make(
            "remote.tlsLogCustomRead",
            &[("cert", cert), ("key", key)],
            Some(RemoteTlsLogLevel::Info),
            None,
            Msg::RemoteTlsLogCustomRead { cert, key },
        )
    }

    fn log_custom_apply(hosts: &str) -> Self {
        Self::make(
            "remote.tlsLogCustomApply",
            &[("hosts", hosts)],
            Some(RemoteTlsLogLevel::Info),
            None,
            Msg::RemoteTlsLogCustomApply { hosts },
        )
    }

    fn log_succeeded() -> Self {
        Self::make(
            "remote.tlsLogSucceeded",
            &[],
            Some(RemoteTlsLogLevel::Ok),
            None,
            Msg::RemoteTlsLogSucceeded,
        )
    }

    fn log_stopped() -> Self {
        Self::make(
            "remote.tlsLogStopped",
            &[],
            Some(RemoteTlsLogLevel::Stop),
            None,
            Msg::RemoteTlsLogStopped,
        )
    }

    fn log_restart_interrupted() -> Self {
        Self::make(
            "remote.tlsLogRestartInterrupted",
            &[],
            Some(RemoteTlsLogLevel::Stop),
            None,
            Msg::RemoteTlsLogRestartInterrupted,
        )
    }

    fn log_error_line(inner: &RemoteTlsTextEntry) -> Self {
        Self::make(
            "remote.tlsLogErrorLine",
            &[],
            Some(RemoteTlsLogLevel::Error),
            Some(inner),
            Msg::RemoteTlsLogErrorLine {
                detail: &inner.text,
            },
        )
    }

    fn err_restart_interrupted() -> Self {
        Self::make(
            "remote.tlsErrRestartInterrupted",
            &[],
            None,
            None,
            Msg::RemoteTlsErrRestartInterrupted,
        )
    }

    fn err_stopped() -> Self {
        Self::make(
            "remote.tlsErrStopped",
            &[],
            None,
            None,
            Msg::RemoteTlsErrStopped,
        )
    }

    fn err_no_ips() -> Self {
        Self::make(
            "remote.tlsErrNoIps",
            &[],
            None,
            None,
            Msg::RemoteTlsErrNoIps,
        )
    }

    fn err_cancelled() -> Self {
        Self::make(
            "remote.tlsErrCancelled",
            &[],
            None,
            None,
            Msg::RemoteTlsErrCancelled,
        )
    }

    fn err_custom_paths_missing() -> Self {
        Self::make(
            "remote.tlsErrCustomPathsMissing",
            &[],
            None,
            None,
            Msg::RemoteTlsErrCustomPathsMissing,
        )
    }

    fn err_custom_no_hosts() -> Self {
        Self::make(
            "remote.tlsErrCustomNoHosts",
            &[],
            None,
            None,
            Msg::RemoteTlsErrCustomNoHosts,
        )
    }

    fn err_invalid_domain() -> Self {
        Self::make(
            "remote.tlsErrInvalidDomain",
            &[],
            None,
            None,
            Msg::RemoteTlsErrInvalidDomain,
        )
    }

    fn err_acme_timeout(domain: &str) -> Self {
        Self::make(
            "remote.tlsErrAcmeTimeout",
            &[("domain", domain)],
            None,
            None,
            Msg::RemoteTlsErrAcmeTimeout { domain },
        )
    }

    fn err_acme_failed(domain: &str) -> Self {
        Self::make(
            "remote.tlsErrAcmeFailed",
            &[("domain", domain)],
            None,
            None,
            Msg::RemoteTlsErrAcmeFailed { domain },
        )
    }

    fn err_saved_verify_entry(inner: &RemoteTlsTextEntry) -> Self {
        Self::make(
            "remote.tlsErrSavedVerify",
            &[],
            None,
            Some(inner),
            Msg::RemoteTlsErrSavedVerify {
                detail: &inner.text,
            },
        )
    }

    fn err_read_file(path: &str, detail: &str) -> Self {
        Self::make(
            "remote.tlsErrReadFile",
            &[("path", path), ("detail", detail)],
            None,
            None,
            Msg::RemoteTlsErrReadFile { path, detail },
        )
    }

    fn err_pem_invalid(detail: impl Into<String>) -> Self {
        let detail = detail.into();
        Self::make(
            "remote.tlsErrPemInvalid",
            &[("detail", &detail)],
            None,
            None,
            Msg::RemoteTlsErrPemInvalid { detail: &detail },
        )
    }

    fn err_acme_request(detail: impl Into<String>) -> Self {
        let detail = detail.into();
        Self::make(
            "remote.tlsErrAcmeRequest",
            &[("detail", &detail)],
            None,
            None,
            Msg::RemoteTlsErrAcmeRequest { detail: &detail },
        )
    }

    fn err_need_self_signed() -> Self {
        Self::make(
            "remote.tlsErrNeedSelfSigned",
            &[],
            None,
            None,
            Msg::RemoteTlsErrNeedSelfSigned,
        )
    }

    fn err_missing_self_signed_key() -> Self {
        Self::make(
            "remote.tlsErrMissingSelfSignedKey",
            &[],
            None,
            None,
            Msg::RemoteTlsErrMissingSelfSignedKey,
        )
    }

    fn err_no_domain_configured() -> Self {
        Self::make(
            "remote.tlsErrNoDomainConfigured",
            &[],
            None,
            None,
            Msg::RemoteTlsErrNoDomainConfigured,
        )
    }

    fn err_no_acme_cert(domain: &str) -> Self {
        Self::make(
            "remote.tlsErrNoAcmeCert",
            &[("domain", domain)],
            None,
            None,
            Msg::RemoteTlsErrNoAcmeCert { domain },
        )
    }

    fn err_missing_acme_key(domain: &str) -> Self {
        Self::make(
            "remote.tlsErrMissingAcmeKey",
            &[("domain", domain)],
            None,
            None,
            Msg::RemoteTlsErrMissingAcmeKey { domain },
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemoteTlsProvisioningState {
    pub job_id: String,
    pub mode: RemoteTlsMode,
    pub status: RemoteTlsProvisioningStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_key: Option<String>,
    #[serde(default)]
    pub logs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub log_entries: Vec<RemoteTlsTextEntry>,
    pub started_at: i64,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_entry: Option<RemoteTlsTextEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemoteTlsStatus {
    pub mode: RemoteTlsMode,
    pub ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cert_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hosts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_entry: Option<RemoteTlsTextEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provisioning: Option<RemoteTlsProvisioningState>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct PersistedRemoteTlsState {
    #[serde(default)]
    pub protocol: RemoteAccessProtocol,
    #[serde(default)]
    pub mode: RemoteTlsMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cert_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<String>,
    #[serde(default)]
    pub ready: bool,
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_entry: Option<RemoteTlsTextEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provisioning: Option<RemoteTlsProvisioningState>,
}

impl PersistedRemoteTlsState {
    pub fn to_wire(&self) -> RemoteTlsStatus {
        RemoteTlsStatus {
            mode: self.mode,
            ready: self.ready,
            domain: self.domain.clone(),
            cert_path: self.cert_path.clone(),
            key_path: self.key_path.clone(),
            hosts: (!self.hosts.is_empty()).then(|| self.hosts.clone()),
            expires_at: self.expires_at.clone(),
            error: self.error.clone(),
            error_entry: self.error_entry.clone(),
            provisioning: self.provisioning.clone(),
        }
    }
}

/// 进程内持久化与异步申请协调器。
pub struct RemoteTlsManager {
    state: Mutex<PersistedRemoteTlsState>,
    active_job: Mutex<Option<(String, CancellationToken)>>,
}

impl Default for RemoteTlsManager {
    fn default() -> Self {
        Self {
            state: Mutex::new(load_persisted_state()),
            active_job: Mutex::new(None),
        }
    }
}

impl RemoteTlsManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// In-memory-only manager for temporary in-process servers (TUI `/webui`):
    /// starts from the default plain-HTTP state and never loads or persists
    /// `certs/state.json`, so a temporary link cannot overwrite the desktop's
    /// persistent remote-control HTTPS configuration.
    pub fn ephemeral() -> Self {
        Self {
            state: Mutex::new(PersistedRemoteTlsState::default()),
            active_job: Mutex::new(None),
        }
    }

    /// 守护进程启动时同步加载持久化状态，并在启用 HTTPS 时预加载已有证书。
    pub fn hydrate_on_startup(&self, live_tls: &crate::tls_server::LiveTlsState) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut modified = false;

        if let Some(prov) = guard.provisioning.as_mut() {
            if prov.status == RemoteTlsProvisioningStatus::Running {
                prov.status = RemoteTlsProvisioningStatus::Cancelled;
                let log_entry = RemoteTlsTextEntry::log_restart_interrupted();
                let err_entry = RemoteTlsTextEntry::err_restart_interrupted();
                prov.logs.push(log_entry.text.clone());
                prov.log_entries.push(log_entry);
                prov.error = Some(err_entry.text.clone());
                prov.error_entry = Some(err_entry.clone());
                prov.updated_at = now_ms();
                guard.ready = false;
                guard.error = Some(err_entry.text.clone());
                guard.error_entry = Some(err_entry);
                modified = true;
            }
        }

        if guard.protocol == RemoteAccessProtocol::Https {
            match load_active_cert_pair_entry(&guard) {
                Ok((cert_pem, key_pem)) => {
                    match build_rustls_server_config_entry(&cert_pem, &key_pem) {
                        Ok((cfg, meta)) => {
                            live_tls.set_active(true, Some(cfg));
                            guard.ready = true;
                            guard.error = None;
                            guard.error_entry = None;
                            if !meta.hosts.is_empty() {
                                guard.hosts = meta.hosts;
                            }
                            if meta.expires_at.is_some() {
                                guard.expires_at = meta.expires_at;
                            }
                            modified = true;
                        }
                        Err(err) => {
                            live_tls.set_active(false, None);
                            guard.ready = false;
                            let wrapped = RemoteTlsTextEntry::err_saved_verify_entry(&err);
                            guard.error = Some(wrapped.text.clone());
                            guard.error_entry = Some(wrapped);
                            modified = true;
                        }
                    }
                }
                Err(err) => {
                    live_tls.set_active(false, None);
                    guard.ready = false;
                    if guard.error.is_none() {
                        guard.error = Some(err.text.clone());
                        guard.error_entry = Some(err);
                    }
                    modified = true;
                }
            }
        } else {
            live_tls.set_active(false, None);
        }

        if modified {
            let _ = save_persisted_state(&guard);
        }
    }

    pub fn snapshot(&self) -> PersistedRemoteTlsState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn protocol(&self) -> RemoteAccessProtocol {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .protocol
    }

    /// 切换为纯 HTTP 并保持持久化（不清除已有证书文件，以便切回时复查或重申）。
    pub fn switch_to_http(
        &self,
        live_tls: &crate::tls_server::LiveTlsState,
    ) -> PersistedRemoteTlsState {
        self.cancel_active_token_only();
        live_tls.set_active(false, None);
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.protocol = RemoteAccessProtocol::Http;
        guard.ready = false;
        guard.error = None;
        guard.error_entry = None;
        let _ = save_persisted_state(&guard);
        guard.clone()
    }

    /// 若当前 HTTPS 目标与已就绪证书完全一致（仅改端口或 token），则复用现成证书无需重新签发。
    pub fn same_ready_target(
        &self,
        mode: RemoteTlsMode,
        domain: Option<&str>,
        cert_path: Option<&str>,
        key_path: Option<&str>,
        host_changed: bool,
    ) -> bool {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.ready || guard.mode != mode {
            return false;
        }
        match mode {
            RemoteTlsMode::SelfSigned => {
                !host_changed && load_active_cert_pair_entry(&guard).is_ok()
            }
            RemoteTlsMode::Acme => {
                let d1 = normalize_opt_str(domain).map(|s| s.to_ascii_lowercase());
                let d2 = normalize_opt_str(guard.domain.as_deref()).map(|s| s.to_ascii_lowercase());
                d1.is_some() && d1 == d2 && load_active_cert_pair_entry(&guard).is_ok()
            }
            RemoteTlsMode::Custom => {
                let c1 = normalize_opt_str(cert_path);
                let k1 = normalize_opt_str(key_path);
                let c2 = normalize_opt_str(guard.cert_path.as_deref());
                let k2 = normalize_opt_str(guard.key_path.as_deref());
                c1.is_some()
                    && k1.is_some()
                    && c1 == c2
                    && k1 == k2
                    && load_active_cert_pair_entry(&guard).is_ok()
            }
        }
    }

    pub fn ensure_https_active_from_disk(
        &self,
        live_tls: &crate::tls_server::LiveTlsState,
    ) -> Result<PersistedRemoteTlsState, String> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let (cert_pem, key_pem) = load_active_cert_pair_entry(&guard).map_err(|e| e.text)?;
        let (cfg, meta) = build_rustls_server_config(&cert_pem, &key_pem)?;
        live_tls.set_active(true, Some(cfg));
        guard.protocol = RemoteAccessProtocol::Https;
        guard.ready = true;
        guard.error = None;
        guard.error_entry = None;
        if !meta.hosts.is_empty() {
            guard.hosts = meta.hosts;
        }
        if meta.expires_at.is_some() {
            guard.expires_at = meta.expires_at;
        }
        let _ = save_persisted_state(&guard);
        Ok(guard.clone())
    }

    fn cancel_active_token_only(&self) {
        let prev = self
            .active_job
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some((_, token)) = prev {
            token.cancel();
        }
    }
}

/// 发起新的 HTTPS 证书申请/解析任务（覆盖旧日志并实时广播每行进度）。
pub fn start_provisioning(
    app_state: crate::AppState,
    mode: RemoteTlsMode,
    domain: Option<String>,
    cert_path: Option<String>,
    key_path: Option<String>,
    bind_host: String,
    bind_port: u16,
) -> PersistedRemoteTlsState {
    app_state.remote_tls.cancel_active_token_only();

    let clean_domain = normalize_opt_str(domain.as_deref());
    let clean_cert = normalize_opt_str(cert_path.as_deref());
    let clean_key = normalize_opt_str(key_path.as_deref());
    let (target, target_key) = match mode {
        RemoteTlsMode::SelfSigned => {
            let addrs = collect_san_ips(&bind_host);
            (
                Some(
                    addrs
                        .iter()
                        .map(IpAddr::to_string)
                        .collect::<Vec<_>>()
                        .join(", "),
                ),
                None,
            )
        }
        RemoteTlsMode::Acme => match clean_domain.clone() {
            Some(dom) => (Some(dom), None),
            None => (
                Some(t(Msg::RemoteTlsEmptyDomain).into_owned()),
                Some("remote.tlsEmptyDomain".to_string()),
            ),
        },
        RemoteTlsMode::Custom => match clean_cert.clone() {
            Some(path) => (Some(path), None),
            None => (
                Some(t(Msg::RemoteTlsEmptyPath).into_owned()),
                Some("remote.tlsEmptyPath".to_string()),
            ),
        },
    };

    let now = now_ms();
    let job_id = format!("tls_{}", uuid::Uuid::new_v4().simple());
    let cancel = CancellationToken::new();

    {
        let mut active = app_state
            .remote_tls
            .active_job
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *active = Some((job_id.clone(), cancel.clone()));
    }

    let initial_entry = match mode {
        RemoteTlsMode::SelfSigned => RemoteTlsTextEntry::log_self_signed_init(),
        RemoteTlsMode::Acme => RemoteTlsTextEntry::log_acme_init(),
        RemoteTlsMode::Custom => RemoteTlsTextEntry::log_custom_init(),
    };

    let snapshot = {
        let mut guard = app_state
            .remote_tls
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.protocol = RemoteAccessProtocol::Https;
        guard.mode = mode;
        guard.domain = clean_domain.clone();
        guard.cert_path = clean_cert.clone();
        guard.key_path = clean_key.clone();
        guard.ready = false;
        guard.hosts.clear();
        guard.error = None;
        guard.error_entry = None;
        guard.provisioning = Some(RemoteTlsProvisioningState {
            job_id: job_id.clone(),
            mode,
            status: RemoteTlsProvisioningStatus::Running,
            target,
            target_key,
            logs: vec![initial_entry.text.clone()],
            log_entries: vec![initial_entry],
            started_at: now,
            updated_at: now,
            error: None,
            error_entry: None,
        });
        let _ = save_persisted_state(&guard);
        guard.clone()
    };

    broadcast_remote_status(&app_state);

    let app_clone = app_state.clone();
    let job_clone = job_id.clone();
    tokio::spawn(async move {
        run_provisioning_worker(
            app_clone,
            job_clone,
            cancel,
            mode,
            clean_domain,
            clean_cert,
            clean_key,
            bind_host,
            bind_port,
        )
        .await;
    });

    snapshot
}

pub fn cancel_provisioning(app_state: &crate::AppState) -> PersistedRemoteTlsState {
    app_state.remote_tls.cancel_active_token_only();
    let err_entry = RemoteTlsTextEntry::err_stopped();
    let log_entry = RemoteTlsTextEntry::log_stopped();
    let snapshot = {
        let mut guard = app_state
            .remote_tls
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(prov) = guard.provisioning.as_mut() {
            if prov.status == RemoteTlsProvisioningStatus::Running {
                prov.status = RemoteTlsProvisioningStatus::Cancelled;
                prov.logs.push(log_entry.text.clone());
                prov.log_entries.push(log_entry);
                prov.error = Some(err_entry.text.clone());
                prov.error_entry = Some(err_entry.clone());
                prov.updated_at = now_ms();
                guard.ready = false;
                guard.error = Some(err_entry.text.clone());
                guard.error_entry = Some(err_entry);
            }
        }
        let _ = save_persisted_state(&guard);
        guard.clone()
    };
    broadcast_remote_status(app_state);
    snapshot
}

pub fn retry_provisioning(
    app_state: crate::AppState,
    bind_host: String,
    bind_port: u16,
) -> PersistedRemoteTlsState {
    let cur = app_state.remote_tls.snapshot();
    start_provisioning(
        app_state,
        cur.mode,
        cur.domain,
        cur.cert_path,
        cur.key_path,
        bind_host,
        bind_port,
    )
}

#[allow(clippy::too_many_arguments)]
async fn run_provisioning_worker(
    app_state: crate::AppState,
    job_id: String,
    cancel: CancellationToken,
    mode: RemoteTlsMode,
    domain: Option<String>,
    cert_path: Option<String>,
    key_path: Option<String>,
    bind_host: String,
    bind_port: u16,
) {
    let result = match mode {
        RemoteTlsMode::SelfSigned => {
            provision_self_signed(&app_state, &job_id, &cancel, &bind_host).await
        }
        RemoteTlsMode::Acme => {
            provision_acme(
                &app_state,
                &job_id,
                &cancel,
                domain.as_deref().unwrap_or(""),
                bind_port,
                None,
            )
            .await
        }
        RemoteTlsMode::Custom => {
            provision_custom(
                &app_state,
                &job_id,
                &cancel,
                cert_path.as_deref().unwrap_or(""),
                key_path.as_deref().unwrap_or(""),
            )
            .await
        }
    };

    {
        let mut active = app_state
            .remote_tls
            .active_job
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if active
            .as_ref()
            .map(|(id, _)| id == &job_id)
            .unwrap_or(false)
        {
            *active = None;
        }
    }

    if cancel.is_cancelled() {
        return;
    }

    match result {
        Ok((cfg, meta)) => {
            app_state.live_tls.set_active(true, Some(cfg));
            {
                let mut guard = app_state
                    .remote_tls
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let Some(prov) = guard.provisioning.as_mut().filter(|p| p.job_id == job_id) else {
                    return;
                };
                let ok_entry = RemoteTlsTextEntry::log_succeeded();
                prov.logs.push(ok_entry.text.clone());
                prov.log_entries.push(ok_entry);
                prov.status = RemoteTlsProvisioningStatus::Succeeded;
                prov.error = None;
                prov.error_entry = None;
                prov.updated_at = now_ms();
                guard.protocol = RemoteAccessProtocol::Https;
                guard.ready = true;
                guard.hosts = meta.hosts;
                guard.expires_at = meta.expires_at;
                guard.error = None;
                guard.error_entry = None;
                let _ = save_persisted_state(&guard);
            }
            broadcast_remote_status(&app_state);
        }
        Err(err_entry) => {
            app_state.live_tls.set_active(false, None);
            {
                let mut guard = app_state
                    .remote_tls
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let Some(prov) = guard.provisioning.as_mut().filter(|p| p.job_id == job_id) else {
                    return;
                };
                let log_entry = RemoteTlsTextEntry::log_error_line(&err_entry);
                prov.logs.push(log_entry.text.clone());
                prov.log_entries.push(log_entry);
                prov.status = RemoteTlsProvisioningStatus::Failed;
                prov.error = Some(err_entry.text.clone());
                prov.error_entry = Some(err_entry.clone());
                prov.updated_at = now_ms();
                guard.ready = false;
                guard.hosts.clear();
                guard.error = Some(err_entry.text.clone());
                guard.error_entry = Some(err_entry);
                let _ = save_persisted_state(&guard);
            }
            broadcast_remote_status(&app_state);
        }
    }
}

fn append_job_log(app_state: &crate::AppState, job_id: &str, entry: RemoteTlsTextEntry) -> bool {
    if job_id.is_empty() {
        return false;
    }
    let updated = {
        let mut guard = app_state
            .remote_tls
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(prov) = guard.provisioning.as_mut().filter(|p| p.job_id == job_id) else {
            return false;
        };
        if prov.status != RemoteTlsProvisioningStatus::Running {
            return false;
        }
        prov.logs.push(entry.text.clone());
        prov.log_entries.push(entry);
        prov.updated_at = now_ms();
        let _ = save_persisted_state(&guard);
        true
    };
    if updated {
        broadcast_remote_status(app_state);
    }
    updated
}

fn broadcast_remote_status(app_state: &crate::AppState) {
    let status = crate::api_config::build_remote_status(app_state, None);
    crate::publish_global(crate::GlobalWireEvent::RemoteAccessUpdated { status });
}

// ============================================================================
// 1. 局域网自签 CA 与多 IP 证书签发
// ============================================================================

async fn provision_self_signed(
    app_state: &crate::AppState,
    job_id: &str,
    cancel: &CancellationToken,
    bind_host: &str,
) -> Result<(Arc<ServerConfig>, ParsedCertMeta), RemoteTlsTextEntry> {
    let san_ips = collect_san_ips(bind_host);
    if san_ips.is_empty() {
        return Err(RemoteTlsTextEntry::err_no_ips());
    }
    let ip_list = san_ips
        .iter()
        .map(IpAddr::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    append_job_log(
        app_state,
        job_id,
        RemoteTlsTextEntry::log_self_signed_ca(&ip_list),
    );
    if cancel.is_cancelled() {
        return Err(RemoteTlsTextEntry::err_cancelled());
    }

    let bind_owned = bind_host.to_string();
    let dir = self_signed_dir();
    let (cert_pem, key_pem) = tokio::task::spawn_blocking(move || {
        issue_self_signed_to_dir(&dir, &collect_san_ips(&bind_owned))
    })
    .await
    .map_err(|e| RemoteTlsTextEntry::err_pem_invalid(format!("self-signed task error: {e}")))?
    .map_err(RemoteTlsTextEntry::err_pem_invalid)?;

    if cancel.is_cancelled() {
        return Err(RemoteTlsTextEntry::err_cancelled());
    }
    append_job_log(
        app_state,
        job_id,
        RemoteTlsTextEntry::log_self_signed_saved(),
    );

    let (cfg, mut meta) =
        build_rustls_server_config_entry(cert_pem.as_bytes(), key_pem.as_bytes())?;
    meta.hosts = crate::api_config::access_hosts_for_bind(bind_host);
    append_job_log(
        app_state,
        job_id,
        RemoteTlsTextEntry::log_self_signed_apply(),
    );
    Ok((cfg, meta))
}

fn issue_self_signed_to_dir(dir: &Path, ips: &[IpAddr]) -> Result<(String, String), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create cert dir failed: {e}"))?;
    let ca_cert_path = dir.join("ca.pem");
    let ca_key_path = dir.join("ca-key.pem");

    let (ca_cert, ca_key, ca_pem) = load_or_create_ca(&ca_cert_path, &ca_key_path)?;

    let mut leaf_params = CertificateParams::new(vec!["localhost".to_string()])
        .map_err(|e| format!("init leaf params failed: {e}"))?;
    leaf_params
        .distinguished_name
        .push(DnType::CommonName, "JeikCode LAN Remote HTTPS");
    leaf_params
        .distinguished_name
        .push(DnType::OrganizationName, "JeikCode Local");
    leaf_params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    leaf_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    leaf_params.use_authority_key_identifier_extension = true;
    for ip in ips {
        leaf_params.subject_alt_names.push(SanType::IpAddress(*ip));
    }

    let now = Utc::now();
    let start = now - chrono::Duration::days(1);
    let end = now + chrono::Duration::days(397);
    leaf_params.not_before = date_time_ymd(start.year(), start.month() as u8, start.day() as u8);
    leaf_params.not_after = date_time_ymd(end.year(), end.month() as u8, end.day() as u8);

    let leaf_key = KeyPair::generate().map_err(|e| format!("generate server key failed: {e}"))?;
    let leaf_cert = leaf_params
        .signed_by(&leaf_key, &ca_cert, &ca_key)
        .map_err(|e| format!("sign server cert failed: {e}"))?;

    let cert_pem = format!("{}\n{}", leaf_cert.pem().trim_end(), ca_pem.trim_end());
    let key_pem = leaf_key.serialize_pem();
    atomic_write_file(&dir.join("server.pem"), cert_pem.as_bytes(), 0o644)?;
    atomic_write_file(&dir.join("server-key.pem"), key_pem.as_bytes(), 0o600)?;
    Ok((cert_pem, key_pem))
}

fn build_local_ca_params() -> CertificateParams {
    let mut params = CertificateParams::default();
    params
        .distinguished_name
        .push(DnType::CommonName, "JeikCode Local Root CA");
    params
        .distinguished_name
        .push(DnType::OrganizationName, "JeikCode Local");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let now = Utc::now();
    let start = now - chrono::Duration::days(1);
    let end = now + chrono::Duration::days(3650);
    params.not_before = date_time_ymd(start.year(), start.month() as u8, start.day() as u8);
    params.not_after = date_time_ymd(end.year(), end.month() as u8, end.day() as u8);
    params
}

fn load_or_create_ca(
    ca_cert_path: &Path,
    ca_key_path: &Path,
) -> Result<(Certificate, KeyPair, String), String> {
    if ca_cert_path.is_file() && ca_key_path.is_file() {
        if let (Ok(cert_pem), Ok(key_pem)) = (
            std::fs::read_to_string(ca_cert_path),
            std::fs::read_to_string(ca_key_path),
        ) {
            if let Ok(key_pair) = KeyPair::from_pem(&key_pem) {
                if let Ok(ca_cert) = build_local_ca_params().self_signed(&key_pair) {
                    return Ok((ca_cert, key_pair, cert_pem));
                }
            }
        }
    }

    let ca_key = KeyPair::generate().map_err(|e| format!("generate local CA key failed: {e}"))?;
    let ca_cert = build_local_ca_params()
        .self_signed(&ca_key)
        .map_err(|e| format!("sign local root CA failed: {e}"))?;
    let cert_pem = ca_cert.pem();
    let key_pem = ca_key.serialize_pem();
    atomic_write_file(ca_cert_path, cert_pem.as_bytes(), 0o644)?;
    atomic_write_file(ca_key_path, key_pem.as_bytes(), 0o600)?;
    Ok((ca_cert, ca_key, cert_pem))
}

fn collect_san_ips(bind_host: &str) -> Vec<IpAddr> {
    let mut result = Vec::new();
    let mut push_unique = |ip: IpAddr| {
        if !result.contains(&ip) {
            result.push(ip);
        }
    };

    let parsed_spec = crate::cidr_host::HostBindSpec::parse(bind_host).ok();
    let cidr_filter = parsed_spec.as_ref().filter(|spec| spec.has_cidr_filter());

    let trimmed = bind_host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        if !ip.is_unspecified() {
            push_unique(ip);
        }
    }
    for s in crate::api_config::shareable_network_addrs() {
        if let Ok(ip) = s.parse::<IpAddr>() {
            if cidr_filter.is_none_or(|spec| spec.allows_ip(ip)) {
                push_unique(ip);
            }
        }
    }
    let v4_lo = IpAddr::V4(Ipv4Addr::LOCALHOST);
    if cidr_filter.is_none_or(|spec| spec.allows_ip(v4_lo)) {
        push_unique(v4_lo);
    }
    let v6_lo = IpAddr::V6(Ipv6Addr::LOCALHOST);
    if cidr_filter.is_none_or(|spec| spec.allows_ip(v6_lo)) {
        push_unique(v6_lo);
    }
    result
}

// ============================================================================
// 2. 自定义本地 PEM 证书解析与加载
// ============================================================================

async fn provision_custom(
    app_state: &crate::AppState,
    job_id: &str,
    cancel: &CancellationToken,
    cert_path: &str,
    key_path: &str,
) -> Result<(Arc<ServerConfig>, ParsedCertMeta), RemoteTlsTextEntry> {
    let cert_path = cert_path.trim();
    let key_path = key_path.trim();
    if cert_path.is_empty() || key_path.is_empty() {
        return Err(RemoteTlsTextEntry::err_custom_paths_missing());
    }

    append_job_log(
        app_state,
        job_id,
        RemoteTlsTextEntry::log_custom_read(cert_path, key_path),
    );
    if cancel.is_cancelled() {
        return Err(RemoteTlsTextEntry::err_cancelled());
    }

    let cert_pem = std::fs::read(cert_path)
        .map_err(|e| RemoteTlsTextEntry::err_read_file(cert_path, &e.to_string()))?;
    let key_pem = std::fs::read(key_path)
        .map_err(|e| RemoteTlsTextEntry::err_read_file(key_path, &e.to_string()))?;

    let (cfg, meta) = build_rustls_server_config_entry(&cert_pem, &key_pem)?;
    if meta.hosts.is_empty() {
        return Err(RemoteTlsTextEntry::err_custom_no_hosts());
    }

    let host_summary = meta.hosts.join(", ");
    append_job_log(
        app_state,
        job_id,
        RemoteTlsTextEntry::log_custom_apply(&host_summary),
    );
    Ok((cfg, meta))
}

// ============================================================================
// 3. ACME v2 (Let's Encrypt) HTTP-01 自动申请
// ============================================================================

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AcmeDirectory {
    new_nonce: String,
    new_account: String,
    new_order: String,
    #[serde(default)]
    renewal_info: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AcmeRenewalInfo {
    suggested_window: AcmeSuggestedWindow,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AcmeSuggestedWindow {
    start: String,
    #[allow(dead_code)]
    end: String,
}

#[derive(Deserialize)]
struct AcmeOrderResponse {
    status: String,
    #[serde(default)]
    authorizations: Vec<String>,
    #[serde(default)]
    finalize: Option<String>,
    #[serde(default)]
    certificate: Option<String>,
    #[serde(default)]
    error: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct AcmeAuthzResponse {
    status: String,
    #[serde(default)]
    challenges: Vec<AcmeChallenge>,
}

#[derive(Deserialize)]
struct AcmeChallenge {
    #[serde(rename = "type")]
    challenge_type: String,
    url: String,
    token: String,
    status: String,
    #[serde(default)]
    error: Option<serde_json::Value>,
}

#[derive(Serialize, Deserialize)]
struct AcmeAccountCache {
    directory: String,
    kid: String,
}

struct EphemeralChallengeGuard {
    live_tls: Arc<crate::tls_server::LiveTlsState>,
    token: String,
    aborts: Vec<tokio::task::AbortHandle>,
}

impl Drop for EphemeralChallengeGuard {
    fn drop(&mut self) {
        self.live_tls.clear_acme_challenge(&self.token);
        for handle in &self.aborts {
            handle.abort();
        }
    }
}

async fn provision_acme(
    app_state: &crate::AppState,
    job_id: &str,
    cancel: &CancellationToken,
    raw_domain: &str,
    daemon_port: u16,
    replaces: Option<&str>,
) -> Result<(Arc<ServerConfig>, ParsedCertMeta), RemoteTlsTextEntry> {
    let domain = raw_domain.trim().to_ascii_lowercase();
    validate_acme_domain(&domain)?;

    let directory_url = acme_directory_url();

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("JeikCode-ACME/1.0")
        .build()
        .map_err(|e| {
            RemoteTlsTextEntry::err_acme_request(format!("HTTP client init failed: {e}"))
        })?;

    append_job_log(
        app_state,
        job_id,
        RemoteTlsTextEntry::log_acme_account(&domain),
    );

    let dir: AcmeDirectory = client
        .get(&directory_url)
        .send()
        .await
        .map_err(|e| {
            RemoteTlsTextEntry::err_acme_request(format!("directory request failed: {e}"))
        })?
        .error_for_status()
        .map_err(|e| RemoteTlsTextEntry::err_acme_request(format!("directory HTTP error: {e}")))?
        .json()
        .await
        .map_err(|e| {
            RemoteTlsTextEntry::err_acme_request(format!("directory JSON parse failed: {e}"))
        })?;

    if cancel.is_cancelled() {
        return Err(RemoteTlsTextEntry::err_cancelled());
    }

    let account = load_or_create_acme_account().map_err(RemoteTlsTextEntry::err_acme_request)?;
    let mut nonce = fetch_acme_nonce(&client, &dir.new_nonce)
        .await
        .map_err(RemoteTlsTextEntry::err_acme_request)?;

    let kid = register_or_fetch_acme_kid(
        &client,
        &directory_url,
        &dir.new_account,
        &account,
        &mut nonce,
    )
    .await
    .map_err(RemoteTlsTextEntry::err_acme_request)?;

    if cancel.is_cancelled() {
        return Err(RemoteTlsTextEntry::err_cancelled());
    }

    let mut order_payload = serde_json::json!({
        "identifiers": [{ "type": "dns", "value": domain }]
    });
    if dir.renewal_info.is_some() {
        if let Some(rep) = replaces.map(str::trim).filter(|s| !s.is_empty()) {
            order_payload["replaces"] = serde_json::json!(rep);
        }
    }
    let (order_url, mut order) = acme_post_json::<AcmeOrderResponse>(
        &client,
        &dir.new_order,
        Some(&kid),
        &account,
        &mut nonce,
        Some(&order_payload),
    )
    .await
    .map_err(RemoteTlsTextEntry::err_acme_request)?;

    let authz_url = order.authorizations.first().cloned().ok_or_else(|| {
        RemoteTlsTextEntry::err_acme_request("ACME order missing authorization URL")
    })?;

    let (_, authz) = acme_post_json::<AcmeAuthzResponse>(
        &client,
        &authz_url,
        Some(&kid),
        &account,
        &mut nonce,
        None,
    )
    .await
    .map_err(RemoteTlsTextEntry::err_acme_request)?;

    let http_challenge = authz
        .challenges
        .into_iter()
        .find(|c| c.challenge_type == "http-01")
        .ok_or_else(|| {
            RemoteTlsTextEntry::err_acme_request("ACME authorization missing http-01 challenge")
        })?;

    let key_auth = format!("{}.{}", http_challenge.token, account.jwk_thumbprint);
    app_state
        .live_tls
        .set_acme_challenge(http_challenge.token.clone(), key_auth.clone());

    let mut challenge_guard = EphemeralChallengeGuard {
        live_tls: app_state.live_tls.clone(),
        token: http_challenge.token.clone(),
        aborts: Vec::new(),
    };

    if daemon_port != 80 {
        match spawn_ephemeral_port80_challenge(http_challenge.token.clone(), key_auth.clone()).await
        {
            Ok(aborts) => {
                challenge_guard.aborts = aborts;
                append_job_log(app_state, job_id, RemoteTlsTextEntry::log_acme_port80());
            }
            Err(err) => {
                append_job_log(
                    app_state,
                    job_id,
                    RemoteTlsTextEntry::log_acme_port80_fallback(daemon_port, &err),
                );
            }
        }
    } else {
        append_job_log(app_state, job_id, RemoteTlsTextEntry::log_acme_trigger());
    }

    if cancel.is_cancelled() {
        return Err(RemoteTlsTextEntry::err_cancelled());
    }

    if http_challenge.status != "valid" {
        let empty = serde_json::json!({});
        let _ = acme_post_json::<serde_json::Value>(
            &client,
            &http_challenge.url,
            Some(&kid),
            &account,
            &mut nonce,
            Some(&empty),
        )
        .await
        .map_err(RemoteTlsTextEntry::err_acme_request)?;

        // 轮询授权结果直到 valid / invalid 或超时
        let mut validated = false;
        for _ in 0..45 {
            tokio::select! {
                _ = cancel.cancelled() => return Err(RemoteTlsTextEntry::err_cancelled()),
                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            }
            let (_, cur) = acme_post_json::<AcmeAuthzResponse>(
                &client,
                &authz_url,
                Some(&kid),
                &account,
                &mut nonce,
                None,
            )
            .await
            .map_err(RemoteTlsTextEntry::err_acme_request)?;
            match cur.status.as_str() {
                "valid" => {
                    validated = true;
                    break;
                }
                "invalid" => {
                    let detail = cur
                        .challenges
                        .iter()
                        .find(|c| c.challenge_type == "http-01")
                        .and_then(|c| c.error.as_ref())
                        .map(format_acme_problem);
                    return Err(match detail {
                        Some(d) => RemoteTlsTextEntry::err_acme_request(d),
                        None => RemoteTlsTextEntry::err_acme_failed(&domain),
                    });
                }
                _ => {}
            }
        }
        if !validated {
            return Err(RemoteTlsTextEntry::err_acme_timeout(&domain));
        }
    }

    drop(challenge_guard);

    append_job_log(app_state, job_id, RemoteTlsTextEntry::log_acme_csr(&domain));

    if cancel.is_cancelled() {
        return Err(RemoteTlsTextEntry::err_cancelled());
    }

    let domain_key = KeyPair::generate().map_err(|e| {
        RemoteTlsTextEntry::err_acme_request(format!("generate domain key failed: {e}"))
    })?;
    let mut csr_params = CertificateParams::new(vec![domain.clone()]).map_err(|e| {
        RemoteTlsTextEntry::err_acme_request(format!("init CSR params failed: {e}"))
    })?;
    csr_params
        .distinguished_name
        .push(DnType::CommonName, domain.clone());
    let csr = csr_params
        .serialize_request(&domain_key)
        .map_err(|e| RemoteTlsTextEntry::err_acme_request(format!("serialize CSR failed: {e}")))?;

    if order.status != "valid" {
        let finalize_url = order.finalize.as_deref().ok_or_else(|| {
            RemoteTlsTextEntry::err_acme_request("ACME order missing finalize URL")
        })?;
        let finalize_body = serde_json::json!({
            "csr": URL_SAFE_NO_PAD.encode(csr.der().as_ref())
        });
        let (_, updated) = acme_post_json::<AcmeOrderResponse>(
            &client,
            finalize_url,
            Some(&kid),
            &account,
            &mut nonce,
            Some(&finalize_body),
        )
        .await
        .map_err(RemoteTlsTextEntry::err_acme_request)?;
        order = updated;
    }

    if order.status != "valid" {
        for _ in 0..30 {
            if order.status == "invalid" {
                let detail = order.error.as_ref().map(format_acme_problem);
                return Err(match detail {
                    Some(d) => RemoteTlsTextEntry::err_acme_request(d),
                    None => RemoteTlsTextEntry::err_acme_failed(&domain),
                });
            }
            tokio::select! {
                _ = cancel.cancelled() => return Err(RemoteTlsTextEntry::err_cancelled()),
                _ = tokio::time::sleep(Duration::from_millis(1200)) => {}
            }
            let (_, polled) = acme_post_json::<AcmeOrderResponse>(
                &client,
                &order_url,
                Some(&kid),
                &account,
                &mut nonce,
                None,
            )
            .await
            .map_err(RemoteTlsTextEntry::err_acme_request)?;
            order = polled;
            if order.status == "valid" {
                break;
            }
        }
    }

    if order.status != "valid" {
        return Err(RemoteTlsTextEntry::err_acme_timeout(&domain));
    }

    let cert_url = order.certificate.ok_or_else(|| {
        RemoteTlsTextEntry::err_acme_request("ACME order missing certificate download URL")
    })?;
    let cert_pem = acme_post_pem(&client, &cert_url, &kid, &account, &mut nonce)
        .await
        .map_err(RemoteTlsTextEntry::err_acme_request)?;
    let key_pem = domain_key.serialize_pem();

    let (cfg, mut meta) =
        build_rustls_server_config_entry(cert_pem.as_bytes(), key_pem.as_bytes())?;
    if !meta.hosts.iter().any(|h| h.eq_ignore_ascii_case(&domain)) {
        meta.hosts.insert(0, domain.clone());
    }

    let dir = acme_domain_dir(&domain);
    std::fs::create_dir_all(&dir).map_err(|e| {
        RemoteTlsTextEntry::err_acme_request(format!("create ACME dir failed: {e}"))
    })?;
    atomic_write_file(&dir.join("fullchain.pem"), cert_pem.as_bytes(), 0o644)
        .map_err(RemoteTlsTextEntry::err_acme_request)?;
    atomic_write_file(&dir.join("privkey.pem"), key_pem.as_bytes(), 0o600)
        .map_err(RemoteTlsTextEntry::err_acme_request)?;
    if let Some(exp) = &meta.expires_at {
        let meta_json = serde_json::json!({
            "domain": domain,
            "expires_at": exp,
            "updated_at": now_ms(),
        });
        let _ = atomic_write_file(
            &dir.join("meta.json"),
            serde_json::to_string_pretty(&meta_json)
                .unwrap_or_default()
                .as_bytes(),
            0o644,
        );
    }

    append_job_log(app_state, job_id, RemoteTlsTextEntry::log_acme_apply());

    Ok((cfg, meta))
}

fn validate_acme_domain(domain: &str) -> Result<(), RemoteTlsTextEntry> {
    if domain.is_empty()
        || !domain.contains('.')
        || domain.contains('/')
        || domain.contains(':')
        || domain.chars().any(char::is_whitespace)
        || domain.parse::<IpAddr>().is_ok()
    {
        return Err(RemoteTlsTextEntry::err_invalid_domain());
    }
    Ok(())
}

async fn spawn_ephemeral_port80_challenge(
    expected_token: String,
    key_auth: String,
) -> Result<Vec<tokio::task::AbortHandle>, String> {
    let v4_addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, 80));
    let v4_listener = TcpListener::bind(v4_addr)
        .await
        .map_err(|e| format!("{e}"))?;

    let mut listeners = vec![v4_listener];
    let v6_addr = SocketAddr::from((Ipv6Addr::UNSPECIFIED, 80));
    if let Ok(v6_listener) = crate::api_config::bind_listener(v6_addr, true) {
        listeners.push(v6_listener);
    }

    let expected_path = format!("/.well-known/acme-challenge/{expected_token}");
    let mut aborts = Vec::new();
    for listener in listeners {
        let path_owned = expected_path.clone();
        let body_owned = key_auth.clone();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let expected = path_owned.clone();
                let payload = body_owned.clone();
                tokio::spawn(async move {
                    let svc = service_fn(move |req: Request<Incoming>| {
                        let ok = req.uri().path() == expected;
                        let resp = if ok {
                            Response::builder()
                                .status(StatusCode::OK)
                                .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
                                .body(axum::body::Body::from(payload.clone()))
                                .unwrap()
                        } else {
                            Response::builder()
                                .status(StatusCode::NOT_FOUND)
                                .body(axum::body::Body::empty())
                                .unwrap()
                        };
                        async move { Ok::<_, std::convert::Infallible>(resp) }
                    });
                    let _ = AutoConnBuilder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(stream), svc)
                        .await;
                });
            }
        });
        aborts.push(handle.abort_handle());
    }

    Ok(aborts)
}

struct AcmeAccountKey {
    keypair: EcdsaKeyPair,
    jwk_value: serde_json::Value,
    jwk_thumbprint: String,
}

fn load_or_create_acme_account() -> Result<AcmeAccountKey, String> {
    let dir = acme_root_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("create ACME dir failed: {e}"))?;
    let key_path = dir.join("account.pem");
    let rng = SystemRandom::new();

    let pkcs8_der = if key_path.is_file() {
        let pem_text = std::fs::read_to_string(&key_path)
            .map_err(|e| format!("read ACME account key failed: {e}"))?;
        let parsed =
            pem::parse(&pem_text).map_err(|e| format!("parse ACME account PEM failed: {e}"))?;
        parsed.into_contents()
    } else {
        let generated = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
            .map_err(|e| format!("generate ACME account key failed: {e}"))?;
        let der = generated.as_ref().to_vec();
        let encoded = pem::encode(&pem::Pem::new("PRIVATE KEY", der.clone()));
        atomic_write_file(&key_path, encoded.as_bytes(), 0o600)?;
        der
    };

    let keypair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &pkcs8_der, &rng)
        .map_err(|e| format!("load ACME ECDSA P-256 account key failed: {e}"))?;
    let pub_bytes = keypair.public_key().as_ref();
    if pub_bytes.len() != 65 || pub_bytes[0] != 0x04 {
        return Err("invalid ACME account public key format".to_string());
    }
    let x = URL_SAFE_NO_PAD.encode(&pub_bytes[1..33]);
    let y = URL_SAFE_NO_PAD.encode(&pub_bytes[33..65]);
    // RFC 7638：按字母序（crv, kty, x, y）序列化无空格 JSON 计算 JWK Thumbprint
    let canonical = format!(r#"{{"crv":"P-256","kty":"EC","x":"{x}","y":"{y}"}}"#);
    let thumb = URL_SAFE_NO_PAD.encode(Sha256::digest(canonical.as_bytes()));
    let jwk_value = serde_json::json!({
        "crv": "P-256",
        "kty": "EC",
        "x": x,
        "y": y
    });

    Ok(AcmeAccountKey {
        keypair,
        jwk_value,
        jwk_thumbprint: thumb,
    })
}

async fn fetch_acme_nonce(client: &reqwest::Client, new_nonce_url: &str) -> Result<String, String> {
    let resp = client
        .head(new_nonce_url)
        .send()
        .await
        .map_err(|e| format!("fetch ACME Replay-Nonce failed: {e}"))?;
    extract_replay_nonce(resp.headers())
        .ok_or_else(|| "ACME server did not return Replay-Nonce header".to_string())
}

fn extract_replay_nonce(headers: &reqwest::header::HeaderMap) -> Option<String> {
    headers
        .get("replay-nonce")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

async fn register_or_fetch_acme_kid(
    client: &reqwest::Client,
    directory_url: &str,
    new_account_url: &str,
    account: &AcmeAccountKey,
    nonce: &mut String,
) -> Result<String, String> {
    let cache_path = acme_root_dir().join("account.json");
    if let Ok(raw) = std::fs::read_to_string(&cache_path) {
        if let Ok(cached) = serde_json::from_str::<AcmeAccountCache>(&raw) {
            if cached.directory == directory_url && !cached.kid.trim().is_empty() {
                return Ok(cached.kid);
            }
        }
    }

    // 2025 年起 Let's Encrypt 已停用过期邮件通知；newAccount 只需 termsOfServiceAgreed=true，无需填写邮箱
    let payload = serde_json::json!({
        "termsOfServiceAgreed": true
    });
    let (location, _) = acme_post_json::<serde_json::Value>(
        client,
        new_account_url,
        None,
        account,
        nonce,
        Some(&payload),
    )
    .await?;

    if !location.is_empty() {
        let cache = AcmeAccountCache {
            directory: directory_url.to_string(),
            kid: location.clone(),
        };
        let _ = atomic_write_file(
            &cache_path,
            serde_json::to_string_pretty(&cache)
                .unwrap_or_default()
                .as_bytes(),
            0o600,
        );
        return Ok(location);
    }

    Err("ACME account registered without Location (kid) header".to_string())
}

fn sign_acme_jws(
    url: &str,
    nonce: &str,
    kid: Option<&str>,
    account: &AcmeAccountKey,
    payload: Option<&serde_json::Value>,
) -> Result<Vec<u8>, String> {
    let protected = match kid {
        Some(kid_url) => serde_json::json!({
            "alg": "ES256",
            "kid": kid_url,
            "nonce": nonce,
            "url": url,
        }),
        None => serde_json::json!({
            "alg": "ES256",
            "jwk": account.jwk_value,
            "nonce": nonce,
            "url": url,
        }),
    };
    let protected_b64 = URL_SAFE_NO_PAD.encode(
        serde_json::to_vec(&protected)
            .map_err(|e| format!("serialize JWS protected failed: {e}"))?,
    );
    let payload_b64 = match payload {
        Some(val) => URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(val).map_err(|e| format!("serialize JWS payload failed: {e}"))?,
        ),
        None => String::new(),
    };
    let signing_input = format!("{protected_b64}.{payload_b64}");
    let rng = SystemRandom::new();
    let sig = account
        .keypair
        .sign(&rng, signing_input.as_bytes())
        .map_err(|e| format!("ACME JWS sign failed: {e}"))?;
    let sig_b64 = URL_SAFE_NO_PAD.encode(sig.as_ref());
    serde_json::to_vec(&serde_json::json!({
        "protected": protected_b64,
        "payload": payload_b64,
        "signature": sig_b64,
    }))
    .map_err(|e| format!("encode JWS body failed: {e}"))
}

async fn acme_post_raw(
    client: &reqwest::Client,
    url: &str,
    kid: Option<&str>,
    account: &AcmeAccountKey,
    nonce: &mut String,
    payload: Option<&serde_json::Value>,
) -> Result<(String, String), String> {
    // 若遇 badNonce，自动更新 nonce 重试一次
    for attempt in 0..2 {
        let body = sign_acme_jws(url, nonce, kid, account, payload)?;
        let resp = client
            .post(url)
            .header("Content-Type", "application/jose+json")
            .body(body)
            .send()
            .await
            .map_err(|e| format!("ACME request failed: {e}"))?;

        if let Some(next_nonce) = extract_replay_nonce(resp.headers()) {
            *nonce = next_nonce;
        }
        let status = resp.status();
        let location = resp
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let text = resp
            .text()
            .await
            .map_err(|e| format!("read ACME response failed: {e}"))?;

        if status.is_success() {
            return Ok((location, text));
        }

        if attempt == 0 && text.contains("badNonce") && !nonce.is_empty() {
            continue;
        }

        if let Ok(problem) = serde_json::from_str::<serde_json::Value>(&text) {
            return Err(format_acme_problem(&problem));
        }
        return Err(format!("HTTP {status}: {text}"));
    }
    Err("ACME Replay-Nonce retry exhausted".to_string())
}

async fn acme_post_json<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    url: &str,
    kid: Option<&str>,
    account: &AcmeAccountKey,
    nonce: &mut String,
    payload: Option<&serde_json::Value>,
) -> Result<(String, T), String> {
    let (location, text) = acme_post_raw(client, url, kid, account, nonce, payload).await?;
    let parsed =
        serde_json::from_str::<T>(&text).map_err(|e| format!("parse ACME JSON failed: {e}"))?;
    Ok((location, parsed))
}

async fn acme_post_pem(
    client: &reqwest::Client,
    url: &str,
    kid: &str,
    account: &AcmeAccountKey,
    nonce: &mut String,
) -> Result<String, String> {
    let (_, pem_body) = acme_post_raw(client, url, Some(kid), account, nonce, None).await?;
    if !pem_body.contains("BEGIN CERTIFICATE") {
        return Err("ACME certificate endpoint did not return a valid PEM chain".to_string());
    }
    Ok(pem_body)
}

fn format_acme_problem(problem: &serde_json::Value) -> String {
    let detail = problem
        .get("detail")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim();
    let ptype = problem
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim();
    if !detail.is_empty() && !ptype.is_empty() {
        format!("{detail} ({ptype})")
    } else if !detail.is_empty() {
        detail.to_string()
    } else {
        problem.to_string()
    }
}

// ============================================================================
// 4. 自动续期后台任务
// ============================================================================

fn acme_directory_url() -> String {
    std::env::var(ACME_DIRECTORY_ENV)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_ACME_DIRECTORY_URL.to_string())
}

pub fn spawn_auto_renewal_task(app_state: crate::AppState) -> tokio::task::AbortHandle {
    let handle = tokio::spawn(async move {
        // 启动 3 分钟后首次巡检，之后每 6 小时检查一次（优先查询 ACME ARI 窗口，回退按 1/3 剩余有效期）
        tokio::time::sleep(Duration::from_secs(180)).await;
        loop {
            check_and_renew_if_needed(&app_state).await;
            tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
        }
    });
    handle.abort_handle()
}

fn should_renew_by_lifetime(not_before_ts: i64, not_after_ts: i64, now_ts: i64) -> bool {
    let total_secs = (not_after_ts - not_before_ts).max(1);
    // 兼容 90天 / 64天 / 45天 / 6天证书：在剩余有效期不足总周期 1/3（且最多提前 30 天）时触发续期
    let threshold_secs = (total_secs / 3).min(30 * 86_400);
    let remaining_secs = not_after_ts - now_ts;
    remaining_secs <= threshold_secs
}

async fn check_ari_suggested_renewal(cert_id: &str) -> Option<bool> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("JeikCode-ACME/1.0")
        .build()
        .ok()?;
    let dir: AcmeDirectory = client
        .get(acme_directory_url())
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    let base = dir.renewal_info?;
    let ari_url = format!("{}/{}", base.trim_end_matches('/'), cert_id);
    let info: AcmeRenewalInfo = client
        .get(&ari_url)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    let start = chrono::DateTime::parse_from_rfc3339(&info.suggested_window.start).ok()?;
    Some(Utc::now() >= start.with_timezone(&Utc))
}

async fn check_and_renew_if_needed(app_state: &crate::AppState) {
    let cur = app_state.remote_tls.snapshot();
    if cur.protocol != RemoteAccessProtocol::Https || !cur.ready {
        return;
    }
    if cur
        .provisioning
        .as_ref()
        .map(|p| p.status == RemoteTlsProvisioningStatus::Running)
        .unwrap_or(false)
    {
        return;
    }

    let existing_meta = load_active_cert_pair_entry(&cur)
        .ok()
        .and_then(|(cert_pem, key_pem)| build_rustls_server_config(&cert_pem, &key_pem).ok())
        .map(|(_, meta)| meta);

    let ari_id = existing_meta.as_ref().and_then(|m| m.ari_cert_id.clone());

    let expiring_soon = if cur.mode == RemoteTlsMode::Acme {
        let ari_decision = match ari_id.as_deref() {
            Some(cid) => check_ari_suggested_renewal(cid).await,
            None => None,
        };
        match ari_decision {
            Some(flag) => flag,
            None => existing_meta
                .as_ref()
                .map(|m| {
                    should_renew_by_lifetime(
                        m.not_before_ts,
                        m.not_after_ts,
                        Utc::now().timestamp(),
                    )
                })
                .unwrap_or(false),
        }
    } else {
        existing_meta
            .as_ref()
            .map(|m| {
                should_renew_by_lifetime(m.not_before_ts, m.not_after_ts, Utc::now().timestamp())
            })
            .unwrap_or(false)
    };

    let ips_changed = if cur.mode == RemoteTlsMode::SelfSigned {
        let wanted: Vec<String> = collect_san_ips(&app_state.bind_host)
            .into_iter()
            .map(|ip| ip.to_string())
            .collect();
        wanted.iter().any(|ip| !cur.hosts.contains(ip))
    } else {
        false
    };

    if !expiring_soon && !ips_changed {
        return;
    }

    match cur.mode {
        RemoteTlsMode::SelfSigned => {
            let dir = self_signed_dir();
            let ips = collect_san_ips(&app_state.bind_host);
            if let Ok(Ok((cert_pem, key_pem))) =
                tokio::task::spawn_blocking(move || issue_self_signed_to_dir(&dir, &ips)).await
            {
                if let Ok((cfg, meta)) =
                    build_rustls_server_config(cert_pem.as_bytes(), key_pem.as_bytes())
                {
                    app_state.live_tls.set_active(true, Some(cfg));
                    {
                        let mut guard = app_state
                            .remote_tls
                            .state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        guard.expires_at = meta.expires_at;
                        guard.hosts =
                            crate::api_config::access_hosts_for_bind(&app_state.bind_host);
                        let _ = save_persisted_state(&guard);
                    }
                    broadcast_remote_status(app_state);
                }
            }
        }
        RemoteTlsMode::Acme => {
            // 后台静默无感续期：保持当前有效证书在线运行，仅在新证书签发并校验通过后热替换 ServerConfig；
            // 若本次续期遇到网络/验证失败，不关闭现有 HTTPS 服务也不弹出打扰弹窗。
            if let Some(domain) = cur.domain.clone() {
                if let Ok((cfg, meta)) = provision_acme(
                    app_state,
                    "",
                    &CancellationToken::new(),
                    &domain,
                    app_state.bind_port,
                    ari_id.as_deref(),
                )
                .await
                {
                    app_state.live_tls.set_active(true, Some(cfg));
                    {
                        let mut guard = app_state
                            .remote_tls
                            .state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        guard.expires_at = meta.expires_at;
                        guard.error = None;
                        guard.error_entry = None;
                        let _ = save_persisted_state(&guard);
                    }
                    broadcast_remote_status(app_state);
                }
            }
        }
        RemoteTlsMode::Custom => {}
    }
}

// ============================================================================
// 5. 证书 PEM 解析 / Rustls 配置构造 / 路径与落盘辅助
// ============================================================================

#[derive(Clone, Debug)]
pub struct ParsedCertMeta {
    pub hosts: Vec<String>,
    pub expires_at: Option<String>,
    pub not_before_ts: i64,
    pub not_after_ts: i64,
    pub ari_cert_id: Option<String>,
}

pub fn build_rustls_server_config(
    cert_pem: &[u8],
    key_pem: &[u8],
) -> Result<(Arc<ServerConfig>, ParsedCertMeta), String> {
    build_rustls_server_config_entry(cert_pem, key_pem).map_err(|e| e.text)
}

fn build_rustls_server_config_entry(
    cert_pem: &[u8],
    key_pem: &[u8],
) -> Result<(Arc<ServerConfig>, ParsedCertMeta), RemoteTlsTextEntry> {
    let cert_text = std::str::from_utf8(cert_pem)
        .map_err(|_| RemoteTlsTextEntry::err_pem_invalid("certificate is not valid UTF-8 PEM"))?;
    let key_text = std::str::from_utf8(key_pem)
        .map_err(|_| RemoteTlsTextEntry::err_pem_invalid("private key is not valid UTF-8 PEM"))?;

    let pems = pem::parse_many(cert_text).map_err(|e| {
        RemoteTlsTextEntry::err_pem_invalid(format!("certificate PEM parse error: {e}"))
    })?;
    let certs: Vec<CertificateDer<'static>> = pems
        .into_iter()
        .filter(|p| p.tag() == "CERTIFICATE")
        .map(|p| CertificateDer::from(p.into_contents()))
        .collect();
    if certs.is_empty() {
        return Err(RemoteTlsTextEntry::err_pem_invalid(
            "no BEGIN CERTIFICATE block found",
        ));
    }

    let meta = extract_cert_meta(&certs[0]).map_err(RemoteTlsTextEntry::err_pem_invalid)?;

    let key_der = parse_private_key_der(key_text).map_err(RemoteTlsTextEntry::err_pem_invalid)?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut cfg = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| RemoteTlsTextEntry::err_pem_invalid(format!("TLS protocol init failed: {e}")))?
        .with_no_client_auth()
        .with_single_cert(certs, key_der)
        .map_err(|e| {
            RemoteTlsTextEntry::err_pem_invalid(format!(
                "certificate and private key mismatch or invalid: {e}"
            ))
        })?;
    // 使用 http/1.1 ALPN 确保浏览器 WebSocket Upgrade (/stream/ws, /terminal/ws) 与 SSE 全部兼容
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok((Arc::new(cfg), meta))
}

fn parse_private_key_der(key_text: &str) -> Result<PrivateKeyDer<'static>, String> {
    let items =
        pem::parse_many(key_text).map_err(|e| format!("private key PEM parse error: {e}"))?;
    for item in items {
        match item.tag() {
            "PRIVATE KEY" => {
                return Ok(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                    item.into_contents(),
                )))
            }
            "RSA PRIVATE KEY" => {
                return Ok(PrivateKeyDer::Pkcs1(PrivatePkcs1KeyDer::from(
                    item.into_contents(),
                )))
            }
            "EC PRIVATE KEY" => {
                return Ok(PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(
                    item.into_contents(),
                )))
            }
            _ => {}
        }
    }
    Err(
        "no valid PEM private key found (requires PRIVATE KEY / EC PRIVATE KEY / RSA PRIVATE KEY)"
            .to_string(),
    )
}

fn extract_cert_meta(leaf_der: &CertificateDer<'_>) -> Result<ParsedCertMeta, String> {
    let (_, cert) = X509Certificate::from_der(leaf_der.as_ref())
        .map_err(|e| format!("X.509 certificate parse error: {e}"))?;

    let not_before_ts = cert.validity().not_before.timestamp();
    let not_after_ts = cert.validity().not_after.timestamp();
    let expires_at = chrono::DateTime::from_timestamp(not_after_ts, 0).map(|dt| dt.to_rfc3339());

    // RFC 9773 ARI CertID: base64url(AKI keyIdentifier) "." base64url(raw serial bytes)
    let ari_cert_id = cert
        .extensions()
        .iter()
        .find_map(|ext| match ext.parsed_extension() {
            ParsedExtension::AuthorityKeyIdentifier(aki) => {
                aki.key_identifier.as_ref().map(|ki| ki.0)
            }
            _ => None,
        })
        .map(|aki_bytes| {
            format!(
                "{}.{}",
                URL_SAFE_NO_PAD.encode(aki_bytes),
                URL_SAFE_NO_PAD.encode(cert.raw_serial())
            )
        });

    let mut hosts = Vec::new();

    if let Ok(Some(san)) = cert.subject_alternative_name() {
        for name in &san.value.general_names {
            match name {
                GeneralName::DNSName(dns) => push_unique_host(&mut hosts, dns),
                GeneralName::IPAddress(bytes) if bytes.len() == 4 => {
                    let ip = Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]);
                    push_unique_host(&mut hosts, &ip.to_string());
                }
                GeneralName::IPAddress(bytes) if bytes.len() == 16 => {
                    let mut octets = [0u8; 16];
                    octets.copy_from_slice(bytes);
                    let ip = Ipv6Addr::from(octets);
                    push_unique_host(&mut hosts, &ip.to_string());
                }
                _ => {}
            }
        }
    }

    if hosts.is_empty() {
        for cn in cert.subject().iter_common_name() {
            if let Ok(s) = cn.as_str() {
                push_unique_host(&mut hosts, s);
            }
        }
    }

    Ok(ParsedCertMeta {
        hosts,
        expires_at,
        not_before_ts,
        not_after_ts,
        ari_cert_id,
    })
}

fn push_unique_host(hosts: &mut Vec<String>, h: &str) {
    let clean = h.trim().to_string();
    if !clean.is_empty() && !hosts.contains(&clean) {
        hosts.push(clean);
    }
}

fn load_active_cert_pair_entry(
    state: &PersistedRemoteTlsState,
) -> Result<(Vec<u8>, Vec<u8>), RemoteTlsTextEntry> {
    match state.mode {
        RemoteTlsMode::SelfSigned => {
            let dir = self_signed_dir();
            let cert = std::fs::read(dir.join("server.pem"))
                .map_err(|_| RemoteTlsTextEntry::err_need_self_signed())?;
            let key = std::fs::read(dir.join("server-key.pem"))
                .map_err(|_| RemoteTlsTextEntry::err_missing_self_signed_key())?;
            Ok((cert, key))
        }
        RemoteTlsMode::Acme => {
            let domain = normalize_opt_str(state.domain.as_deref())
                .ok_or_else(RemoteTlsTextEntry::err_no_domain_configured)?;
            let dir = acme_domain_dir(&domain);
            let cert = std::fs::read(dir.join("fullchain.pem"))
                .map_err(|_| RemoteTlsTextEntry::err_no_acme_cert(&domain))?;
            let key = std::fs::read(dir.join("privkey.pem"))
                .map_err(|_| RemoteTlsTextEntry::err_missing_acme_key(&domain))?;
            Ok((cert, key))
        }
        RemoteTlsMode::Custom => {
            let c = normalize_opt_str(state.cert_path.as_deref())
                .ok_or_else(RemoteTlsTextEntry::err_custom_paths_missing)?;
            let k = normalize_opt_str(state.key_path.as_deref())
                .ok_or_else(RemoteTlsTextEntry::err_custom_paths_missing)?;
            let cert = std::fs::read(&c)
                .map_err(|e| RemoteTlsTextEntry::err_read_file(&c, &e.to_string()))?;
            let key = std::fs::read(&k)
                .map_err(|e| RemoteTlsTextEntry::err_read_file(&k, &e.to_string()))?;
            Ok((cert, key))
        }
    }
}

pub fn certs_root_dir() -> PathBuf {
    jeikcode_config::config::Config::config_dir().join("certs")
}

fn self_signed_dir() -> PathBuf {
    certs_root_dir().join("self-signed")
}

fn acme_root_dir() -> PathBuf {
    certs_root_dir().join("acme")
}

fn acme_domain_dir(domain: &str) -> PathBuf {
    let safe: String = domain
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    acme_root_dir().join(safe)
}

fn state_file_path() -> PathBuf {
    certs_root_dir().join("state.json")
}

fn load_persisted_state() -> PersistedRemoteTlsState {
    let Ok(text) = std::fs::read_to_string(state_file_path()) else {
        return PersistedRemoteTlsState::default();
    };
    serde_json::from_str::<PersistedRemoteTlsState>(&text).unwrap_or_default()
}

fn save_persisted_state(state: &PersistedRemoteTlsState) -> Result<(), String> {
    let path = state_file_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create certs dir failed: {e}"))?;
    }
    let body = serde_json::to_string_pretty(state)
        .map_err(|e| format!("serialize TLS state failed: {e}"))?;
    atomic_write_file(&path, body.as_bytes(), 0o600)
}

fn atomic_write_file(path: &Path, data: &[u8], mode: u32) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create dir failed: {e}"))?;
    }
    jeikcode_capabilities::fs::atomic_write(path, data, mode).map_err(|e| e.to_string())
}

fn normalize_opt_str(input: Option<&str>) -> Option<String> {
    input
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Router};
    use serial_test::serial;

    #[test]
    #[serial]
    fn self_signed_ca_and_leaf_persists_and_rehydrates_as_https() {
        let _home = crate::tests::ScopedChatHome::new();
        let dir = self_signed_dir();
        let ips = vec![
            IpAddr::V4(Ipv4Addr::new(192, 168, 5, 100)),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
        ];
        let (cert_pem, key_pem) = issue_self_signed_to_dir(&dir, &ips).expect("issue self-signed");
        let (cfg, meta) =
            build_rustls_server_config(cert_pem.as_bytes(), key_pem.as_bytes()).expect("parse tls");
        assert!(meta.hosts.contains(&"192.168.5.100".to_string()));
        assert!(meta.hosts.contains(&"localhost".to_string()));
        assert!(meta.expires_at.is_some());
        drop(cfg);

        let persisted = PersistedRemoteTlsState {
            protocol: RemoteAccessProtocol::Https,
            mode: RemoteTlsMode::SelfSigned,
            ready: true,
            hosts: vec!["192.168.5.100".to_string()],
            ..Default::default()
        };
        save_persisted_state(&persisted).expect("save state");

        // 模拟进程重启重新加载：不得回落到 HTTP
        let live_tls = crate::tls_server::LiveTlsState::new();
        let mgr = RemoteTlsManager::new();
        mgr.hydrate_on_startup(&live_tls);
        assert_eq!(mgr.protocol(), RemoteAccessProtocol::Https);
        assert!(live_tls.is_https_enabled());
        assert!(live_tls.active_server_config().is_some());
    }

    #[test]
    #[serial]
    fn ephemeral_manager_does_not_load_or_touch_persisted_tls_state() {
        let _home = crate::tests::ScopedChatHome::new();
        let persisted = PersistedRemoteTlsState {
            protocol: RemoteAccessProtocol::Https,
            mode: RemoteTlsMode::SelfSigned,
            ready: true,
            hosts: vec!["192.168.5.100".to_string()],
            ..Default::default()
        };
        save_persisted_state(&persisted).expect("save state");
        let before = std::fs::read_to_string(state_file_path()).expect("read state");

        let live_tls = crate::tls_server::LiveTlsState::new();
        let mgr = RemoteTlsManager::ephemeral();
        mgr.hydrate_on_startup(&live_tls);

        assert_eq!(mgr.protocol(), RemoteAccessProtocol::Http);
        assert!(!live_tls.is_https_enabled());
        assert_eq!(
            std::fs::read_to_string(state_file_path()).expect("read state"),
            before,
            "ephemeral manager must not rewrite the persisted TLS state"
        );
    }

    #[test]
    #[serial]
    fn custom_cert_validation_extracts_san_and_rejects_mismatch() {
        let _home = crate::tests::ScopedChatHome::new();
        let tmp = tempfile::tempdir().unwrap();

        let key1 = KeyPair::generate().unwrap();
        let key2 = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(vec!["ai.test.local".to_string()]).unwrap();
        params
            .subject_alt_names
            .push(SanType::IpAddress(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5))));
        let cert = params.self_signed(&key1).unwrap();

        let cert_path = tmp.path().join("cert.pem");
        let good_key_path = tmp.path().join("good-key.pem");
        let bad_key_path = tmp.path().join("bad-key.pem");
        std::fs::write(&cert_path, cert.pem()).unwrap();
        std::fs::write(&good_key_path, key1.serialize_pem()).unwrap();
        std::fs::write(&bad_key_path, key2.serialize_pem()).unwrap();

        let (_, meta) = build_rustls_server_config(
            &std::fs::read(&cert_path).unwrap(),
            &std::fs::read(&good_key_path).unwrap(),
        )
        .expect("matching cert and key succeed");
        assert!(meta.hosts.contains(&"ai.test.local".to_string()));
        assert!(meta.hosts.contains(&"10.0.0.5".to_string()));

        let mismatch = build_rustls_server_config(
            &std::fs::read(&cert_path).unwrap(),
            &std::fs::read(&bad_key_path).unwrap(),
        );
        assert!(mismatch.is_err());
    }

    #[tokio::test]
    #[serial]
    async fn interrupted_job_recovers_as_cancelled_and_retry_overwrites_old_logs() {
        let home = crate::tests::ScopedChatHome::new();
        let crashed = PersistedRemoteTlsState {
            protocol: RemoteAccessProtocol::Https,
            mode: RemoteTlsMode::SelfSigned,
            ready: false,
            provisioning: Some(RemoteTlsProvisioningState {
                job_id: "old_job".into(),
                mode: RemoteTlsMode::SelfSigned,
                status: RemoteTlsProvisioningStatus::Running,
                target: Some("127.0.0.1".into()),
                target_key: None,
                logs: vec!["old line 1".into(), "old line 2".into()],
                log_entries: Vec::new(),
                started_at: 100,
                updated_at: 200,
                error: None,
                error_entry: None,
            }),
            ..Default::default()
        };
        save_persisted_state(&crashed).unwrap();

        let state = crate::tests::chat_test_state(&home);
        state.remote_tls.hydrate_on_startup(&state.live_tls);
        let recovered = state.remote_tls.snapshot();
        let prov = recovered.provisioning.unwrap();
        assert_eq!(prov.status, RemoteTlsProvisioningStatus::Cancelled);
        assert!(prov.logs.last().unwrap().contains("[STOP]"));
        assert_eq!(
            prov.log_entries.last().map(|e| e.key.as_str()),
            Some("remote.tlsLogRestartInterrupted")
        );
        assert_eq!(
            prov.error_entry.as_ref().map(|e| e.key.as_str()),
            Some("remote.tlsErrRestartInterrupted")
        );

        // 重试应覆盖旧日志并创建全新 job_id，直到成功
        let retried = retry_provisioning(state.clone(), "127.0.0.1".into(), state.bind_port);
        let retried_prov = retried.provisioning.unwrap();
        assert_ne!(retried_prov.job_id, "old_job");
        assert!(retried_prov.logs.iter().all(|l| !l.contains("old line")));
        assert_eq!(
            retried_prov.log_entries.first().map(|e| e.key.as_str()),
            Some("remote.tlsLogSelfSignedInit")
        );

        // 等待异步自签签发完成
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let s = state.remote_tls.snapshot();
                if s.ready
                    && s.provisioning.as_ref().map(|p| p.status)
                        == Some(RemoteTlsProvisioningStatus::Succeeded)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("self-signed retry succeeded");
        assert!(state.live_tls.is_https_enabled());
    }

    #[tokio::test]
    #[serial]
    async fn live_tls_listener_switches_http_to_https_without_rebind() {
        let home = crate::tests::ScopedChatHome::new();
        let state = crate::tests::chat_test_state(&home);
        let router = Router::new()
            .route("/ping", get(|| async { "pong" }))
            .route(
                "/.well-known/acme-challenge/:token",
                get(crate::tls_server::acme_challenge_handler),
            )
            .with_state(state.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server_task = tokio::spawn(crate::tls_server::serve_listener_with_tls(
            listener,
            router,
            state.live_tls.clone(),
            None,
        ));

        // 1. 初始 HTTP 可访问
        let client = reqwest::Client::new();
        let resp = client
            .get(format!("http://127.0.0.1:{port}/ping"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.text().await.unwrap(), "pong");

        // 2. 热启用自签 TLS（同端口不重启）
        let (cert_pem, key_pem) =
            issue_self_signed_to_dir(&self_signed_dir(), &[IpAddr::V4(Ipv4Addr::LOCALHOST)])
                .unwrap();
        let (cfg, _) = build_rustls_server_config(cert_pem.as_bytes(), key_pem.as_bytes()).unwrap();
        state.live_tls.set_active(true, Some(cfg));

        let tls_client = reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            .build()
            .unwrap();
        let tls_resp = tls_client
            .get(format!("https://127.0.0.1:{port}/ping"))
            .send()
            .await
            .unwrap();
        assert_eq!(tls_resp.text().await.unwrap(), "pong");

        // 3. 回环地址仍兼容桌面壳 HTTP，且 ACME 令牌可通过路由响应
        state
            .live_tls
            .set_acme_challenge("tok123".into(), "tok123.thumb".into());
        let acme_resp = client
            .get(format!(
                "http://127.0.0.1:{port}/.well-known/acme-challenge/tok123"
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(acme_resp.text().await.unwrap(), "tok123.thumb");

        server_task.abort();
    }

    #[tokio::test]
    #[serial]
    async fn acme_v2_mock_http01_issuance_succeeds_without_email() {
        use axum::{http::StatusCode, response::IntoResponse, routing::post, Json};
        let _home = crate::tests::ScopedChatHome::new();
        let seen_account_payload = Arc::new(Mutex::new(None::<serde_json::Value>));
        let seen_ref = seen_account_payload.clone();

        // 准备模拟 CA，并在 /fin/1 真实解析客户端提交的 CSR 进行签发
        let ca_key = Arc::new(KeyPair::generate().unwrap());
        let ca_cert = Arc::new(build_local_ca_params().self_signed(&ca_key).unwrap());
        let issued_chain = Arc::new(Mutex::new(String::new()));
        let chain_fin = issued_chain.clone();
        let chain_cert = issued_chain.clone();
        let ca_key_fin = ca_key.clone();
        let ca_cert_fin = ca_cert.clone();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");
        let base_dir = base.clone();
        let base_acct = base.clone();
        let base_ord = base.clone();
        let base_auth = base.clone();
        let base_chal = base.clone();
        let base_fin = base.clone();

        let acme_router = Router::new()
            .route(
                "/directory",
                get(move || {
                    let b = base_dir.clone();
                    async move {
                        Json(serde_json::json!({
                            "newNonce": format!("{b}/nonce"),
                            "newAccount": format!("{b}/acct"),
                            "newOrder": format!("{b}/order"),
                        }))
                    }
                }),
            )
            .route(
                "/nonce",
                axum::routing::head(|| async {
                    (
                        [(header::HeaderName::from_static("replay-nonce"), "n1")],
                        StatusCode::OK,
                    )
                }),
            )
            .route(
                "/acct",
                post(move |body: String| {
                    let seen = seen_ref.clone();
                    let b = base_acct.clone();
                    async move {
                        let envelope: serde_json::Value = serde_json::from_str(&body).unwrap();
                        let payload_b64 = envelope["payload"].as_str().unwrap();
                        let decoded = URL_SAFE_NO_PAD.decode(payload_b64).unwrap();
                        let val: serde_json::Value = serde_json::from_slice(&decoded).unwrap();
                        *seen.lock().unwrap() = Some(val);
                        (
                            StatusCode::CREATED,
                            [
                                (header::LOCATION, format!("{b}/kid/1")),
                                (
                                    header::HeaderName::from_static("replay-nonce"),
                                    "n2".to_string(),
                                ),
                            ],
                            Json(serde_json::json!({ "status": "valid" })),
                        )
                            .into_response()
                    }
                }),
            )
            .route(
                "/order",
                post(move || {
                    let b = base_ord.clone();
                    async move {
                        (
                            StatusCode::CREATED,
                            [
                                (header::LOCATION, format!("{b}/ord/1")),
                                (
                                    header::HeaderName::from_static("replay-nonce"),
                                    "n3".to_string(),
                                ),
                            ],
                            Json(serde_json::json!({
                                "status": "pending",
                                "authorizations": [format!("{b}/authz/1")],
                                "finalize": format!("{b}/fin/1"),
                            })),
                        )
                    }
                }),
            )
            .route(
                "/authz/1",
                post(move || {
                    let b = base_auth.clone();
                    async move {
                        (
                            StatusCode::OK,
                            [(
                                header::HeaderName::from_static("replay-nonce"),
                                "n4".to_string(),
                            )],
                            Json(serde_json::json!({
                                "status": "valid",
                                "challenges": [{
                                    "type": "http-01",
                                    "url": format!("{b}/chal/1"),
                                    "token": "mock-token-123",
                                    "status": "valid",
                                }]
                            })),
                        )
                    }
                }),
            )
            .route(
                "/chal/1",
                post(move || {
                    let _ = &base_chal;
                    async move {
                        (
                            StatusCode::OK,
                            [(
                                header::HeaderName::from_static("replay-nonce"),
                                "n5".to_string(),
                            )],
                            Json(serde_json::json!({ "status": "valid" })),
                        )
                    }
                }),
            )
            .route(
                "/fin/1",
                post(move |body: String| {
                    let b = base_fin.clone();
                    let chain_out = chain_fin.clone();
                    let ca_k = ca_key_fin.clone();
                    let ca_c = ca_cert_fin.clone();
                    async move {
                        let envelope: serde_json::Value = serde_json::from_str(&body).unwrap();
                        let payload_b64 = envelope["payload"].as_str().unwrap();
                        let decoded = URL_SAFE_NO_PAD.decode(payload_b64).unwrap();
                        let val: serde_json::Value = serde_json::from_slice(&decoded).unwrap();
                        let csr_b64 = val["csr"].as_str().unwrap();
                        let csr_der = URL_SAFE_NO_PAD.decode(csr_b64).unwrap();
                        let mut csr = rcgen::CertificateSigningRequestParams::from_der(
                            &rustls::pki_types::CertificateSigningRequestDer::from(csr_der),
                        )
                        .unwrap();
                        csr.params.use_authority_key_identifier_extension = true;
                        let signed = csr.signed_by(&ca_c, &ca_k).unwrap();
                        *chain_out.lock().unwrap() = format!("{}\n{}", signed.pem(), ca_c.pem());
                        (
                            StatusCode::OK,
                            [(
                                header::HeaderName::from_static("replay-nonce"),
                                "n6".to_string(),
                            )],
                            Json(serde_json::json!({
                                "status": "valid",
                                "certificate": format!("{b}/cert/1"),
                            })),
                        )
                    }
                }),
            )
            .route(
                "/cert/1",
                post(move || {
                    let pem_slot = chain_cert.clone();
                    async move {
                        let pem = pem_slot.lock().unwrap().clone();
                        (
                            StatusCode::OK,
                            [(
                                header::HeaderName::from_static("replay-nonce"),
                                "n7".to_string(),
                            )],
                            pem,
                        )
                    }
                }),
            );

        let acme_task = tokio::spawn(async move {
            let _ = axum::serve(listener, acme_router).await;
        });

        let state = crate::tests::chat_test_state(&_home);
        std::env::set_var(ACME_DIRECTORY_ENV, format!("{base}/directory"));
        let res = provision_acme(
            &state,
            "acme_test_job",
            &CancellationToken::new(),
            "mock.example.com",
            80,
            None,
        )
        .await;
        std::env::remove_var(ACME_DIRECTORY_ENV);
        acme_task.abort();

        let (cfg, meta) = res.expect("ACME mock flow should succeed");
        drop(cfg);
        assert!(meta.hosts.contains(&"mock.example.com".to_string()));
        assert!(meta.ari_cert_id.is_some());

        // 验证注册账户时无需 email contact 字段
        let acct_payload = seen_account_payload.lock().unwrap().clone().unwrap();
        assert_eq!(
            acct_payload["termsOfServiceAgreed"],
            serde_json::json!(true)
        );
        assert!(acct_payload.get("contact").is_none());
        assert!(acme_domain_dir("mock.example.com")
            .join("fullchain.pem")
            .is_file());
        assert!(acme_domain_dir("mock.example.com")
            .join("privkey.pem")
            .is_file());
    }

    #[test]
    fn proportional_renewal_window_covers_45day_64day_90day_and_6day_certs() {
        let day = 86_400;
        // 90 天证书：最多提前 30 天续期（第 59 天不续、第 61 天续）
        assert!(!should_renew_by_lifetime(0, 90 * day, 59 * day));
        assert!(should_renew_by_lifetime(0, 90 * day, 61 * day));
        // 45 天证书（2026 tlsserver profile / 2028 classic）：按 1/3 即 15 天触发
        assert!(!should_renew_by_lifetime(0, 45 * day, 29 * day));
        assert!(should_renew_by_lifetime(0, 45 * day, 31 * day));
        // 6 天短期证书：按 1/3 即 2 天触发
        assert!(!should_renew_by_lifetime(0, 6 * day, 3 * day));
        assert!(should_renew_by_lifetime(0, 6 * day, 4 * day));
    }

    #[tokio::test]
    #[serial]
    async fn background_silent_renewal_hot_swaps_cert_without_dropping_tls_and_honors_ari() {
        use axum::{http::StatusCode, response::IntoResponse, routing::post, Json};
        let home = crate::tests::ScopedChatHome::new();
        let state = crate::tests::chat_test_state(&home);

        // 先签发一张初始域名证书并启用内存 ServerConfig
        let ca_key = Arc::new(KeyPair::generate().unwrap());
        let ca_cert = Arc::new(build_local_ca_params().self_signed(&ca_key).unwrap());
        let old_key = KeyPair::generate().unwrap();
        let mut old_params = CertificateParams::new(vec!["renew.example.com".to_string()]).unwrap();
        old_params.use_authority_key_identifier_extension = true;
        let old_cert = old_params.signed_by(&old_key, &ca_cert, &ca_key).unwrap();
        let old_chain = format!("{}\n{}", old_cert.pem(), ca_cert.pem());
        let old_dir = acme_domain_dir("renew.example.com");
        std::fs::create_dir_all(&old_dir).unwrap();
        std::fs::write(old_dir.join("fullchain.pem"), &old_chain).unwrap();
        std::fs::write(old_dir.join("privkey.pem"), old_key.serialize_pem()).unwrap();

        let (old_cfg, old_meta) =
            build_rustls_server_config(old_chain.as_bytes(), old_key.serialize_pem().as_bytes())
                .unwrap();
        let expected_ari_id = old_meta.ari_cert_id.clone().expect("ari cert id");
        state.live_tls.set_active(true, Some(old_cfg.clone()));
        {
            let mut guard = state.remote_tls.state.lock().unwrap();
            guard.protocol = RemoteAccessProtocol::Https;
            guard.mode = RemoteTlsMode::Acme;
            guard.domain = Some("renew.example.com".into());
            guard.ready = true;
            guard.hosts = vec!["renew.example.com".into()];
            guard.expires_at = old_meta.expires_at.clone();
            save_persisted_state(&guard).unwrap();
        }

        // 模拟 ARI 广告建议立即续期，并捕获 newOrder 是否附带 RFC 9773 `replaces`
        let seen_replaces = Arc::new(Mutex::new(None::<String>));
        let seen_replaces_order = seen_replaces.clone();
        let seen_ari_path = Arc::new(Mutex::new(None::<String>));
        let seen_ari_handler = seen_ari_path.clone();

        let issued_chain = Arc::new(Mutex::new(String::new()));
        let chain_fin = issued_chain.clone();
        let chain_cert = issued_chain.clone();
        let ca_key_fin = ca_key.clone();
        let ca_cert_fin = ca_cert.clone();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");
        let (b_dir, b_acct, b_ord, b_auth, b_chal, b_fin, b_ari) = (
            base.clone(),
            base.clone(),
            base.clone(),
            base.clone(),
            base.clone(),
            base.clone(),
            base.clone(),
        );

        let acme_router = Router::new()
            .route(
                "/directory",
                get(move || {
                    let b = b_dir.clone();
                    let ba = b_ari.clone();
                    async move {
                        Json(serde_json::json!({
                            "newNonce": format!("{b}/nonce"),
                            "newAccount": format!("{b}/acct"),
                            "newOrder": format!("{b}/order"),
                            "renewalInfo": format!("{ba}/ari"),
                        }))
                    }
                }),
            )
            .route(
                "/ari/*cid",
                get(
                    move |axum::extract::Path(cid): axum::extract::Path<String>| {
                        let slot = seen_ari_handler.clone();
                        async move {
                            *slot.lock().unwrap() = Some(cid);
                            Json(serde_json::json!({
                                "suggestedWindow": {
                                    "start": "2020-01-01T00:00:00Z",
                                    "end": "2035-01-01T00:00:00Z"
                                }
                            }))
                        }
                    },
                ),
            )
            .route(
                "/nonce",
                axum::routing::head(|| async {
                    (
                        [(header::HeaderName::from_static("replay-nonce"), "n1")],
                        StatusCode::OK,
                    )
                }),
            )
            .route(
                "/acct",
                post(move || {
                    let b = b_acct.clone();
                    async move {
                        (
                            StatusCode::CREATED,
                            [
                                (header::LOCATION, format!("{b}/kid/1")),
                                (
                                    header::HeaderName::from_static("replay-nonce"),
                                    "n2".to_string(),
                                ),
                            ],
                            Json(serde_json::json!({ "status": "valid" })),
                        )
                            .into_response()
                    }
                }),
            )
            .route(
                "/order",
                post(move |body: String| {
                    let b = b_ord.clone();
                    let rep_slot = seen_replaces_order.clone();
                    async move {
                        let envelope: serde_json::Value = serde_json::from_str(&body).unwrap();
                        let decoded = URL_SAFE_NO_PAD
                            .decode(envelope["payload"].as_str().unwrap())
                            .unwrap();
                        let val: serde_json::Value = serde_json::from_slice(&decoded).unwrap();
                        *rep_slot.lock().unwrap() = val
                            .get("replaces")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_string);
                        (
                            StatusCode::CREATED,
                            [
                                (header::LOCATION, format!("{b}/ord/1")),
                                (
                                    header::HeaderName::from_static("replay-nonce"),
                                    "n3".to_string(),
                                ),
                            ],
                            Json(serde_json::json!({
                                "status": "pending",
                                "authorizations": [format!("{b}/authz/1")],
                                "finalize": format!("{b}/fin/1"),
                            })),
                        )
                    }
                }),
            )
            .route(
                "/authz/1",
                post(move || {
                    let b = b_auth.clone();
                    async move {
                        (
                            StatusCode::OK,
                            [(
                                header::HeaderName::from_static("replay-nonce"),
                                "n4".to_string(),
                            )],
                            Json(serde_json::json!({
                                "status": "valid",
                                "challenges": [{
                                    "type": "http-01",
                                    "url": format!("{b}/chal/1"),
                                    "token": "tok-ari",
                                    "status": "valid",
                                }]
                            })),
                        )
                    }
                }),
            )
            .route(
                "/chal/1",
                post(move || {
                    let _ = &b_chal;
                    async move {
                        (
                            StatusCode::OK,
                            [(
                                header::HeaderName::from_static("replay-nonce"),
                                "n5".to_string(),
                            )],
                            Json(serde_json::json!({ "status": "valid" })),
                        )
                    }
                }),
            )
            .route(
                "/fin/1",
                post(move |body: String| {
                    let b = b_fin.clone();
                    let chain_out = chain_fin.clone();
                    let ca_k = ca_key_fin.clone();
                    let ca_c = ca_cert_fin.clone();
                    async move {
                        let envelope: serde_json::Value = serde_json::from_str(&body).unwrap();
                        let decoded = URL_SAFE_NO_PAD
                            .decode(envelope["payload"].as_str().unwrap())
                            .unwrap();
                        let val: serde_json::Value = serde_json::from_slice(&decoded).unwrap();
                        let csr_der = URL_SAFE_NO_PAD
                            .decode(val["csr"].as_str().unwrap())
                            .unwrap();
                        let mut csr = rcgen::CertificateSigningRequestParams::from_der(
                            &rustls::pki_types::CertificateSigningRequestDer::from(csr_der),
                        )
                        .unwrap();
                        csr.params.use_authority_key_identifier_extension = true;
                        let signed = csr.signed_by(&ca_c, &ca_k).unwrap();
                        *chain_out.lock().unwrap() = format!("{}\n{}", signed.pem(), ca_c.pem());
                        (
                            StatusCode::OK,
                            [(
                                header::HeaderName::from_static("replay-nonce"),
                                "n6".to_string(),
                            )],
                            Json(serde_json::json!({
                                "status": "valid",
                                "certificate": format!("{b}/cert/1"),
                            })),
                        )
                    }
                }),
            )
            .route(
                "/cert/1",
                post(move || {
                    let pem_slot = chain_cert.clone();
                    async move {
                        let pem = pem_slot.lock().unwrap().clone();
                        (
                            StatusCode::OK,
                            [(
                                header::HeaderName::from_static("replay-nonce"),
                                "n7".to_string(),
                            )],
                            pem,
                        )
                    }
                }),
            );

        let acme_task = tokio::spawn(async move {
            let _ = axum::serve(listener, acme_router).await;
        });

        std::env::set_var(ACME_DIRECTORY_ENV, format!("{base}/directory"));
        check_and_renew_if_needed(&state).await;
        std::env::remove_var(ACME_DIRECTORY_ENV);
        acme_task.abort();

        assert_eq!(
            seen_ari_path.lock().unwrap().as_deref(),
            Some(expected_ari_id.as_str())
        );
        assert_eq!(
            seen_replaces.lock().unwrap().as_deref(),
            Some(expected_ari_id.as_str())
        );

        // 验证内存中的 ServerConfig 已无重启原地热替换，且服务一直保持 ready=true
        let new_cfg = state.live_tls.active_server_config().expect("still active");
        assert!(!Arc::ptr_eq(&old_cfg, &new_cfg));
        assert!(state.remote_tls.snapshot().ready);
    }
}
